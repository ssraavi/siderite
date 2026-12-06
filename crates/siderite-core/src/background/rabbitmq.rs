//! RabbitMQ task queue with publisher confirms and manual acknowledgements.

use super::QueueResult as Result;
use super::{Task, TaskId, TaskPayload, TaskQueue, TaskQueueError};
use lapin::ConnectionProperties;
use lapin::message::Delivery;
use lapin::options::{
    BasicAckOptions, BasicGetOptions, BasicPublishOptions, BasicRejectOptions,
    ConfirmSelectOptions, QueueDeclareOptions,
};
use lapin::types::{FieldTable, ShortString};
use lapin::{BasicProperties, Channel, Confirmation, Connection};
use std::fmt;
use std::sync::Arc;
use tokio::sync::{Mutex, MutexGuard};

/// A durable RabbitMQ queue. The broker confirms persistent publishes.
///
/// The next operation reconnects after a connection failure. An operation
/// that loses its connection returns an error without replaying work.
/// Unacknowledged messages are requeued when their channel closes.
#[derive(Clone)]
pub struct RabbitMqTaskQueue {
    name: ShortString,
    url: Arc<str>,
    session: Arc<Mutex<Session>>,
}

struct Session {
    connection: Arc<Connection>,
    publisher: Channel,
    idle: Option<Channel>,
}

impl fmt::Debug for RabbitMqTaskQueue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RabbitMqTaskQueue")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl Session {
    async fn connect(url: &str, name: &ShortString) -> Result<Self> {
        let config = ConnectionProperties::default();
        let connection = Connection::connect(url, config).await;
        let connection = connection.map_err(unavailable)?;
        let publisher = Self::publisher(&connection, name.as_str()).await?;
        Ok(Self {
            connection: Arc::new(connection),
            publisher,
            idle: None,
        })
    }

    async fn publisher(conn: &Connection, name: &str) -> Result<Channel> {
        let publisher = conn.create_channel().await.map_err(unavailable)?;
        let options = QueueDeclareOptions {
            durable: true,
            ..Default::default()
        };
        publisher
            .queue_declare(name.into(), options, FieldTable::default())
            .await
            .map_err(unavailable)?;
        publisher
            .confirm_select(ConfirmSelectOptions::default())
            .await
            .map_err(unavailable)?;
        Ok(publisher)
    }
}

impl RabbitMqTaskQueue {
    /// Connect and declare a durable, non-exclusive queue.
    ///
    /// # Errors
    /// Returns an error if the broker cannot declare the queue or enable
    /// publisher confirms.
    pub async fn connect(url: &str, name: &str) -> Result<Self> {
        if name.is_empty() || name.len() > 255 {
            let msg = "queue name must have between 1 and 255 bytes";
            return Err(TaskQueueError::Unavailable(msg.into()));
        }
        let name = ShortString::from(name);
        let session = Session::connect(url, &name).await?;
        Ok(Self {
            name,
            url: Arc::from(url),
            session: Arc::new(Mutex::new(session)),
        })
    }

    async fn session(&self) -> Result<MutexGuard<'_, Session>> {
        let mut session = self.session.lock().await;
        if !session.connection.status().connected() {
            *session = Session::connect(&self.url, &self.name).await?;
        } else if !session.publisher.status().connected() {
            let conn = &session.connection;
            let name = self.name.as_str();
            session.publisher = Session::publisher(conn, name).await?;
        }
        Ok(session)
    }

    /// Poll for one task. A delivery owns its channel so abandoning it
    /// requeues the message without affecting other in-flight deliveries.
    /// Empty polls reuse a channel.
    ///
    /// # Errors
    /// Returns an error if the broker cannot open a channel or fetch work.
    pub async fn receive(&self) -> Result<Option<RabbitMqDelivery>> {
        let (connection, idle) = {
            let mut session = self.session().await?;
            (Arc::clone(&session.connection), session.idle.take())
        };
        let channel = match idle {
            Some(channel) if channel.status().connected() => channel,
            _ => connection.create_channel().await.map_err(delivery_error)?,
        };
        // If this future is cancelled, drop the channel so any message
        // fetched by the broker can be redelivered.
        let opts = BasicGetOptions::default();
        let message = channel.basic_get(self.name.clone(), opts).await;
        match message.map_err(delivery_error)? {
            Some(message) => Ok(Some(RabbitMqDelivery {
                delivery: message.delivery,
                _channel: channel,
            })),
            None => {
                let mut session = self.session.lock().await;
                if Arc::ptr_eq(&connection, &session.connection)
                    && channel.status().connected()
                    && session.idle.is_none()
                {
                    session.idle = Some(channel);
                }
                Ok(None)
            }
        }
    }
}

impl TaskQueue for RabbitMqTaskQueue {
    async fn enqueue<T: Task>(&self, task: T) -> Result<TaskId> {
        let (id, body) = TaskPayload::encode(task)?;
        let options = BasicPublishOptions {
            mandatory: true,
            ..Default::default()
        };
        let properties = BasicProperties::default()
            .with_delivery_mode(2)
            .with_content_type("application/json".into())
            .with_message_id(id.to_string().into());
        let exchange = ShortString::default();
        let key = self.name.clone();
        let publisher = self.session().await?.publisher.clone();
        let confirm = publisher
            .basic_publish(exchange, key, options, &body, properties)
            .await
            .map_err(enqueue_error)?;
        match confirm.await.map_err(enqueue_error)? {
            Confirmation::Ack(None) => Ok(id),
            Confirmation::Ack(Some(_)) | Confirmation::Nack(_) => {
                let msg = "broker returned or rejected publish";
                Err(TaskQueueError::Enqueue(msg.into()))
            }
            Confirmation::NotRequested => Err(TaskQueueError::Enqueue(
                "publisher confirm was disabled".into(),
            )),
        }
    }
}

/// An unacknowledged RabbitMQ message.
pub struct RabbitMqDelivery {
    delivery: Delivery,
    _channel: Channel,
}

impl fmt::Debug for RabbitMqDelivery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RabbitMqDelivery")
            .field("delivery_tag", &self.delivery.delivery_tag)
            .finish_non_exhaustive()
    }
}

impl RabbitMqDelivery {
    /// Parse the envelope. Malformed messages can still be rejected.
    ///
    /// # Errors
    /// Returns an error if the envelope is invalid.
    pub fn task(&self) -> Result<TaskPayload> {
        TaskPayload::from_bytes(&self.delivery.data)
    }

    /// Acknowledge successful handling.
    ///
    /// # Errors
    /// Returns an error if the acknowledgement could not be sent.
    pub async fn ack(self) -> Result<()> {
        let sent = self
            .delivery
            .ack(BasicAckOptions::default())
            .await
            .map_err(delivery_error)?;
        sent_ack(sent)
    }

    /// Reject the task. If requeue is false, RabbitMQ discards it or
    /// sends it to the configured dead-letter exchange.
    ///
    /// # Errors
    /// Returns an error if the rejection could not be sent.
    pub async fn reject(self, requeue: bool) -> Result<()> {
        let sent = self
            .delivery
            .reject(BasicRejectOptions { requeue })
            .await
            .map_err(delivery_error)?;
        sent_ack(sent)
    }
}

fn sent_ack(sent: bool) -> Result<()> {
    if sent {
        Ok(())
    } else {
        Err(TaskQueueError::Delivery(
            "acknowledgement was not sent".into(),
        ))
    }
}

fn unavailable(error: lapin::Error) -> TaskQueueError {
    TaskQueueError::Unavailable(error.to_string())
}

fn enqueue_error(error: lapin::Error) -> TaskQueueError {
    TaskQueueError::Enqueue(error.to_string())
}

fn delivery_error(error: lapin::Error) -> TaskQueueError {
    TaskQueueError::Delivery(error.to_string())
}

#[cfg(test)]
mod tests;

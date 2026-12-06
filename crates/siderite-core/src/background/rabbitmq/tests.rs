#![allow(clippy::unwrap_used)]

use super::*;
use lapin::options::QueueDeleteOptions;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Work(String);

impl Task for Work {
    const NAME: &'static str = "test.work";
}

#[tokio::test]
async fn invalid_queue_names_are_rejected_before_connecting() {
    for name in [String::new(), "é".repeat(128)] {
        let result = RabbitMqTaskQueue::connect("invalid URL", &name).await;
        assert!(matches!(result, Err(TaskQueueError::Unavailable(msg))
            if msg == "queue name must have between 1 and 255 bytes"));
    }
}

async fn next(queue: &RabbitMqTaskQueue) -> RabbitMqDelivery {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(delivery) = queue.receive().await.unwrap() {
                break delivery;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
#[ignore = "requires RABBITMQ_URL"]
async fn recovers_the_connection_and_reuses_the_empty_poll_channel() {
    let url = std::env::var("RABBITMQ_URL").unwrap();
    let name = format!("siderite-test-{}", Uuid::new_v4());
    let queue = RabbitMqTaskQueue::connect(&url, &name).await.unwrap();
    let result = tokio::spawn(delivery_contract(queue)).await;

    // Clean up the isolated queue even if an assertion in the contract fails.
    let config = ConnectionProperties::default();
    let cleanup = Connection::connect(&url, config).await.unwrap();
    let channel = cleanup.create_channel().await.unwrap();
    let options = QueueDeleteOptions::default();
    channel.queue_delete(name.into(), options).await.unwrap();
    result.unwrap();
}

async fn delivery_contract(queue: RabbitMqTaskQueue) {
    assert!(queue.receive().await.unwrap().is_none());
    let idle = queue.session.lock().await.idle.clone().unwrap();
    assert!(queue.receive().await.unwrap().is_none());
    let id = queue.session.lock().await.idle.as_ref().map(Channel::id);
    assert_eq!(id, Some(idle.id()));
    drop(idle);

    let id = queue.enqueue(Work("persisted".into())).await.unwrap();
    let first = next(&queue).await;
    assert_eq!(first.task().unwrap().id(), id);
    assert!(queue.receive().await.unwrap().is_none());
    drop(first);

    let abandoned = next(&queue).await;
    assert_eq!(abandoned.task().unwrap().id(), id);
    {
        let session = queue.session.lock().await;
        let reason = "simulate a disconnected worker".into();
        session.connection.close(200, reason).await.unwrap();
    }
    let recovered = queue.clone();
    let delivery = next(&recovered).await;
    assert!(abandoned.ack().await.is_err());
    let payload = delivery.task().unwrap();
    assert_eq!(payload.id(), id);
    assert_eq!(payload.decode::<Work>().unwrap(), Work("persisted".into()));
    delivery.ack().await.unwrap();

    let id = recovered.enqueue(Work("reconnected".into())).await.unwrap();
    let delivery = next(&queue).await;
    assert_eq!(delivery.task().unwrap().id(), id);
    delivery.reject(false).await.unwrap();
    assert!(queue.receive().await.unwrap().is_none());
}

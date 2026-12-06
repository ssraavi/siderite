//! Redis task queue with expiring delivery leases.

use super::QueueResult as Result;
use super::{Task, TaskId, TaskPayload, TaskQueue, TaskQueueError};
use redis::Script;
use redis::aio::ConnectionManager;
use std::{fmt, time::Duration};
use uuid::Uuid;

type Received = Result<Option<RedisDelivery>>;

const ENQUEUE: &str = r"
local now = redis.call('TIME')
local ms = now[1] * 1000 + math.floor(now[2] / 1000)
redis.call('HSET', KEYS[2], ARGV[1], ARGV[2])
redis.call('ZADD', KEYS[1], ms, ARGV[1])
";

const RECEIVE: &str = r"
local now = redis.call('TIME')
local ms = now[1] * 1000 + math.floor(now[2] / 1000)
local ready = redis.call('ZRANGEBYSCORE', KEYS[1], '-inf', ms, 'LIMIT', 0, 1)
local id = ready[1]
if not id then return nil end
local payload = redis.call('HGET', KEYS[2], id)
if not payload then
    redis.call('ZREM', KEYS[1], id)
    redis.call('HDEL', KEYS[3], id)
    return redis.error_reply('Missing queued payload for task ' .. id)
end
local deadline = ms + tonumber(ARGV[1])
if deadline >= 9007199254740992 then
    return redis.error_reply('Lease exceeds exact timestamp range')
end
redis.call('ZADD', KEYS[1], deadline, id)
redis.call('HSET', KEYS[3], id, ARGV[2])
return {id, payload}
";

const SETTLE: &str = r"
if redis.call('HGET', KEYS[3], ARGV[1]) ~= ARGV[2] then return 0 end
if ARGV[3] == '1' then
    local now = redis.call('TIME')
    local ms = now[1] * 1000 + math.floor(now[2] / 1000)
    redis.call('ZADD', KEYS[1], ms, ARGV[1])
else
    redis.call('ZREM', KEYS[1], ARGV[1])
    redis.call('HDEL', KEYS[2], ARGV[1])
end
redis.call('HDEL', KEYS[3], ARGV[1])
return 1
";

/// A Redis-backed queue. Configure Redis persistence and a no-eviction
/// policy according to the application's durability requirements.
#[derive(Clone)]
pub struct RedisTaskQueue {
    connection: ConnectionManager,
    keys: [String; 3],
}

impl fmt::Debug for RedisTaskQueue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RedisTaskQueue")
            .field("queue_key", &self.keys[0])
            .finish_non_exhaustive()
    }
}

impl RedisTaskQueue {
    /// Connect to Redis 6.2 or later. All processes using the same queue
    /// must use the same database and name.
    ///
    /// # Errors
    /// Returns an error if the URL, queue name or connection is invalid.
    pub async fn connect(url: &str, name: &str) -> Result<Self> {
        if name.is_empty() {
            return Err(TaskQueueError::Unavailable("empty queue name".into()));
        }
        // Encode the name so a brace in it cannot alter the hash tag.
        let tag = name.replace('%', "%25").replace('}', "%7D");
        let prefix = format!("siderite:tasks:{{{tag}}}");
        let client = redis::Client::open(url).map_err(unavailable)?;
        let manager = client.get_connection_manager().await;
        let keys = ["ready", "payload", "receipt"];
        Ok(Self {
            connection: manager.map_err(unavailable)?,
            keys: keys.map(|key| format!("{prefix}:{key}")),
        })
    }

    /// Claim one available task for the given visibility timeout. Choose a
    /// lease longer than the expected task runtime. An abandoned claim
    /// becomes available again after the lease expires.
    ///
    /// # Errors
    /// Returns an error for invalid leases or Redis command failures.
    pub async fn receive(&self, lease: Duration) -> Received {
        let millis = lease_millis(lease)?;
        let receipt = Uuid::new_v4().to_string();
        let mut connection = self.connection.clone();
        let result: Option<(String, Vec<u8>)> = Script::new(RECEIVE)
            .key(&self.keys[..])
            .arg(millis)
            .arg(&receipt)
            .invoke_async(&mut connection)
            .await
            .map_err(delivery_error)?;
        Ok(result.map(|(id, body)| RedisDelivery {
            queue: self.clone(),
            id,
            receipt,
            body,
        }))
    }
}

impl TaskQueue for RedisTaskQueue {
    async fn enqueue<T: Task>(&self, task: T) -> Result<TaskId> {
        let (id, body) = TaskPayload::encode(task)?;
        let mut connection = self.connection.clone();
        Script::new(ENQUEUE)
            .key(&self.keys[..2])
            .arg(id.to_string())
            .arg(body)
            .invoke_async::<()>(&mut connection)
            .await
            .map_err(|error| TaskQueueError::Enqueue(error.to_string()))?;
        Ok(id)
    }
}

/// A claimed Redis task. Dropping the delivery leaves its lease in place.
pub struct RedisDelivery {
    queue: RedisTaskQueue,
    id: String,
    receipt: String,
    body: Vec<u8>,
}

impl fmt::Debug for RedisDelivery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RedisDelivery")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl RedisDelivery {
    /// Parse the envelope. A worker can acknowledge a malformed message
    /// after recording it for inspection.
    ///
    /// # Errors
    /// Returns an error if the envelope is invalid.
    pub fn task(&self) -> Result<TaskPayload> {
        TaskPayload::from_bytes(&self.body)
    }

    /// Remove the task after successful handling.
    ///
    /// # Errors
    /// Returns an error if the claim is stale or Redis cannot acknowledge it.
    pub async fn ack(self) -> Result<()> {
        self.settle(false).await
    }

    /// Reject the task. If requeue is true, make it available immediately.
    ///
    /// # Errors
    /// Returns an error if the claim is stale or Redis cannot settle it.
    pub async fn reject(self, requeue: bool) -> Result<()> {
        self.settle(requeue).await
    }

    async fn settle(self, requeue: bool) -> Result<()> {
        let mut connection = self.queue.connection.clone();
        let settled: bool = Script::new(SETTLE)
            .key(&self.queue.keys[..])
            .arg(&self.id)
            .arg(&self.receipt)
            .arg(u8::from(requeue))
            .invoke_async(&mut connection)
            .await
            .map_err(delivery_error)?;
        if settled {
            Ok(())
        } else {
            Err(TaskQueueError::Delivery("claim is stale".into()))
        }
    }
}

fn lease_millis(lease: Duration) -> Result<u64> {
    let error = |_| TaskQueueError::Delivery("lease is too long".into());
    let millis = u64::try_from(lease.as_millis()).map_err(error)?;
    if millis == 0 {
        return Err(TaskQueueError::Delivery("lease is below 1 ms".into()));
    }
    Ok(millis)
}

fn unavailable(error: redis::RedisError) -> TaskQueueError {
    TaskQueueError::Unavailable(error.to_string())
}

fn delivery_error(error: redis::RedisError) -> TaskQueueError {
    TaskQueueError::Delivery(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn empty_queue_name_is_rejected_before_connecting() {
        let result = RedisTaskQueue::connect("invalid URL", "").await;
        assert!(matches!(result, Err(TaskQueueError::Unavailable(msg))
            if msg == "empty queue name"));
    }

    #[test]
    fn leases_must_fit_in_milliseconds() {
        assert!(lease_millis(Duration::ZERO).is_err());
        assert!(lease_millis(Duration::from_nanos(999_999)).is_err());
        assert!(lease_millis(Duration::MAX).is_err());
        assert!(matches!(lease_millis(Duration::from_millis(1)), Ok(1)));
    }

    #[tokio::test]
    async fn rediss_starts_a_tls_handshake() -> std::io::Result<()> {
        use tokio::io::AsyncReadExt;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("rediss://{}", listener.local_addr()?);
        let client = redis::Client::open(url).map_err(std::io::Error::other)?;
        let server = async {
            let (mut stream, _) = listener.accept().await?;
            // A TLS handshake starts with record type 22.
            assert_eq!(stream.read_u8().await?, 22);
            Ok::<_, std::io::Error>(())
        };
        let test = async {
            let connect = client.get_multiplexed_async_connection();
            let (server, client) = tokio::join!(server, connect);
            assert!(client.is_err(), "the fixture closes after ClientHello");
            server
        };
        tokio::time::timeout(Duration::from_secs(5), test).await?
    }
}

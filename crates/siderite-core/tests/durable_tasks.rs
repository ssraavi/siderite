//! Live delivery and redelivery contracts for durable task queues.
#![cfg(feature = "task-redis")]
#![allow(clippy::unwrap_used)]

use serde::{Deserialize, Serialize};
use siderite_core::{Task, TaskQueue};
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Work(String);

impl Task for Work {
    const NAME: &'static str = "test.work";
}

#[tokio::test]
#[ignore = "requires REDIS_URL"]
async fn redis_redelivers_expired_leases_and_fences_stale_acks() {
    use siderite_core::background::redis::RedisTaskQueue;

    let url = std::env::var("REDIS_URL").unwrap();
    let client = redis::Client::open(url.as_str()).unwrap();
    let db = client.get_connection_info().redis_settings().db();
    assert_eq!(db, 15, "REDIS_URL must select database 15");
    let name = Uuid::new_v4().to_string();
    let producer = RedisTaskQueue::connect(&url, &name).await.unwrap();
    let id = producer.enqueue(Work("persisted".into())).await.unwrap();
    drop(producer);

    let worker = RedisTaskQueue::connect(&url, &name).await.unwrap();
    assert!(worker.receive(Duration::ZERO).await.is_err());
    let lease = Duration::from_millis(200);
    let first = worker.receive(lease).await.unwrap().unwrap();
    assert_eq!(first.task().unwrap().id(), id);
    let redelivered = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(delivery) = worker.receive(lease).await.unwrap() {
                break delivery;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    assert!(first.ack().await.is_err());
    let payload = redelivered.task().unwrap();
    assert_eq!(payload.id(), id);
    assert_eq!(payload.decode::<Work>().unwrap(), Work("persisted".into()));
    redelivered.ack().await.unwrap();
    assert!(worker.receive(lease).await.unwrap().is_none());
}

#[tokio::test]
#[ignore = "requires REDIS_URL"]
async fn redis_discards_a_missing_payload_and_continues_processing() {
    use redis::AsyncCommands;
    use siderite_core::background::redis::RedisTaskQueue;

    let url = std::env::var("REDIS_URL").unwrap();
    let client = redis::Client::open(url.as_str()).unwrap();
    let db = client.get_connection_info().redis_settings().db();
    assert_eq!(db, 15, "REDIS_URL must select database 15");
    let mut db = client.get_multiplexed_async_connection().await.unwrap();
    let name = Uuid::new_v4().to_string();
    let queue = RedisTaskQueue::connect(&url, &name).await.unwrap();
    let missing = queue.enqueue(Work("missing".into())).await.unwrap();
    let kept = queue.enqueue(Work("kept".into())).await.unwrap();
    let prefix = format!("siderite:tasks:{{{name}}}");
    let hash = format!("{prefix}:payload");
    let id = missing.to_string();
    let ready = format!("{prefix}:ready");
    let _: usize = db.zadd(ready, &id, 0).await.unwrap();
    let removed: usize = db.hdel(&hash, &id).await.unwrap();
    assert_eq!(removed, 1);
    let lease = Duration::from_secs(1);
    let error = queue.receive(lease).await.unwrap_err();
    assert!(error.to_string().contains(&id));
    let delivery = queue.receive(lease).await.unwrap().unwrap();
    assert_eq!(delivery.task().unwrap().id(), kept);
    delivery.reject(true).await.unwrap();
    let delivery = queue.receive(lease).await.unwrap().unwrap();
    assert_eq!(delivery.task().unwrap().id(), kept);
    delivery.reject(false).await.unwrap();
    assert!(queue.receive(lease).await.unwrap().is_none());
}

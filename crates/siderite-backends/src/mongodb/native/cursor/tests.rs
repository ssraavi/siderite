#![allow(clippy::unwrap_used)]

use super::{Pool, Target, run};
use crate::mongodb::compile::Read;
use crate::mongodb::native::conn::{Address, ConnSpec};
use crate::mongodb::native::pool::PoolSpec;
use crate::mongodb::native::{Native, NativeError, WriteSpec, wire};
use ::mongodb::bson::{Document, deserialize_from_slice, doc};
use siderite_orm::QueryError;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const WAIT: Duration = Duration::from_secs(5);
const TARGET: Target<'static> = Target {
    db: "test",
    collection: "items",
    read_concern: None,
    read_preference: None,
};

/// One socket with scripted replies so a request can be dropped after the
/// peer receives its command and before the peer sends any reply bytes.
struct Peer {
    stream: TcpStream,
    request_id: i32,
}

impl Peer {
    async fn connect() -> (Self, Arc<Pool>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local = listener.local_addr().unwrap().to_string();
        let spec = PoolSpec {
            seeds: vec![Address::parse(&local).unwrap()],
            follow_members: false,
            set_name: None,
            max_connections: 1,
            wait_timeout: WAIT,
            connect: ConnSpec {
                connect_timeout: WAIT,
                app_name: None,
                tls: None,
                api_fields: Arc::from([]),
                load_balanced: false,
                router_only: false,
                auth: None,
            },
        };
        let handshake = async {
            let (stream, _) = listener.accept().await.unwrap();
            let mut peer = Self {
                stream,
                request_id: 0,
            };
            peer.receive("hello").await;
            peer.reply(doc! {
                "ok": 1,
                "isWritablePrimary": true,
                "maxWireVersion": 13,
            })
            .await;
            peer
        };
        let connect = async { tokio::join!(handshake, Pool::connect(spec)) };
        let (peer, pool) = tokio::time::timeout(WAIT, connect).await.unwrap();
        (peer, Arc::new(pool.unwrap()))
    }

    async fn receive(&mut self, command: &str) -> Document {
        let mut header = [0; wire::HEADER_LEN];
        tokio::time::timeout(WAIT, self.stream.read_exact(&mut header))
            .await
            .unwrap()
            .unwrap();
        let mut message = header.to_vec();
        message.resize(wire::message_len(&header).unwrap(), 0);
        self.stream
            .read_exact(&mut message[wire::HEADER_LEN..])
            .await
            .unwrap();
        self.request_id = i32::from_le_bytes(header[4..8].try_into().unwrap());
        let doc: Document = deserialize_from_slice(wire::request_body(&message)).unwrap();
        assert_eq!(
            doc.keys().next().map(String::as_str),
            Some(command),
            "{doc:?}"
        );
        doc
    }

    async fn during<T, F>(&mut self, operation: Pin<&mut F>, command: &str)
    where
        F: Future<Output = T>,
    {
        tokio::select! {
            _ = operation => panic!("finished before {command} arrived"),
            _ = self.receive(command) => {}
        }
    }

    async fn reply(&mut self, reply: Document) {
        let mut message = Vec::new();
        wire::begin_request(&mut message);
        reply.to_writer(&mut message).unwrap();
        wire::finish_request(&mut message, 1).unwrap();
        message[8..12].copy_from_slice(&self.request_id.to_le_bytes());
        self.stream.write_all(&message).await.unwrap();
    }

    async fn batch(&mut self, field: &str, id: i64) {
        self.reply(doc! {
            "ok": 1,
            "cursor": { "id": id, "ns": "test.items", field: [{ "n": 1 }] },
        })
        .await;
    }

    async fn expect_kill(&mut self, id: i64) {
        let command = self.receive("killCursors").await;
        assert_eq!(
            command,
            doc! { "killCursors": "items", "cursors": [id], "$db": "test" }
        );
        self.reply(doc! { "ok": 1, "cursorsKilled": [id] }).await;
    }

    async fn reuse(&mut self, pool: &Arc<Pool>) {
        // Let cleanup tasks queue for the sole lease.
        tokio::task::yield_now().await;
        let mut seen = false;
        let mut accept = |_: &_| Ok(());
        let find = Read::Find(Box::default());
        let read = run(pool, &TARGET, &find, &mut accept, &mut seen);
        let mut read = Box::pin(read);
        self.during(read.as_mut(), "find").await;
        self.batch("firstBatch", 0).await;
        tokio::time::timeout(WAIT, read).await.unwrap().unwrap();
        assert!(seen);
    }
}

#[tokio::test]
async fn exhausted_cursor_sends_no_kill() {
    let (mut peer, pool) = Peer::connect().await;
    let find = Read::Find(Box::default());
    let mut count = 0;
    let mut accept = |_: &_| {
        count += 1;
        Ok(())
    };
    let mut seen = false;
    let read = run(&pool, &TARGET, &find, &mut accept, &mut seen);
    let mut read = Box::pin(read);
    peer.during(read.as_mut(), "find").await;
    peer.batch("firstBatch", 41).await;
    peer.during(read.as_mut(), "getMore").await;
    peer.batch("nextBatch", 0).await;
    tokio::time::timeout(WAIT, read).await.unwrap().unwrap();
    assert_eq!(count, 2);
    peer.reuse(&pool).await;
}

#[tokio::test]
async fn cancelled_get_more_only_kills_a_cursor_the_reply_leaves_open() {
    for id in [0, 41, 42] {
        let (mut peer, pool) = Peer::connect().await;
        let find = Read::Find(Box::default());
        let mut seen = false;
        let mut accept = |_: &_| Ok(());
        let read = run(&pool, &TARGET, &find, &mut accept, &mut seen);
        let mut read = Box::pin(read);
        peer.during(read.as_mut(), "find").await;
        peer.batch("firstBatch", 41).await;
        peer.during(read.as_mut(), "getMore").await;
        drop(read);
        assert!(seen);
        tokio::task::yield_now().await;
        peer.batch("nextBatch", id).await;
        if id != 0 {
            peer.expect_kill(id).await;
        }
        peer.reuse(&pool).await;
    }
}

#[tokio::test]
async fn rejected_batch_kills_the_cursor_even_if_the_kill_is_cancelled() {
    for cancel in [false, true] {
        let (mut peer, pool) = Peer::connect().await;
        let find = Read::Find(Box::default());
        let mut seen = false;
        let mut reject = |_: &_| Err(QueryError::Model("stop".into()).into());
        let read = run(&pool, &TARGET, &find, &mut reject, &mut seen);
        let mut read = Box::pin(read);
        peer.during(read.as_mut(), "find").await;
        peer.batch("firstBatch", 41).await;
        peer.during(read.as_mut(), "killCursors").await;
        if cancel {
            drop(read);
            peer.reply(doc! { "ok": 1, "cursorsKilled": [41_i64] })
                .await;
        } else {
            peer.reply(doc! { "ok": 1, "cursorsKilled": [41_i64] })
                .await;
            let result = tokio::time::timeout(WAIT, read).await.unwrap();
            assert!(matches!(result, Err(NativeError::Orm(_))));
        }
        peer.reuse(&pool).await;
    }
}

#[tokio::test]
async fn cancelled_insert_drains_the_reply_before_reusing_the_connection() {
    let (mut peer, pool) = Peer::connect().await;
    let native = Native {
        pool,
        db: TARGET.db.into(),
        read_concern: None,
        read_preference: None,
        writes: WriteSpec {
            enabled: true,
            write_concern: None,
            retry_writes: false,
            selection_timeout: WAIT,
            max_write_batch: None,
        },
        sessions: Default::default(),
    };
    let docs = [doc! { "_id": 1 }];
    let mut insert = Box::pin(native.insert(TARGET.collection, &docs));
    peer.during(insert.as_mut(), "insert").await;
    drop(insert);
    peer.reply(doc! { "ok": 1, "n": 1 }).await;
    peer.reuse(&native.pool).await;
}

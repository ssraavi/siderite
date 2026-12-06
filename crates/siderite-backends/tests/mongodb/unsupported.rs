use crate::common::Book;
use crate::fixtures::{TestDb, is_capability};
use siderite_backends::mongodb::MongoBackend;
use siderite_orm::Model as _;
use siderite_orm::{BackendError, Db, Feature, IsolationLevel, OrmError};

#[tokio::test]
#[ignore = "requires explicit live-suite selection"]
async fn unsupported_features_fail_before_any_io() {
    // Nothing listens here: any I/O would fail with a connection error.
    let client = mongodb::Client::with_uri_str(
        "mongodb://127.0.0.1:1/?serverSelectionTimeoutMS=100&directConnection=true",
    )
    .await
    .unwrap();
    let db = Db::new(MongoBackend::from_client(client, "nowhere"));
    let books = || Book::objects(&db);

    let r = books().select_for_update().all().await;
    assert!(is_capability(&r, Feature::RowLocking), "{r:?}");
    let r = books().skip_locked().all().await;
    assert!(
        is_capability(&r, Feature::RowLocking) || is_capability(&r, Feature::LockModifiers),
        "{r:?}"
    );
    for r in [
        db.raw_sql("SELECT 1", vec![]).await.map(|_| ()),
        db.raw_execute("DELETE FROM x", vec![]).await.map(|_| ()),
        db.execute_script("CREATE TABLE x (id INT)").await,
    ] {
        assert!(is_capability(&r, Feature::RawSql), "{r:?}");
    }
    // Isolation levels are rejected before a session starts.
    let r: Result<(), OrmError> = db
        .transaction_with(IsolationLevel::ReadCommitted, |_| async { Ok(()) })
        .await;
    assert!(
        is_capability(&r, Feature::Isolation(IsolationLevel::ReadCommitted)),
        "{r:?}"
    );
    // Whereas a supported plan does reach the network.
    let r = books().count().await;
    assert!(
        matches!(r, Err(OrmError::Backend(BackendError::Connection(_)))),
        "{r:?}"
    );
}

#[tokio::test]
#[ignore = "requires explicit MONGODB_URL and an isolated live service"]
async fn raw_commands_reach_the_server() {
    let Some(t) = TestDb::open().await else {
        return;
    };
    let reply = t
        .backend
        .raw_command(mongodb::bson::doc! { "ping": 1 })
        .await
        .unwrap();
    assert_eq!(reply.get_f64("ok").unwrap(), 1.0);
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit MONGODB_URL and an isolated live service"]
async fn raw_cursor_command_fetches_more_batches() {
    let Some(t) = TestDb::open().await else {
        return;
    };
    t.backend
        .raw_command(mongodb::bson::doc! {
            "insert": "items", "documents": [{ "_id": 1 }, { "_id": 2 }],
        })
        .await
        .unwrap();
    let mut cursor = t
        .backend
        .raw_cursor_command(mongodb::bson::doc! {
            "find": "items", "sort": { "_id": 1 }, "batchSize": 1,
        })
        .await
        .unwrap();
    assert!(cursor.advance().await.unwrap());
    assert_eq!(
        cursor
            .deserialize_current()
            .unwrap()
            .get_i32("_id")
            .unwrap(),
        1
    );
    assert!(cursor.advance().await.unwrap());
    assert_eq!(
        cursor
            .deserialize_current()
            .unwrap()
            .get_i32("_id")
            .unwrap(),
        2
    );
    assert!(!cursor.advance().await.unwrap());
    t.cleanup().await;
}

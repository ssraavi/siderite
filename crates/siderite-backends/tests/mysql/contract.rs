//! Shared ORM contracts (`tests/common`) run against live MySQL.

use super::common;
use super::fixture::TestDb;

#[tokio::test]
#[ignore = "requires explicit MYSQL_URL and an isolated live service"]
async fn window_frames() {
    let t = TestDb::open().await.unwrap();
    common::seed(&t.db).await;
    common::frames::window_frames(&t.db).await;
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit MYSQL_URL and an isolated live service"]
async fn grouped_windows_and_scalar_subqueries() {
    let t = TestDb::open().await.unwrap();
    common::seed(&t.db).await;
    common::grouped::grouped_windows(&t.db).await;
    common::grouped::unbounded_scalar_subqueries(&t.db).await;
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit MYSQL_URL and an isolated live service"]
async fn join_kinds() {
    let t = TestDb::open().await.unwrap();
    let s = common::seed(&t.db).await;
    common::joins::join_kinds(&t.db, &s).await;
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit MYSQL_URL and an isolated live service"]
async fn array_agg() {
    let t = TestDb::open().await.unwrap();
    let s = common::seed(&t.db).await;
    common::array_agg::array_agg(&t.db, &s).await;
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit MYSQL_URL and an isolated live service"]
async fn prefetch_relations() {
    let t = TestDb::open().await.unwrap();
    let s = common::seed(&t.db).await;
    common::prefetch::prefetch_relations(&t.db, &s).await;
    t.cleanup().await;
}

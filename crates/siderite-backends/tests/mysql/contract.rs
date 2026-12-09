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

//! Shared ORM contracts (`tests/common`) run against live MongoDB.

use crate::common;
use crate::fixtures::TestDb;

#[tokio::test]
#[ignore = "requires explicit MONGODB_URL and an isolated live service"]
async fn window_frames() {
    let (t, _) = TestDb::seeded().await.unwrap();
    common::frames::window_frames(&t.db).await;
    t.cleanup().await;
}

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

#[tokio::test]
#[ignore = "requires explicit MONGODB_URL and an isolated live service"]
async fn grouped_windows_and_scalar_subqueries() {
    let (t, _) = TestDb::seeded().await.unwrap();
    common::grouped::grouped_windows(&t.db).await;
    common::grouped::unbounded_scalar_subqueries(&t.db).await;
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit MONGODB_URL and an isolated live service"]
async fn scalar_subquery_with_several_rows_fails() {
    use crate::common::{Author, Book};
    use siderite_orm::{Expr, Model};
    let (t, _) = TestDb::seeded().await.unwrap();
    let outer = Author::id.outer_ref();
    let titles = Book::objects(&t.db)
        .filter(Book::author.expr().eq(outer))
        .subquery(Book::title);
    let result = Author::objects(&t.db)
        .annotate("title", Expr::subquery(titles))
        .all_annotated()
        .await;
    let error = result.unwrap_err().to_string();
    assert!(error.contains("more than one row"), "{error}");
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit MONGODB_URL and an isolated live service"]
async fn join_kinds() {
    let (t, s) = TestDb::seeded().await.unwrap();
    common::joins::join_kinds(&t.db, &s).await;
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit MONGODB_URL and an isolated live service"]
async fn array_agg() {
    let (t, s) = TestDb::seeded().await.unwrap();
    common::array_agg::array_agg(&t.db, &s).await;
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit MONGODB_URL and an isolated live service"]
async fn prefetch_relations() {
    let (t, s) = TestDb::seeded().await.unwrap();
    common::prefetch::prefetch_relations(&t.db, &s).await;
    t.cleanup().await;
}

//! `ArrayAgg` contract for the backends that support it: plain,
//! `DISTINCT`, filtered and empty aggregates decode as JSON arrays that
//! keep `NULL` elements.
//!
//! Seeded pages: Rust 300, Async none, SQL 150, Go 200, Zig 120.

use super::{Book, Seed};
use serde_json::{Value as Json, json};
use siderite_orm::{ArrayAgg, Db, Expr, Model, ModelOps, Value};

/// The single aggregate `agg` over every book, as a sorted JSON array, or
/// `None` for SQL `NULL`.
async fn array(db: &Db, agg: impl Into<Expr>) -> Option<Vec<Json>> {
    let row = Book::objects(db).aggregate([("a", agg)]).await.unwrap();
    match row.get("a") {
        Some(Value::Json(Json::Array(items))) => {
            let mut items = items.clone();
            items.sort_by_key(ToString::to_string);
            Some(items)
        }
        Some(Value::Null) | None => None,
        other => panic!("ArrayAgg decoded as {other:?}"),
    }
}

/// Assert the contract; `seed` must be fresh.
pub async fn array_agg(db: &Db, seed: &Seed) {
    let titles = array(db, ArrayAgg::of(Book::title)).await.unwrap();
    let expected = json!(["Async", "Go", "Rust", "SQL", "Zig"]);
    assert_eq!(titles, expected.as_array().unwrap().clone());

    let liked = ArrayAgg::of(Book::pages).filter(Book::likes.ge(5_i64));
    let liked = array(db, liked).await.unwrap();
    assert_eq!(liked, [json!(150), json!(300), Json::Null]);

    let none = ArrayAgg::of(Book::pages).filter(Book::likes.gt(99_i64));
    assert_eq!(array(db, none).await, None);

    let mut lower = Book::new("rust", seed.ann.id);
    lower.save(db).await.unwrap();
    let mut again = Book::new("Rust", seed.bob.id);
    again.save(db).await.unwrap();
    let distinct = array(db, ArrayAgg::of(Book::title).distinct()).await;
    let expected = json!(["Async", "Go", "Rust", "SQL", "Zig", "rust"]);
    assert_eq!(distinct.unwrap(), expected.as_array().unwrap().clone());

    // Seven books, two with no pages (Async and the new ones).
    let pages = array(db, ArrayAgg::of(Book::pages).distinct()).await;
    let pages = pages.unwrap();
    assert_eq!(pages.len(), 5, "{pages:?}");
    assert!(pages.contains(&Json::Null));
}

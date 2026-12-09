//! Window-frame contract shared by every backend suite.
//!
//! Seeded likes in id order: Rust 10, Async 5, SQL 8, Go 1, Zig 3.

use super::Book;
use siderite_orm::{Count, Db, FirstValue, FrameBound, LastValue, Model};
use siderite_orm::{OrmError, QueryError, RowNumber, Sum, Window, WindowFunc};

type Values = Result<Vec<Option<i64>>, OrmError>;

/// `window` annotated on every book, in id order.
async fn values(db: &Db, window: Window) -> Values {
    let rows = Book::objects(db)
        .annotate("w", window)
        .order_by([Book::id.asc()])
        .all_annotated()
        .await?;
    Ok(rows
        .into_iter()
        .map(|(_, row)| row.get_as::<Option<i64>>("w").unwrap())
        .collect())
}

fn sum() -> Window {
    Window::over(WindowFunc::Aggregate(Sum::of(Book::likes)))
}

fn by_id(window: Window) -> Window {
    window.order_by([Book::id.asc()])
}

/// Assert `ROWS` and `RANGE` frames, the default frame and frame errors.
pub async fn window_frames(db: &Db) {
    use FrameBound::{CurrentRow, Following, Preceding, UnboundedFollowing};
    let moving = by_id(sum()).rows(Preceding(1), CurrentRow);
    let moving = values(db, moving).await.unwrap();
    assert_eq!(moving, [Some(10), Some(15), Some(13), Some(9), Some(4)]);

    let rest = by_id(sum()).rows(CurrentRow, UnboundedFollowing);
    let rest = values(db, rest).await.unwrap();
    assert_eq!(rest, [Some(27), Some(17), Some(12), Some(4), Some(3)]);

    let running = values(db, by_id(sum())).await.unwrap();
    assert_eq!(running, [Some(10), Some(15), Some(23), Some(24), Some(27)]);

    // Likes within two of the current row's: sorted 1, 3, 5, 8, 10.
    let near = sum()
        .order_by([Book::likes.asc()])
        .range(Preceding(2), Following(2));
    let near = values(db, near).await.unwrap();
    assert_eq!(near, [Some(18), Some(8), Some(18), Some(4), Some(9)]);

    let count = Window::over(WindowFunc::Aggregate(Count::all()));
    let count = by_id(count).rows(Preceding(1), CurrentRow);
    let count = values(db, count).await.unwrap();
    assert_eq!(count, [Some(1), Some(2), Some(2), Some(2), Some(2)]);

    let first = by_id(FirstValue::new(Book::likes));
    let first = first.rows(Preceding(1), CurrentRow);
    let first = values(db, first).await.unwrap();
    assert_eq!(first, [Some(10), Some(10), Some(5), Some(8), Some(1)]);

    let last = by_id(LastValue::new(Book::likes));
    let last = last.rows(CurrentRow, UnboundedFollowing);
    let last = values(db, last).await.unwrap();
    assert_eq!(last, [Some(3); 5]);

    let ranked = by_id(RowNumber::new()).rows(Preceding(1), CurrentRow);
    let error = values(db, ranked).await.unwrap_err();
    assert!(
        matches!(error, OrmError::Query(QueryError::InvalidPlan(_))),
        "{error:?}"
    );
}

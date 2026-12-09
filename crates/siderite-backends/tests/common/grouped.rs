//! Grouped windows and unbounded scalar subqueries, shared by every
//! backend suite.
//!
//! Seeded books per author: Ann (id 1) 2, Bob (2) 1, Cy (3) none,
//! Dee (4) 2. Only Rust has 10 likes.

use super::{Author, Book};
use siderite_orm::{Count, Db, DenseRank, Expr, Model, Sum, Window, WindowFunc};

/// Author, book count, rank by count and running count.
type Ranked = (i64, i64, i64, i64);

/// Windows over groups; the database must be freshly seeded.
pub async fn grouped_windows(db: &Db) {
    let books = || Expr::from(Count::all());
    let running = WindowFunc::Aggregate(Sum::of(books()));
    let running = Window::over(running).order_by([Book::author.asc()]);
    let rows = Book::objects(db)
        .project([Book::author.select()])
        .annotate("n", Count::all())
        .annotate("rank", DenseRank::new().order_by([books().desc()]))
        .annotate("running", running)
        .order_by([Book::author.asc()])
        .values_list::<Ranked, _>(["author_id", "n", "rank", "running"])
        .await
        .unwrap();
    let rows: Vec<_> = rows.iter().map(|&(_, n, r, s)| (n, r, s)).collect();
    assert_eq!(rows, [(2, 1, 2), (1, 2, 3), (2, 1, 5)]);
}

/// Scalar subqueries without a limit: an ungrouped aggregate (one row,
/// even over no input) and a filter matching at most one row.
pub async fn unbounded_scalar_subqueries(db: &Db) {
    let outer = || Book::author.expr().eq(Author::id.outer_ref());
    let mine = || Book::objects(db).filter(outer());
    let count = mine().subquery(("n", Count::all()));
    let top = mine().filter(Book::likes.eq(10_i64)).subquery(Book::title);
    let rows = Author::objects(db)
        .annotate("books", Expr::subquery(count))
        .annotate("top", Expr::subquery(top))
        .order_by([Author::id.asc()])
        .all_annotated()
        .await
        .unwrap();
    let rows: Vec<_> = rows
        .iter()
        .map(|(_, row)| {
            let books: i64 = row.get_as("books").unwrap();
            (books, row.get_as::<Option<String>>("top").unwrap())
        })
        .collect();
    let rust = Some("Rust".to_owned());
    assert_eq!(rows, [(2, rust), (1, None), (0, None), (2, None)]);
}

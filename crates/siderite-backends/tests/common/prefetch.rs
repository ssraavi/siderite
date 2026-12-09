//! `prefetch_related` contract shared by every backend suite: reverse
//! foreign keys, many-to-many in both directions, multi-hop forward keys
//! and nested prefetches.
//!
//! Seeded books: Ann wrote Rust and Async, Bob SQL, Dee Go and Zig; Cy
//! wrote nothing. Ann and Dee are in team Red, Bob in Blue.

use super::{Author, Book, Seed, Tag};
use siderite_orm::{Db, ForeignKey, Model, ModelOps, Prefetch, QuerySet};

fn by_id(db: &Db) -> QuerySet<Book> {
    Book::objects(db).order_by([Book::id.asc()])
}

fn shelf(author: &Author) -> Vec<&str> {
    titles(author.books.iter())
}

fn titles<'a>(books: impl Iterator<Item = &'a Book>) -> Vec<&'a str> {
    books.map(|b| b.title.as_str()).collect()
}

/// Tag Rust with `rust`, Async with `rust` and `async`, SQL with `db`.
async fn tag(db: &Db, seed: &Seed) {
    for (slug, label) in [("rust", "Rust"), ("async", "Async"), ("db", "DB")] {
        Tag::new(slug, label).save(db).await.unwrap();
    }
    for (title, slugs) in [
        ("Rust", &["rust"][..]),
        ("Async", &["rust", "async"]),
        ("SQL", &["db"]),
    ] {
        let slugs = slugs.iter().map(|s| (*s).to_owned());
        seed.book(title).tags(db).add_pks(slugs).await.unwrap();
    }
}

/// Assert every prefetch kind; `seed` must be fresh.
pub async fn prefetch_relations(db: &Db, seed: &Seed) {
    tag(db, seed).await;
    reverse_foreign_keys(db).await;
    many_to_many(db).await;
    multi_hop_and_nested(db).await;
}

async fn reverse_foreign_keys(db: &Db) {
    let authors = Author::objects(db)
        .prefetch_related(Author::books_prefetch().queryset(by_id(db)))
        .order_by([Author::id.asc()])
        .all()
        .await
        .unwrap();
    let books: Vec<_> = authors.iter().map(shelf).collect();
    let ann = ["Rust", "Async"];
    let expected: [&[&str]; 4] = [&ann, &["SQL"], &[], &["Go", "Zig"]];
    assert_eq!(books, expected);
    assert!(authors.iter().all(|a| a.books.is_loaded()));

    let liked = by_id(db).filter(Book::likes.ge(5_i64));
    let authors = Author::objects(db)
        .prefetch_related(Author::books_prefetch().queryset(liked))
        .order_by([Author::id.asc()])
        .all()
        .await
        .unwrap();
    let books: Vec<_> = authors.iter().map(shelf).collect();
    let expected: [&[&str]; 4] = [&["Rust", "Async"], &["SQL"], &[], &[]];
    assert_eq!(books, expected);
}

async fn many_to_many(db: &Db) {
    let books = by_id(db)
        .prefetch_related(Book::tags_prefetch())
        .all()
        .await
        .unwrap();
    let slugs: Vec<Vec<&str>> = books
        .iter()
        .map(|b| b.tag_set.iter().map(|t| t.slug.as_str()).collect())
        .collect();
    let both = ["async", "rust"];
    let expected: [&[&str]; 5] = [&["rust"], &both, &["db"], &[], &[]];
    assert_eq!(slugs, expected);

    let tags = Tag::objects(db)
        .prefetch_related(Tag::books_prefetch().queryset(by_id(db)))
        .all()
        .await
        .unwrap();
    let books: Vec<_> = tags.iter().map(|t| titles(t.books.iter())).collect();
    let expected: [&[&str]; 3] = [&["Async"], &["SQL"], &["Rust", "Async"]];
    assert_eq!(books, expected);
}

async fn multi_hop_and_nested(db: &Db) {
    let team = Book::author_relation().then(Author::team_relation());
    let books = by_id(db).prefetch_related(team).all().await.unwrap();
    let teams: Vec<_> = books
        .iter()
        .map(|b| {
            let author = b.author.cached().unwrap();
            let team = author.team.as_ref().and_then(ForeignKey::cached);
            team.unwrap().name.as_str()
        })
        .collect();
    assert_eq!(teams, ["Red", "Red", "Blue", "Red", "Red"]);

    let nested = Author::books_prefetch()
        .queryset(by_id(db))
        .then(Book::tags_prefetch());
    let authors = Author::objects(db)
        .prefetch_related(nested)
        .order_by([Author::id.asc()])
        .all()
        .await
        .unwrap();
    let ann: Vec<Vec<&str>> = authors[0]
        .books
        .iter()
        .map(|b| b.tag_set.iter().map(|t| t.slug.as_str()).collect())
        .collect();
    assert_eq!(ann, [vec!["rust"], vec!["async", "rust"]]);

    let author = Prefetch::new(Book::author_relation());
    let siblings = author.then(Author::books_prefetch());
    let books = by_id(db).prefetch_related(siblings).all().await.unwrap();
    let shelf = books[0].author.cached().unwrap().books.iter().count();
    assert_eq!(shelf, 2, "Rust's author wrote two books");
}

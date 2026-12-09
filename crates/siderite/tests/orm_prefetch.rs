//! Derived models prefetch reverse foreign keys and many-to-many
//! relations into `RelatedSet` fields on native SQLite.
#![allow(clippy::unwrap_used)]

use serde::Serialize;
use siderite::orm::{Prefetch, RelatedSet, Relation};
use siderite::prelude::*;
use siderite_backends::sqlite::native::NativeSqliteBackend;

#[derive(Debug, Clone, PartialEq, Model, Serialize)]
#[model(table = "authors", ordering = ["id"])]
struct Author {
    #[field(primary_key, auto)]
    id: i64,
    name: String,
    #[field(skip)]
    books: RelatedSet<Book>,
}

#[derive(Debug, Clone, PartialEq, Model, Serialize)]
#[model(table = "books", ordering = ["id"], many_to_many(tags(Tag)))]
struct Book {
    #[field(primary_key, auto)]
    id: i64,
    title: String,
    author: ForeignKey<Author>,
    #[field(skip)]
    #[serde(skip)]
    tag_set: RelatedSet<Tag>,
}

#[derive(Debug, Clone, PartialEq, Model, Serialize)]
#[model(table = "tags", ordering = ["name"])]
struct Tag {
    #[field(primary_key, auto)]
    id: i64,
    name: String,
}

const SCHEMA: &str = "
    CREATE TABLE authors (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
    CREATE TABLE books (id INTEGER PRIMARY KEY, title TEXT NOT NULL,
        author_id INTEGER NOT NULL REFERENCES authors(id));
    CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
    CREATE TABLE books_tags (book_id INTEGER NOT NULL, tag_id INTEGER);
    INSERT INTO authors (name) VALUES ('Ann'), ('Bo'), ('Cy');
    INSERT INTO books (title, author_id) VALUES ('a', 1), ('b', 2), ('c', 1);
    INSERT INTO tags (name) VALUES ('x'), ('y');
    INSERT INTO books_tags VALUES (1, 2), (1, 1), (3, 2);";

#[tokio::test]
async fn derived_models_prefetch_into_related_sets() {
    let backend = NativeSqliteBackend::connect("sqlite::memory:").await;
    let db = Db::new(backend.unwrap());
    db.execute_script(SCHEMA).await.unwrap();

    let author = Relation::new(Book::author, |b| &mut b.author);
    let tags = Prefetch::many_to_many("tags", |b: &mut Book| &mut b.tag_set);
    let books = Prefetch::reverse(author, |a: &mut Author| &mut a.books);
    let authors = Author::objects(&db)
        .prefetch_related(books.then(tags))
        .all()
        .await
        .unwrap();
    let shelves: Vec<Vec<&str>> = authors
        .iter()
        .map(|a| a.books.iter().map(|b| b.title.as_str()).collect())
        .collect();
    assert_eq!(shelves, [vec!["a", "c"], vec!["b"], vec![]]);
    let first: Vec<_> = authors[0]
        .books
        .iter()
        .next()
        .unwrap()
        .tag_set
        .iter()
        .map(|t| t.name.as_str())
        .collect();
    assert_eq!(first, ["x", "y"]);

    let json = serde_json::to_value(&authors[1]).unwrap();
    let expected = serde_json::json!({
        "id": 2, "name": "Bo", "books": [{"id": 2, "title": "b", "author": 2}],
    });
    assert_eq!(json, expected);
}

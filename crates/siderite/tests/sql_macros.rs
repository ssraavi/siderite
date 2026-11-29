//! Compile-time checked SQL (`query!`, `query_as!`, `query_scalar!`) on
//! native SQLite.
//!
//! The queries name the `sqlite_test` database, so they compile from the
//! offline cache in `.siderite/` unless `SIDERITE_DATABASE_URL_SQLITE_TEST`
//! points at a database with `sql_macros_schema.sql`. Regenerate the cache
//! with `siderite sql prepare` (see docs/ORM.md).
#![allow(clippy::unwrap_used)]

use siderite::orm::typed::Timestamp;
use siderite::orm::{Db, OrmError, QueryError};
use siderite_backends::sqlite::native::NativeSqliteBackend;

const SCHEMA: &str = include_str!("sql_macros_schema.sql");

async fn seeded() -> Db {
    let db = Db::new(
        NativeSqliteBackend::connect("sqlite::memory:")
            .await
            .unwrap(),
    );
    db.execute_script(SCHEMA).await.unwrap();
    db.execute_script(
        "INSERT INTO todos (id, title, note, done, due) VALUES
            (1, 'write', 'draft first', 0, NULL),
            (2, 'ship', NULL, 1, '2026-11-29T10:00:00Z');
         INSERT INTO tags VALUES (1, 'docs');",
    )
    .await
    .unwrap();
    db
}

#[tokio::test]
async fn query_decodes_typed_records() {
    let db = seeded().await;
    let rows = siderite::query!(
        db = "sqlite_test",
        "SELECT id, title, note, done FROM todos WHERE id >= ? ORDER BY id",
        1_i64
    )
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(rows.len(), 2);
    // `NOT NULL` columns decode to plain types; `note` is nullable.
    let first: (i64, &str, Option<&str>, bool) = (
        rows[0].id,
        rows[0].title.as_str(),
        rows[0].note.as_deref(),
        rows[0].done,
    );
    assert_eq!(first, (1, "write", Some("draft first"), false));
    assert_eq!(rows[1].note, None);
    assert!(rows[1].done);
}

#[derive(Debug, PartialEq)]
struct Todo {
    id: i64,
    title: String,
    due: Option<Timestamp>,
}

#[tokio::test]
async fn query_as_fills_a_struct_and_reads_timestamps() {
    let db = seeded().await;
    let todo = siderite::query_as!(
        Todo,
        db = "sqlite_test",
        "SELECT id, title, due FROM todos WHERE title = ?",
        "ship"
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(todo.id, 2);
    let due = todo.due.unwrap();
    assert_eq!(due.to_rfc3339(), "2026-11-29T10:00:00+00:00");
}

#[tokio::test]
async fn query_scalar_and_overrides() {
    use siderite::query_scalar;
    let db = seeded().await;
    let n = query_scalar!(db = "sqlite_test", "SELECT COUNT(*) FROM todos")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(n, 2_i64);
    // The outer join makes the `NOT NULL` `label` nullable.
    let labels = siderite::query_scalar!(
        db = "sqlite_test",
        "SELECT t.label FROM todos o LEFT JOIN tags t ON t.todo_id = o.id \
         ORDER BY o.id"
    )
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(labels, [Some("docs".to_owned()), None]);
    let titles = siderite::query_scalar!(
        db = "sqlite_test",
        r#"SELECT max(title) AS "top!: String" FROM todos"#
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(titles, "write");
}

#[tokio::test]
async fn missing_rows_and_execute() {
    let db = seeded().await;
    let missing = siderite::query!(
        db = "sqlite_test",
        "SELECT id FROM todos WHERE id = ?",
        99_i64
    )
    .fetch_optional(&db)
    .await
    .unwrap();
    assert!(missing.is_none());
    let none = siderite::query!(
        db = "sqlite_test",
        "SELECT id FROM todos WHERE id = ?",
        99_i64
    )
    .fetch_one(&db)
    .await;
    assert!(matches!(
        none,
        Err(OrmError::Query(QueryError::DoesNotExist))
    ));
    let changed = siderite::query!(
        db = "sqlite_test",
        "UPDATE todos SET done = 1 WHERE done = ?",
        false
    )
    .execute(&db)
    .await
    .unwrap();
    assert_eq!(changed, 1);
}

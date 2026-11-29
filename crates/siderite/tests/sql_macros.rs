//! Compile-time checked SQL (`query!`, `query_as!`, `query_scalar!`) on
//! native SQLite.
//!
//! The queries name the `sqlite_test` database, so they compile from the
//! offline cache in `.siderite/` unless `SIDERITE_DATABASE_URL_SQLITE_TEST`
//! points at a database with `sql_macros_schema.sql`. Regenerate the cache
//! with `siderite sql prepare` (see docs/ORM.md).
#![allow(clippy::unwrap_used)]

use siderite::orm::typed::Timestamp;
use siderite::orm::{BackendKind, Db, OrmError, QueryError};
use siderite::prelude::*;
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

#[derive(Debug, PartialEq, Model)]
#[model(table = "todos")]
struct TodoModel {
    #[field(primary_key, auto)]
    id: i64,
    title: String,
    note: Option<String>,
    done: bool,
}

#[siderite::sql_query(
    db = "sqlite_test",
    "SELECT id, title, note, done FROM todos WHERE id = ?",
    id: i64
)]
#[derive(Debug, PartialEq)]
struct TodoById;

#[siderite::sql_query(
    dbs = ["sqlite_test", "sqlite_test"],
    file = "tests/queries/todo_by_id.sql",
    id: i64
)]
#[derive(Debug, PartialEq)]
struct TodoFromFile;

#[siderite::sql_query(
    db = "sqlite_test",
    "UPDATE todos SET done = 1 WHERE done = ?",
    done: bool
)]
struct MarkTodosDone;

#[siderite::sql_query(
    db = "sqlite_test",
    "SELECT id, title FROM todos WHERE id = ?",
    __siderite_db: i64
)]
#[derive(Debug, PartialEq)]
struct TodoHygienicDbParam;

#[siderite::sql_query(
    db = "sqlite_test",
    "SELECT id, title FROM todos WHERE id = ?",
    __siderite_decode: i64
)]
#[derive(Debug, PartialEq)]
struct TodoHygienicDecodeParam;

#[tokio::test]
async fn model_check_item_form_file_unchecked_and_dialect_sql() {
    let db = seeded().await;

    let model = siderite::query_as!(
        TodoModel,
        db = "sqlite_test",
        "SELECT id, title, note, done FROM todos WHERE id = ?",
        1_i64
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(model.title, "write");

    let item = TodoById::fetch_one(&db, 1).await.unwrap();
    assert_eq!(item.title, "write");
    assert_eq!(item.note.as_deref(), Some("draft first"));

    let from_file = TodoFromFile::fetch_one(&db, 2).await.unwrap();
    assert_eq!(from_file.title, "ship");
    assert!(from_file.done);

    let hyg_db = TodoHygienicDbParam::fetch_one(&db, 1).await.unwrap();
    assert_eq!(hyg_db.title, "write");
    let hyg_dec = TodoHygienicDecodeParam::fetch_one(&db, 1).await.unwrap();
    assert_eq!(hyg_dec.title, "write");

    let file_row = siderite::query_file!(
        db = "sqlite_test",
        // Stored query file.
        "tests/queries/todo_by_id.sql",
        1_i64
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(file_row.title, "write");

    let file_model = siderite::query_file_as!(
        TodoModel,
        db = "sqlite_test",
        "tests/queries/todo_by_id.sql",
        1_i64
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(file_model, model);

    let file_count: i64 = siderite::query_file_scalar!(
        dbs = ["sqlite_test", "sqlite_test"],
        "tests/queries/count_todos.sql"
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(file_count, 2);

    let multi = siderite::query!(
        dbs = ["sqlite_test", "sqlite_test"],
        "SELECT id, title FROM todos WHERE id = ?",
        1_i64
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(multi.title, "write");

    let unchecked_row = siderite::query_unchecked!(
        dialect = "sqlite",
        // Unchecked placeholder bind with explicit SQLite dialect.
        "SELECT id, title FROM todos WHERE id = ?",
        1_i64
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(unchecked_row.get_as::<String>("title").unwrap(), "write");

    let sqlite_slots: i64 = siderite::query_scalar_unchecked!(
        dialect = "sqlite",
        "SELECT ?5 + ?2 + ?",
        0_i64,
        10_i64,
        0_i64,
        0_i64,
        20_i64,
        12_i64,
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(sqlite_slots, 42);

    let unchecked_model = siderite::query_as_unchecked!(
        TodoModel,
        "SELECT id, title, note, done FROM todos WHERE id = ?",
        1_i64
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(unchecked_model, model);

    let unchecked_scalar: i64 = siderite::query_scalar_unchecked!(
        // Unchecked scalar count.
        "SELECT COUNT(*) FROM todos"
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(unchecked_scalar, 2);

    let file_unchecked = siderite::query_file_unchecked!(
        // Unchecked query file.
        "tests/queries/todo_by_id.sql",
        2_i64
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(file_unchecked.get_as::<String>("title").unwrap(), "ship");

    let file_model_unchecked = siderite::query_file_as_unchecked!(
        TodoModel,
        // Unchecked file query decoded into Model.
        "tests/queries/todo_by_id.sql",
        1_i64
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(file_model_unchecked, model);

    let file_scalar_unchecked: i64 =
        siderite::query_file_scalar_unchecked!("tests/queries/count_todos.sql")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(file_scalar_unchecked, 2);

    let id = 2_i64;
    let dialect = siderite::sql!(
        "SELECT id, title FROM todos \
         WHERE id = :id OR title = :title OR id = :id",
        id,
        title = "write",
    );
    assert_eq!(
        dialect.sql_for(BackendKind::Postgres),
        "SELECT id, title FROM todos WHERE id = $1 OR title = $2 OR id = $1"
    );
    assert_eq!(
        dialect.sql_for(BackendKind::Sqlite),
        "SELECT id, title FROM todos WHERE id = ? OR title = ? OR id = ?"
    );
    let dialect_rows = dialect.fetch_all(&db).await.unwrap();
    assert_eq!(dialect_rows.len(), 2);

    let updated = MarkTodosDone::execute(&db, false).await.unwrap();
    assert_eq!(updated, 1);
}

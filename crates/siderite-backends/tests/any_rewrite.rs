//! QuerySet plans and typed SQL keep their own placeholders when raw SQL
//! is rewritten.
#![cfg(feature = "sqlite-native")]
#![allow(clippy::unwrap_used)]

mod common;

use common::{Author, SCHEMA};
use siderite_backends::any::{AnyOptions, connect_with};
use siderite_orm::typed::{DialectQuery, TypedQuery};
use siderite_orm::{Cells, Model, ModelOps, OrmError, QueryError, Value};

#[tokio::test]
async fn queryset_plans_are_not_rewritten() {
    let options = AnyOptions {
        rewrite_placeholders: true,
    };
    let db = connect_with("sqlite::memory:", options).await.unwrap();
    db.execute_script(SCHEMA).await.unwrap();
    let mut author = Author::new("Ann", Some(30));
    author.save(&db).await.unwrap();
    let found = Author::objects(&db)
        .get(Author::name.eq("Ann"))
        .await
        .unwrap();
    assert_eq!(found.id, author.id);
    assert_eq!(found.name, "Ann");
}

/// SQLite accepts `?` beside `$1`; the rewriter rejects the mix, so
/// these statements only run when typed SQL bypasses it.
const MIXED_SELECT: &str = "SELECT ? AS a, $1 AS b";
const MIXED_INSERT: &str = "INSERT INTO names (id, name) VALUES (?, $1)";

async fn rewriting_db() -> siderite_orm::Db {
    let options = AnyOptions {
        rewrite_placeholders: true,
    };
    let db = connect_with("sqlite::memory:", options).await.unwrap();
    let create = "CREATE TABLE names (id INTEGER PRIMARY KEY, name TEXT)";
    db.execute_script(create).await.unwrap();
    db
}

fn ints(values: &[i64]) -> Vec<Value> {
    values.iter().copied().map(Value::Int).collect()
}

fn decode_count(cells: &mut dyn Cells) -> Result<i64, QueryError> {
    let mut out = Value::Null;
    cells.take(0, &mut out)?;
    match out {
        Value::Int(n) => Ok(n),
        _ => Ok(-1),
    }
}

#[tokio::test]
async fn raw_sql_is_still_rewritten() {
    let db = rewriting_db().await;
    let err = db.raw_sql(MIXED_SELECT, ints(&[7, 8])).await.unwrap_err();
    assert!(err.to_string().contains("mixes"), "{err}");
}

#[tokio::test]
async fn sql_macro_queries_are_not_rewritten() {
    let db = rewriting_db().await;
    let params = ints(&[7, 8]);
    let select = DialectQuery::new("", "", MIXED_SELECT, params, &[0, 1]);
    let row = select.fetch_one(&db).await.unwrap();
    assert_eq!(row.get("a"), Some(&Value::Int(7)));
    let params = vec![Value::Int(1), Value::Text("ann".into())];
    let insert = DialectQuery::new("", "", MIXED_INSERT, params, &[0, 1]);
    assert_eq!(insert.execute(&db).await.unwrap(), 1);
}

#[tokio::test]
async fn typed_queries_are_not_rewritten_in_transactions() {
    let db = rewriting_db().await;
    db.transaction(|tx| async move {
        let params = vec![Value::Int(2), Value::Text("bo".into())];
        let insert = TypedQuery::new(MIXED_INSERT, params, decode_count);
        assert_eq!(insert.execute(&tx).await?, 1);
        let count = "SELECT COUNT(*) FROM names WHERE id = ? OR id = $1";
        let query = TypedQuery::new(count, ints(&[2, 9]), decode_count);
        assert_eq!(query.fetch_one(&tx).await?, 1);
        Ok::<_, OrmError>(())
    })
    .await
    .unwrap();
}

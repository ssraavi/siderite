//! Live `describe` on the native PostgreSQL and MySQL backends: the types
//! and nullability the SQL macros build on. Ignored without the services.
#![cfg(all(feature = "postgres-native", feature = "mysql-native"))]
#![allow(clippy::unwrap_used)]

use siderite_backends::mysql::native::NativeMySqlBackend;
use siderite_backends::postgres::native::NativePgBackend;
use siderite_orm::Executor;
use siderite_orm::typed::{Describe, Introspect, Kind};

/// `(kind, nullable)` of every column.
fn shape(described: &Describe) -> Vec<(Kind, bool)> {
    described
        .columns
        .iter()
        .map(|column| (column.kind, column.nullable))
        .collect()
}

#[tokio::test]
#[ignore = "requires DATABASE_URL"]
async fn postgres_reports_types_and_not_null() {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let db = NativePgBackend::connect(&url).await.unwrap();
    let table = format!("describe_{}", uuid::Uuid::new_v4().simple());
    let before = db.schema_fingerprint().await.unwrap();
    db.execute_script(&format!(
        "CREATE TABLE {table} (id BIGSERIAL PRIMARY KEY, name TEXT NOT NULL, \
         note TEXT, price NUMERIC(8,2) NOT NULL, at TIMESTAMPTZ, \
         tags TEXT[] NOT NULL DEFAULT '{{}}')"
    ))
    .await
    .unwrap();
    let after = db.schema_fingerprint().await.unwrap();
    assert_ne!(before, after);
    let plain = db
        .describe(&format!(
            "SELECT id, name, note, price, at, tags FROM {table} WHERE id = $1"
        ))
        .await
        .unwrap();
    let joined = db
        .describe(&format!(
            "SELECT b.name, count(*) AS n FROM {table} a \
             LEFT JOIN {table} b ON b.id = a.id GROUP BY b.name"
        ))
        .await
        .unwrap();
    db.execute_script(&format!("DROP TABLE {table}"))
        .await
        .unwrap();
    assert_eq!(plain.params, [Kind::Int]);
    assert_eq!(
        shape(&plain),
        [
            (Kind::Int, false),
            (Kind::Text, false),
            (Kind::Text, true),
            (Kind::Decimal, false),
            (Kind::Timestamp, true),
            (Kind::Json, false),
        ]
    );
    assert_eq!(shape(&joined), [(Kind::Text, true), (Kind::Int, true)]);
    assert!(db.describe("SELECT nope FROM nowhere").await.is_err());
}

#[tokio::test]
#[ignore = "requires MYSQL_URL"]
async fn mysql_reports_types_and_not_null() {
    let url = std::env::var("MYSQL_URL").expect("MYSQL_URL");
    let db = NativeMySqlBackend::connect(&url).await.unwrap();
    let table = format!("describe_{}", uuid::Uuid::new_v4().simple());
    let before = db.schema_fingerprint().await.unwrap();
    db.execute_script(&format!(
        "CREATE TABLE {table} (id BIGINT AUTO_INCREMENT PRIMARY KEY, \
         name VARCHAR(50) NOT NULL, note TEXT, ok BOOLEAN NOT NULL, \
         at DATETIME(6))"
    ))
    .await
    .unwrap();
    let after = db.schema_fingerprint().await.unwrap();
    assert_ne!(before, after);
    let plain = db
        .describe(&format!(
            "SELECT id, name, note, ok, at, COUNT(*) AS n FROM {table} \
             WHERE id = ? GROUP BY id"
        ))
        .await
        .unwrap();
    let joined = db
        .describe(&format!(
            "SELECT b.name FROM {table} a LEFT JOIN {table} b ON b.id = a.id"
        ))
        .await
        .unwrap();
    db.execute_script(&format!("DROP TABLE {table}"))
        .await
        .unwrap();
    db.close().await.unwrap();
    assert_eq!(plain.params, [Kind::Unknown]);
    assert_eq!(
        shape(&plain),
        [
            (Kind::Int, false),
            (Kind::Text, false),
            (Kind::Text, true),
            (Kind::Bool, false),
            (Kind::Timestamp, true),
            (Kind::Int, false),
        ]
    );
    assert_eq!(shape(&joined), [(Kind::Text, true)]);
}

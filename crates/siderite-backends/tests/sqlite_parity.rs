//! Parity of the native SQLite backend with the SQLx backend: the same SQL
//! binds, decodes, counts, fails and checks foreign keys the same way.
#![cfg(all(feature = "sqlite", feature = "sqlite-native"))]

use chrono::{NaiveDate, TimeZone, Utc};
use rust_decimal::Decimal;
use siderite_backends::sqlite::SqliteBackend;
use siderite_backends::sqlite::native::NativeSqliteBackend;
use siderite_orm::{Backend, BackendError, Executor, InsertPlan, OrmError};
use siderite_orm::{QueryResult, Value, WritePlan};

type Out<T> = Result<T, OrmError>;
type Check = Out<()>;

/// `COUNT(*)` of `table`.
async fn count(db: &(impl Executor + ?Sized), table: &str) -> Out<Value> {
    let sql = format!("SELECT COUNT(*) AS n FROM {table}");
    let rows = db.fetch_raw(&sql, Vec::new()).await?.rows;
    Ok(rows[0].get("n").cloned().unwrap_or(Value::Null))
}

/// Both backends on fresh in-memory databases holding `schema`.
async fn both(schema: &str) -> Out<(SqliteBackend, NativeSqliteBackend)> {
    let sqlx = SqliteBackend::connect("sqlite::memory:").await?;
    let native = NativeSqliteBackend::connect("sqlite::memory:").await?;
    sqlx.execute_script(schema).await?;
    native.execute_script(schema).await?;
    Ok((sqlx, native))
}

const TYPES: &str = "CREATE TABLE cells (
    id INTEGER PRIMARY KEY, i INTEGER, r REAL, t TEXT, b BLOB, n NUMERIC,
    flag BOOLEAN)";

/// Every storage class, and every value kind as bound, reads back the same.
#[tokio::test]
async fn values_bind_and_decode_like_sqlx() -> Check {
    let (sqlx, native) = both(TYPES).await?;
    let stamp = Utc.with_ymd_and_hms(2026, 1, 2, 3, 4, 5).unwrap();
    let rows: Vec<Vec<Value>> = vec![
        vec![
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
        ],
        vec![
            Value::Int(i64::MIN),
            Value::Float(-0.5),
            Value::Text("héllo".into()),
            Value::Bytes(vec![0, 159, 255]),
            Value::Decimal(Decimal::new(1250, 2)),
            Value::Bool(true),
        ],
        vec![
            Value::Int(i64::MAX),
            Value::Float(1e300),
            Value::Uuid(uuid::Uuid::from_u128(7)),
            Value::Bytes(Vec::new()),
            Value::Date(NaiveDate::from_ymd_opt(2026, 11, 13).unwrap()),
            Value::Bool(false),
        ],
        vec![
            Value::Text("12".into()),
            Value::Int(3),
            Value::Timestamp(stamp),
            Value::Text("text in a blob column".into()),
            Value::Json(serde_json::json!({"a": [1, 2]})),
            Value::Float(2.5),
        ],
    ];
    let sql = "INSERT INTO cells (i, r, t, b, n, flag) \
               VALUES (?, ?, ?, ?, ?, ?)";
    for row in rows {
        assert_eq!(
            sqlx.execute_raw(sql, row.clone()).await?,
            native.execute_raw(sql, row).await?
        );
    }
    let select = "SELECT *, i + r AS mixed, typeof(n) AS kind, \
                  length(b) AS size FROM cells";
    let expected = sqlx.fetch_raw(select, Vec::new()).await?;
    assert_eq!(native.fetch_raw(select, Vec::new()).await?, expected);
    assert_eq!(expected.rows.len(), 4);
    // An empty result is empty on both.
    let none = "SELECT * FROM cells WHERE id < 0";
    assert_eq!(
        native.fetch_raw(none, Vec::new()).await?,
        QueryResult::default()
    );
    Ok(())
}

/// The same SQL answers the same on both backends: several statements,
/// numbered and named placeholders, missing and surplus parameters,
/// `RETURNING`, and change counts after a read.
#[tokio::test]
async fn statement_semantics_match_sqlx() -> Check {
    let schema = "CREATE TABLE t (id INTEGER PRIMARY KEY, v INTEGER)";
    let (sqlx, native) = both(schema).await?;
    let writes: [(&str, Vec<Value>); 4] = [
        (
            "INSERT INTO t (v) VALUES (?); INSERT INTO t (v) VALUES (?), (?1)",
            vec![Value::Int(1), Value::Int(2)],
        ),
        (
            "UPDATE t SET v = $1 WHERE id > ?2",
            vec![Value::Int(9), Value::Int(1)],
        ),
        ("SELECT * FROM t", Vec::new()),
        ("INSERT INTO t (v) VALUES (?)", Vec::new()),
    ];
    for (sql, params) in writes {
        let expected = sqlx.execute_raw(sql, params.clone()).await;
        let got = native.execute_raw(sql, params).await;
        assert_eq!(
            got.map_err(|e| e.to_string()),
            expected.map_err(|e| e.to_string()),
            "{sql}"
        );
    }
    let reads: [(&str, Vec<Value>); 4] = [
        (
            "SELECT v FROM t ORDER BY id; SELECT ? AS v",
            vec![Value::Int(5)],
        ),
        ("SELECT ? AS a, ? AS b", vec![Value::Int(1)]),
        (
            "SELECT ?2 AS a",
            vec![Value::Int(1), Value::Int(2), Value::Int(3)],
        ),
        (
            "UPDATE t SET v = v + 1 WHERE id = 1 RETURNING id, v",
            Vec::new(),
        ),
    ];
    for (sql, params) in reads {
        let expected = sqlx.fetch_raw(sql, params.clone()).await?;
        assert_eq!(native.fetch_raw(sql, params).await?, expected, "{sql}");
    }
    let plan = WritePlan::Insert(InsertPlan {
        table: "t".into(),
        columns: vec!["v".into()],
        rows: vec![vec![Value::Int(7)], vec![Value::Int(8)]],
        returning: vec!["id".into(), "v".into()],
    });
    assert_eq!(native.execute(&plan).await?, sqlx.execute(&plan).await?);
    Ok(())
}

/// Failures classify into the same [`BackendError`] variant with the same
/// message.
#[tokio::test]
async fn errors_classify_like_sqlx() -> Check {
    let schema = "CREATE TABLE p (id INTEGER PRIMARY KEY);
        CREATE TABLE c (id INTEGER PRIMARY KEY, p INTEGER REFERENCES p(id),
            u TEXT UNIQUE, n INTEGER NOT NULL DEFAULT 0,
            k INTEGER CHECK (k > 0));
        INSERT INTO p VALUES (1);
        INSERT INTO c (id, p, u, k) VALUES (1, 1, 'x', 1);";
    let (sqlx, native) = both(schema).await?;
    let failing = [
        "INSERT INTO c (id) VALUES (1)",
        "INSERT INTO c (u) VALUES ('x')",
        "INSERT INTO c (p) VALUES (2)",
        "INSERT INTO c (k) VALUES (0)",
        "INSERT INTO c (n) VALUES (NULL)",
        "DELETE FROM p",
        "SELEC 1",
        "SELECT * FROM missing",
        "SELECT :named",
        "INSERT INTO c (id) VALUES (1) ON CONFLICT DO NOTHING; \
         SELECT * FROM missing",
    ];
    for sql in failing {
        let expected = sqlx.execute_raw(sql, Vec::new()).await.unwrap_err();
        let got = native.execute_raw(sql, Vec::new()).await.unwrap_err();
        // SQLx tags its own protocol errors with a source location.
        let message = expected.to_string();
        let message = match message.split_once(" (sqlx_sqlite::") {
            Some((message, _)) => message.to_owned(),
            None => message,
        };
        assert_eq!(got.to_string(), message, "{sql}");
        let variant = |e: &OrmError| match e {
            OrmError::Backend(BackendError::Constraint(_)) => "constraint",
            OrmError::Backend(BackendError::Database(_)) => "database",
            _ => "other",
        };
        assert_eq!(variant(&got), variant(&expected), "{sql}");
    }
    Ok(())
}

/// A schema change that adds a foreign-key violation fails on both with the
/// same message, ignores violations that were already there, and leaves
/// enforcement on afterwards.
#[tokio::test]
async fn schema_transactions_check_new_violations_like_sqlx() -> Check {
    let schema = "CREATE TABLE p (id INTEGER PRIMARY KEY);
        CREATE TABLE c (id INTEGER PRIMARY KEY, p INTEGER REFERENCES p(id));
        PRAGMA foreign_keys = OFF;
        INSERT INTO c VALUES (1, 404);
        PRAGMA foreign_keys = ON;";
    let (sqlx, native) = both(schema).await?;
    let backends: [&dyn Backend; 2] = [&sqlx, &native];
    let mut messages = Vec::new();
    for db in backends {
        let tx = db.begin_schema(true).await?;
        tx.execute_script("INSERT INTO c VALUES (2, 405)").await?;
        messages.push(tx.commit().await.unwrap_err().to_string());
        assert_eq!(count(db, "c").await?, Value::Int(1));
        // The pre-existing violation alone does not block a migration.
        let tx = db.begin_schema(true).await?;
        tx.execute_script("CREATE TABLE extra (id INTEGER)").await?;
        tx.commit().await?;
        let fk = db.fetch_raw("PRAGMA foreign_keys", Vec::new()).await?;
        assert_eq!(
            fk.rows[0].column_at(0).map(|(_, v)| v),
            Some(&Value::Int(1))
        );
    }
    assert!(
        messages[0].contains("c row 2 (missing parent p)"),
        "{}",
        messages[0]
    );
    assert_eq!(messages[0], messages[1]);
    Ok(())
}

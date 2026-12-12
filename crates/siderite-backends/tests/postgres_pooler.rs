//! PostgreSQL behind a transaction-mode pooler (PgBouncer with
//! `pool_mode = transaction` and `max_prepared_statements = 0`, the way
//! Supabase's port 6543 behaves).
//!
//! Needs `POOLER_URL` (the pooler, with fewer server connections than
//! the tests open) and `DATABASE_URL` (the same database, directly):
//!
//! ```text
//! POOLER_URL=postgres://siderite:siderite@127.0.0.1:56432/siderite \
//! DATABASE_URL=postgres://siderite:siderite@127.0.0.1:55432/siderite \
//! cargo test -p siderite-backends --features postgres-native \
//!   --test postgres_pooler -- --ignored --test-threads=1
//! ```
#![cfg(feature = "postgres-native")]
#![allow(clippy::unwrap_used)]

use serde_json::json;
use siderite_backends::postgres::native::PoolerMode;
use siderite_backends::postgres::native::{NativePgBackend, NativePgOptions};
use siderite_backends::postgres::scope::{Scope, scoped};
use siderite_orm::typed::Introspect as _;
use siderite_orm::{Backend as _, Db, Executor as _, OrmError, Value};
use std::sync::Arc;

const IGNORED: &str = "needs POOLER_URL and DATABASE_URL";

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

/// `POOLER_URL` with `pooler=transaction` and `extra` keys.
fn pooler_url(extra: &str) -> String {
    let url = env("POOLER_URL");
    let glue = if url.contains('?') { '&' } else { '?' };
    format!("{url}{glue}pooler=transaction{extra}")
}

async fn direct() -> NativePgBackend {
    NativePgBackend::connect(&env("DATABASE_URL"))
        .await
        .unwrap()
}

async fn pooled(extra: &str) -> NativePgBackend {
    let options = NativePgOptions {
        max_connections: 8,
        ..NativePgOptions::default()
    };
    let url = pooler_url(extra);
    NativePgBackend::connect_with(&url, options).await.unwrap()
}

/// A private schema created directly, dropped by [`Fixture::drop`].
struct Fixture {
    admin: NativePgBackend,
    name: String,
}

impl Fixture {
    async fn new(ddl: &str) -> Self {
        let admin = direct().await;
        let name = format!("pooler_{}", uuid::Uuid::new_v4().simple());
        let head = format!("CREATE SCHEMA {name}; SET search_path TO {name}");
        let script = format!("{head}; {ddl}");
        admin.execute_script(&script).await.unwrap();
        Self { admin, name }
    }

    fn scope(&self) -> Scope {
        Scope::new().setting("search_path", &self.name)
    }

    async fn drop(self) {
        let sql = format!("DROP SCHEMA {} CASCADE", self.name);
        self.admin.execute_script(&sql).await.unwrap();
    }
}

fn text(result: &siderite_orm::QueryResult, column: &str) -> String {
    match result.rows[0].get(column) {
        Some(Value::Text(value)) => value.clone(),
        other => panic!("{column}: {other:?}"),
    }
}

#[tokio::test]
#[ignore = "needs POOLER_URL and DATABASE_URL"]
async fn concurrent_work_shares_few_server_sessions() {
    let ddl = "CREATE TABLE items (id BIGSERIAL PRIMARY KEY, n BIGINT)";
    let fx = Fixture::new(ddl).await;
    let backend = pooled("").await;
    assert!(backend.transaction_mode(), "{IGNORED}");
    let db = scoped(&Db::new(backend), fx.scope()).unwrap();
    let mut tasks = Vec::new();
    for task in 0..24_i64 {
        let db = db.clone();
        tasks.push(tokio::spawn(async move {
            for step in 0..10_i64 {
                let n = Value::Int(task * 100 + step);
                let insert = "INSERT INTO items (n) VALUES ($1)";
                db.raw_execute(insert, vec![n.clone()]).await.unwrap();
                let one = "SELECT count(*) AS c FROM items WHERE n = $1";
                let found = db.raw_sql(one, vec![n]).await.unwrap();
                assert_eq!(found.rows[0].get("c"), Some(&Value::Int(1)));
                db.transaction(|tx| async move {
                    let sql = "UPDATE items SET n = n + 1000000 WHERE n = $1";
                    let changed = tx
                        .raw_execute(sql, vec![Value::Int(task * 100 + step)])
                        .await?;
                    assert_eq!(changed, 1);
                    Ok::<_, OrmError>(())
                })
                .await
                .unwrap();
            }
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }
    let moved = "SELECT count(*) AS c FROM items WHERE n >= 1000000";
    let total = db.raw_sql(moved, vec![]);
    assert_eq!(
        total.await.unwrap().rows[0].get("c"),
        Some(&Value::Int(240))
    );
    fx.drop().await;
}

#[tokio::test]
#[ignore = "needs POOLER_URL and DATABASE_URL"]
async fn no_named_statement_is_left_on_the_server() {
    let backend = Arc::new(pooled("").await);
    for round in 0..20_i64 {
        let sql = "SELECT $1::bigint + 1 AS n";
        backend
            .fetch_raw(sql, vec![Value::Int(round)])
            .await
            .unwrap();
    }
    for _ in 0..6 {
        let sql = "SELECT count(*) AS c FROM pg_prepared_statements \
                   WHERE statement LIKE '%::bigint + 1 AS n%'";
        let left = backend.fetch_raw(sql, vec![]).await.unwrap();
        assert_eq!(left.rows[0].get("c"), Some(&Value::Int(0)));
    }
}

#[tokio::test]
#[ignore = "needs POOLER_URL and DATABASE_URL"]
async fn transactions_run_in_utc_without_a_session_set() {
    let backend = pooled("").await;
    let tx = backend.begin(None).await.unwrap();
    let zone = tx.fetch_raw("SELECT current_setting('TimeZone') AS z", vec![]);
    assert_eq!(text(&zone.await.unwrap(), "z"), "UTC");
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "needs POOLER_URL and DATABASE_URL"]
async fn autocommit_reads_and_transactions_use_the_same_utc_date_parts() {
    let admin = direct().await;
    let database = format!("pooler_{}", uuid::Uuid::new_v4().simple());
    admin
        .execute_script(&format!("CREATE DATABASE {database}"))
        .await
        .unwrap();
    admin
        .execute_script(&format!(
            "ALTER DATABASE {database} SET timezone TO 'America/Los_Angeles'"
        ))
        .await
        .unwrap();

    let url = pooler_url("");
    let (base, query) = url.split_once('?').unwrap();
    let (server, _) = base.rsplit_once('/').unwrap();
    let url = format!("{server}/{database}?{query}");
    let backend = NativePgBackend::connect(&url).await.unwrap();
    // Utility commands still run outside an implicit transaction.
    backend.execute_raw("VACUUM", vec![]).await.unwrap();
    let sql = "SELECT EXTRACT(DAY FROM
                   TIMESTAMPTZ '2026-01-01 01:00:00+00')::bigint AS day";
    let autocommit = backend.fetch_raw(sql, vec![]).await;
    let tx = backend.begin(None).await.unwrap();
    let in_tx = tx.fetch_raw(sql, vec![]).await;
    tx.rollback().await.unwrap();
    drop(backend);
    admin
        .execute_script(&format!("DROP DATABASE {database} WITH (FORCE)"))
        .await
        .unwrap();

    assert_eq!(autocommit.unwrap().rows[0].get("day"), Some(&Value::Int(1)));
    assert_eq!(in_tx.unwrap().rows[0].get("day"), Some(&Value::Int(1)));
}

#[tokio::test]
#[ignore = "needs POOLER_URL and DATABASE_URL"]
async fn type_preload_skips_schemas_the_connecting_role_cannot_use() {
    let fx = Fixture::new("CREATE TYPE mood AS ENUM ('ok')").await;
    let role = format!("{}_user", fx.name);
    fx.admin
        .execute_script(&format!(
            "CREATE ROLE {role} NOLOGIN; GRANT {role} TO CURRENT_USER"
        ))
        .await
        .unwrap();

    // Exercise the transaction-mode startup code as the restricted role
    // without adding a per-test login to PgBouncer's auth file.
    let url = env("DATABASE_URL");
    let glue = if url.contains('?') { '&' } else { '?' };
    let options = format!("options=-c%20role%3D{role}");
    let url = format!("{url}{glue}pooler=transaction&{options}");
    let result = match NativePgBackend::connect(&url).await {
        Ok(backend) => {
            backend
                .fetch_raw("SELECT current_user::text AS role", vec![])
                .await
        }
        Err(error) => Err(error.into()),
    };
    fx.admin
        .execute_script(&format!("DROP ROLE {role}"))
        .await
        .unwrap();
    fx.drop().await;

    assert_eq!(text(&result.unwrap(), "role"), role);
}

#[tokio::test]
#[ignore = "needs POOLER_URL and DATABASE_URL"]
async fn session_setup_is_refused() {
    let options = NativePgOptions {
        session_setup: vec!["SET search_path TO x".into()],
        ..NativePgOptions::default()
    };
    let url = pooler_url("");
    let refused = NativePgBackend::connect_with(&url, options).await;
    let text = refused.unwrap_err().to_string();
    assert!(text.contains("session_setup"), "{text}");
    let options = NativePgOptions {
        pooler: PoolerMode::Transaction,
        ..NativePgOptions::default()
    };
    let url = env("POOLER_URL");
    let backend = NativePgBackend::connect_with(&url, options).await;
    assert!(backend.unwrap().transaction_mode());
}

#[tokio::test]
#[ignore = "needs POOLER_URL and DATABASE_URL"]
async fn user_types_decode_through_the_pooler() {
    let fx = Fixture::new(
        "CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy');
         CREATE DOMAIN short_text AS TEXT CHECK (length(VALUE) < 10);
         CREATE TABLE feelings (id BIGSERIAL PRIMARY KEY, m mood NOT NULL,
             note short_text);
         INSERT INTO feelings (m, note) VALUES ('happy', 'yay');",
    )
    .await;
    // Orphans another client left on server sessions, named like the
    // driver's own statements.
    let junk = pooled("").await;
    for n in 0..40 {
        let sql = format!("PREPARE s{n} AS SELECT 1");
        drop(junk.execute_script(&sql).await);
    }
    let db = scoped(&Db::new(pooled("").await), fx.scope()).unwrap();
    let mut tasks = Vec::new();
    for _ in 0..16 {
        let db = db.clone();
        tasks.push(tokio::spawn(async move {
            for _ in 0..5 {
                let sql = "SELECT m, note FROM feelings";
                let rows = db.raw_sql(sql, vec![]).await.unwrap();
                assert_eq!(text(&rows, "m"), "happy");
                assert_eq!(text(&rows, "note"), "yay");
                let sql = "INSERT INTO feelings (m) VALUES ($1::mood) \
                           RETURNING m";
                let made = db.raw_sql(sql, vec![Value::Text("ok".into())]);
                assert_eq!(text(&made.await.unwrap(), "m"), "ok");
            }
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }
    fx.drop().await;
}

#[tokio::test]
#[ignore = "needs POOLER_URL and DATABASE_URL"]
async fn an_unseen_type_fails_with_a_hint() {
    let backend = pooled("").await;
    let fx = Fixture::new("CREATE TYPE later AS ENUM ('a')").await;
    let db = scoped(&Db::new(backend), fx.scope()).unwrap();
    // The lookup runs outside the scoped transaction's statement, so the
    // first try may still succeed on the same server session; the type
    // is then known. Any failure must carry the hint.
    for _ in 0..4 {
        match db.raw_sql("SELECT 'a'::later AS v", vec![]).await {
            Ok(rows) => assert_eq!(text(&rows, "v"), "a"),
            Err(error) => {
                let text = error.to_string();
                assert!(text.contains("::text"), "{text}");
            }
        }
    }
    let cast = db.raw_sql("SELECT 'a'::later::text AS v", vec![]).await;
    assert_eq!(text(&cast.unwrap(), "v"), "a");
    // A new connection learns every enum, used by a column or not.
    let fresh = scoped(&Db::new(pooled("").await), fx.scope()).unwrap();
    for _ in 0..4 {
        let rows = fresh.raw_sql("SELECT 'a'::later AS v", vec![]).await;
        assert_eq!(text(&rows.unwrap(), "v"), "a");
    }
    fx.drop().await;
}

#[tokio::test]
#[ignore = "needs POOLER_URL and DATABASE_URL"]
async fn row_level_security_follows_the_claims() {
    let fx = Fixture::new(
        "CREATE TABLE todos (id BIGSERIAL PRIMARY KEY, owner TEXT NOT NULL,
             title TEXT NOT NULL);
         ALTER TABLE todos ENABLE ROW LEVEL SECURITY;
         CREATE POLICY own ON todos USING (owner =
             current_setting('request.jwt.claims', true)::jsonb ->> 'sub')
             WITH CHECK (owner =
             current_setting('request.jwt.claims', true)::jsonb ->> 'sub');
         INSERT INTO todos (owner, title) VALUES
             ('alice', 'a1'), ('alice', 'a2'), ('bob', 'b1');",
    )
    .await;
    let role = format!("{}_user", fx.name);
    let grants = format!(
        "CREATE ROLE {role} NOLOGIN; GRANT {role} TO CURRENT_USER;
         GRANT USAGE ON SCHEMA {s} TO {role};
         GRANT SELECT, INSERT ON {s}.todos TO {role};
         GRANT USAGE ON ALL SEQUENCES IN SCHEMA {s} TO {role};",
        s = fx.name
    );
    fx.admin.execute_script(&grants).await.unwrap();
    let pool = Db::new(pooled("").await);
    let claims = json!({"sub": "alice", "role": role});
    let alice = scoped(
        &pool,
        Scope::supabase(&claims).setting("search_path", &fx.name),
    )
    .unwrap();
    let count = "SELECT count(*) AS c FROM todos";
    let seen = alice.raw_sql(count, vec![]).await.unwrap();
    assert_eq!(seen.rows[0].get("c"), Some(&Value::Int(2)));
    let sql = "INSERT INTO todos (owner, title) VALUES ($1, 'x')";
    let forged = alice
        .raw_execute(sql, vec![Value::Text("bob".into())])
        .await;
    assert!(
        forged
            .unwrap_err()
            .to_string()
            .contains("row-level security")
    );
    // A transaction opened on the scoped handle is scoped too.
    let in_tx = alice
        .transaction(|tx| async move {
            tx.raw_execute(sql, vec![Value::Text("alice".into())])
                .await?;
            tx.raw_sql(count, vec![]).await
        })
        .await
        .unwrap();
    assert_eq!(in_tx.rows[0].get("c"), Some(&Value::Int(3)));
    // The pool itself stays unscoped: the owner sees every row.
    let qualified = format!("SELECT count(*) AS c FROM {}.todos", fx.name);
    let all = pool.raw_sql(&qualified, vec![]).await.unwrap();
    assert_eq!(all.rows[0].get("c"), Some(&Value::Int(4)));
    // Scope::apply scopes a transaction held on the plain pool.
    let bob = Scope::new().role(&role).jwt_claims(&json!({"sub": "bob"}));
    let bobs = pool
        .transaction(|tx| async move {
            bob.apply(&tx).await?;
            tx.raw_sql(&qualified, vec![]).await
        })
        .await
        .unwrap();
    assert_eq!(bobs.rows[0].get("c"), Some(&Value::Int(1)));
    fx.admin
        .execute_script(&format!(
            "DROP SCHEMA {} CASCADE; DROP ROLE {role}",
            fx.name
        ))
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "needs POOLER_URL and DATABASE_URL"]
async fn migration_lock_needs_a_session_port() {
    let refused = pooled("").await.begin_schema(false).await;
    let text = refused.err().unwrap().to_string();
    assert!(text.contains("session_port"), "{text}");
    let direct_port = env("DATABASE_URL")
        .rsplit_once(':')
        .and_then(|(_, rest)| rest.split('/').next().map(str::to_owned))
        .unwrap();
    let backend = pooled(&format!("&session_port={direct_port}")).await;
    let held = backend.begin_schema(false).await.unwrap();
    let lock = "SELECT pg_try_advisory_lock(424242) AS l";
    let got = held.fetch_raw(lock, vec![]).await.unwrap();
    assert_eq!(got.rows[0].get("l"), Some(&Value::Bool(true)));
    // Two later statements reach the same session, which holds the lock.
    for _ in 0..2 {
        let sql = "SELECT count(*) AS c FROM pg_locks \
                   WHERE locktype = 'advisory' AND objid = 424242 \
                   AND pid = pg_backend_pid()";
        let mine = held.fetch_raw(sql, vec![]).await.unwrap();
        assert_eq!(mine.rows[0].get("c"), Some(&Value::Int(1)));
    }
    let unlock = "SELECT pg_advisory_unlock(424242) AS u";
    let freed = held.fetch_raw(unlock, vec![]).await.unwrap();
    assert_eq!(freed.rows[0].get("u"), Some(&Value::Bool(true)));
    held.commit().await.unwrap();
}

#[tokio::test]
#[ignore = "needs POOLER_URL and DATABASE_URL"]
async fn describe_works_through_the_pooler() {
    let backend = pooled("").await;
    for _ in 0..4 {
        let described = backend.describe("SELECT $1::bigint AS n").await;
        let described = described.unwrap();
        assert_eq!(described.columns.len(), 1);
    }
    let digest = backend.schema_fingerprint().await.unwrap();
    assert!(digest.starts_with("sha256:"), "{digest}");
    let left = "SELECT count(*) AS c FROM pg_prepared_statements \
                WHERE statement LIKE '%$1::bigint AS n%'";
    let left = backend.fetch_raw(left, vec![]).await.unwrap();
    assert_eq!(left.rows[0].get("c"), Some(&Value::Int(0)));
}

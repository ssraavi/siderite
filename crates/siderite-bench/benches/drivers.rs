//! Driver comparison: the same ORM workloads on every SQL backend the
//! environment reaches.
//!
//! Each workload is one Criterion group whose functions are the backends,
//! so one report compares them on identical data in the same process:
//!
//! - `get_by_pk`: `QuerySet::get` by primary key;
//! - `fetch_100`: the first 100 rows by primary key;
//! - `insert_one`: `create` of one row (autocommit);
//! - `bulk_insert_100`: `bulk_create` of 100 rows;
//! - `transaction`: a transaction holding one `create`.
//!
//! SQLite always runs (a temporary WAL file database). MySQL runs when
//! `MYSQL_URL` is set, PostgreSQL when `DATABASE_URL` is set and MongoDB
//! (the dropped `siderite_bench_drivers` database) when `MONGODB_URL` is
//! set, as for the live test suites (see `docker-compose.yml`).
#![allow(clippy::unwrap_used, missing_docs)]

use criterion::{Criterion, criterion_group, criterion_main};
use siderite::orm::Db;
use siderite::prelude::*;
use siderite_backends::mongodb::MongoBackend;
use siderite_backends::mysql::native::NativeMySqlBackend;
use siderite_backends::postgres::native::NativePgBackend;
use siderite_backends::sqlite::native::NativeSqliteBackend;
use std::hint::black_box;
use std::path::PathBuf;
use tokio::runtime::Runtime;

/// Row type for every workload.
#[derive(Debug, Clone, PartialEq, Model)]
#[model(table = "bench_widgets", ordering = ["id"])]
struct Widget {
    #[field(primary_key, auto)]
    id: i64,
    name: String,
    price: i64,
    active: bool,
}

/// Rows seeded before the workloads run.
const SEED_ROWS: i64 = 1_000;
/// The primary key every lookup fetches.
const LOOKUP_ID: i64 = 500;
/// Rows per bulk insert and per fetch.
const BATCH: i64 = 100;

const DROP: &str = "DROP TABLE IF EXISTS bench_widgets";

const SQLITE_SCHEMA: &str = "CREATE TABLE bench_widgets (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    price INTEGER NOT NULL,
    active INTEGER NOT NULL
)";

const MYSQL_SCHEMA: &str = "CREATE TABLE bench_widgets (
    id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY,
    name VARCHAR(191) NOT NULL,
    price BIGINT NOT NULL,
    active BOOLEAN NOT NULL
)";

const POSTGRES_SCHEMA: &str = "CREATE TABLE bench_widgets (
    id BIGSERIAL PRIMARY KEY,
    name TEXT NOT NULL,
    price BIGINT NOT NULL,
    active BOOLEAN NOT NULL
)";

/// One backend under test.
struct Target {
    /// Function name inside each workload group, e.g. `sqlite/native`.
    name: &'static str,
    db: Db,
}

/// A widget numbered `i`.
fn widget(i: i64) -> Widget {
    Widget {
        id: 0,
        name: format!("widget-{i}"),
        price: i,
        active: true,
    }
}

/// Recreate the table on `db` and seed [`SEED_ROWS`] rows.
///
/// Args:
///     db: Database to prepare.
///     schema: `CREATE TABLE` statement in the backend's dialect.
async fn prepare(db: &Db, schema: &str) {
    db.execute_script(DROP).await.unwrap();
    db.execute_script(schema).await.unwrap();
    let rows = (1..=SEED_ROWS).map(widget).collect();
    Widget::objects(db).bulk_create(rows).await.unwrap();
}

/// A fresh temporary SQLite file in WAL mode.
///
/// Returns:
///     The file path and its `rwc` URL.
fn sqlite_file(tag: &str) -> (PathBuf, String) {
    let name = format!("siderite-drivers-{tag}-{}.db", std::process::id());
    let path = std::env::temp_dir().join(name);
    for suffix in ["", "-wal", "-shm"] {
        let mut file = path.clone().into_os_string();
        file.push(suffix);
        drop(std::fs::remove_file(file));
    }
    let url = format!("sqlite://{}?mode=rwc", path.display());
    (path, url)
}

/// SQLite on a WAL file database.
async fn sqlite_targets() -> Vec<Target> {
    let (_, url) = sqlite_file("native");
    let db = Db::new(NativeSqliteBackend::connect(&url).await.unwrap());
    db.execute_script("PRAGMA journal_mode = WAL")
        .await
        .unwrap();
    prepare(&db, SQLITE_SCHEMA).await;
    vec![Target {
        name: "sqlite/native",
        db,
    }]
}

/// MySQL when `MYSQL_URL` is set.
async fn mysql_targets() -> Vec<Target> {
    let Ok(url) = std::env::var("MYSQL_URL") else {
        return Vec::new();
    };
    let db = Db::new(NativeMySqlBackend::connect(&url).await.unwrap());
    prepare(&db, MYSQL_SCHEMA).await;
    vec![Target {
        name: "mysql/native",
        db,
    }]
}

/// PostgreSQL when `DATABASE_URL` is set.
async fn postgres_targets() -> Vec<Target> {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        return Vec::new();
    };
    let db = Db::new(NativePgBackend::connect(&url).await.unwrap());
    prepare(&db, POSTGRES_SCHEMA).await;
    vec![Target {
        name: "postgres/native",
        db,
    }]
}

/// MongoDB database the Mongo target works in.
const MONGO_DB: &str = "siderite_bench_drivers";

/// MongoDB when `MONGODB_URL` is set, seeded through the ORM.
async fn mongo_targets() -> Vec<Target> {
    let Ok(url) = std::env::var("MONGODB_URL") else {
        return Vec::new();
    };
    let client = mongodb::Client::with_uri_str(&url).await.unwrap();
    client.database(MONGO_DB).drop().await.unwrap();
    let db = Db::new(MongoBackend::connect(&url, MONGO_DB).await.unwrap());
    let rows = (1..=SEED_ROWS).map(widget).collect();
    Widget::objects(&db).bulk_create(rows).await.unwrap();
    vec![Target {
        name: "mongodb/driver",
        db,
    }]
}

/// Every reachable backend, checked to answer the lookup identically.
fn targets(runtime: &Runtime) -> Vec<Target> {
    let targets = runtime.block_on(async {
        let mut all = sqlite_targets().await;
        all.extend(mysql_targets().await);
        all.extend(postgres_targets().await);
        all.extend(mongo_targets().await);
        all
    });
    for target in &targets {
        let lookup = Widget::objects(&target.db).get(Widget::id.eq(LOOKUP_ID));
        let got = runtime.block_on(lookup).unwrap();
        assert_eq!(got.name, format!("widget-{LOOKUP_ID}"), "{}", target.name);
    }
    targets
}

/// Register `workload` once per target in the group `group`.
fn paired<F, Fut, T>(
    c: &mut Criterion,
    runtime: &Runtime,
    targets: &[Target],
    group: &str,
    workload: F,
) where
    F: Fn(Db) -> Fut,
    Fut: Future<Output = T>,
{
    let mut group = c.benchmark_group(format!("drivers/{group}"));
    for target in targets {
        group.bench_function(target.name, |b| {
            b.to_async(runtime).iter(|| workload(target.db.clone()));
        });
    }
    group.finish();
}

fn bench_drivers(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let targets = targets(&runtime);

    paired(c, &runtime, &targets, "get_by_pk", |db| async move {
        Widget::objects(&db)
            .get(Widget::id.eq(black_box(LOOKUP_ID)))
            .await
            .unwrap()
    });
    paired(c, &runtime, &targets, "fetch_100", |db| async move {
        Widget::objects(&db)
            .limit(BATCH.unsigned_abs())
            .all()
            .await
            .unwrap()
    });
    paired(c, &runtime, &targets, "insert_one", |db| async move {
        Widget::objects(&db).create(widget(0)).await.unwrap()
    });
    paired(c, &runtime, &targets, "bulk_insert_100", |db| async move {
        let rows = (0..BATCH).map(widget).collect();
        Widget::objects(&db).bulk_create(rows).await.unwrap()
    });
    paired(c, &runtime, &targets, "transaction", |db| async move {
        let create = |tx: Db| async move {
            // One insert per transaction.
            Widget::objects(&tx).create(widget(0)).await
        };
        db.transaction(create).await.unwrap()
    });
}

criterion_group!(benches, bench_drivers);
criterion_main!(benches);

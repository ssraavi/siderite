//! ORM: plan construction, SQL compilation, a 100-row SQLite fetch and a
//! primary-key lookup on the native SQLite backend, with the lookup through
//! synchronous rusqlite as the floor.
#![allow(clippy::unwrap_used, missing_docs)]

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use siderite::orm::{Cells, ColumnPlan, Db, Row};
use siderite::prelude::*;
use siderite_backends::sql::{Postgres, Sqlite, compile};
use siderite_backends::sqlite::native::NativeSqliteBackend;
use std::hint::black_box;

/// Row type for every ORM benchmark.
#[derive(Debug, Clone, PartialEq, Model)]
#[model(table = "widgets", ordering = ["id"])]
struct Widget {
    #[field(primary_key, auto)]
    id: i64,
    name: String,
    price: i64,
    active: bool,
}

const SCHEMA: &str = "CREATE TABLE widgets (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    price INTEGER NOT NULL,
    active INTEGER NOT NULL
);";

/// [`Widget`] as rusqlite decodes it, by column position.
#[derive(Debug)]
struct RawWidget {
    id: i64,
    name: String,
    price: i64,
    active: bool,
}

const INSERT: &str = "INSERT INTO widgets (name, price, active)
    VALUES (?, ?, 1)";
const SELECT_ONE: &str = "SELECT id, name, price, active FROM widgets \
    WHERE id = ?";
/// The primary key every lookup benchmark fetches.
const LOOKUP_ID: i64 = 50;

/// An in-memory rusqlite connection holding the same `rows` widgets as
/// [`seeded_db`].
fn seeded_rusqlite(rows: i64) -> rusqlite::Connection {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    let mut insert = conn.prepare(INSERT).unwrap();
    for i in 0..rows {
        insert.execute((format!("widget-{i}"), i)).unwrap();
    }
    drop(insert);
    conn
}

/// One widget by primary key through rusqlite's statement cache, decoded by
/// column position like [`RawWidget`]'s `FromRow`.
fn rusqlite_get(conn: &rusqlite::Connection, id: i64) -> RawWidget {
    let mut stmt = conn.prepare_cached(SELECT_ONE).unwrap();
    stmt.query_row([id], |row| {
        Ok(RawWidget {
            id: row.get(0)?,
            name: row.get(1)?,
            price: row.get(2)?,
            active: row.get(3)?,
        })
    })
    .unwrap()
}

/// Decode by cloning each value out of its row (`Model::from_row`).
fn borrowed(rows: Vec<Row>) -> Vec<Widget> {
    let decode = |row: &Row| Widget::from_row(row, "").unwrap();
    rows.iter().map(decode).collect()
}

/// Decode by moving each value out of its row (`Model::from_row_mut`).
fn moved(rows: Vec<Row>) -> Vec<Widget> {
    let decode = |mut row: Row| Widget::from_row_mut(&mut row, "").unwrap();
    rows.into_iter().map(decode).collect()
}

/// Decode through one position plan for the shared header
/// (`Model::from_cells`), as `QuerySet::all` does over materialized rows.
fn planned(rows: Vec<Row>) -> Vec<Widget> {
    let Some(first) = rows.first() else {
        return Vec::new();
    };
    let plan = ColumnPlan::new(Widget::META, first.columns(), "");
    let decode = |mut row: Row| Widget::from_cells(&mut row, &plan).unwrap();
    rows.into_iter().map(decode).collect()
}

fn build(db: &Db) -> QuerySet<Widget> {
    Widget::objects(db)
        .filter(Widget::active.eq(true))
        .filter(Widget::price.gt(10_i64))
        .order_by([Widget::price.desc()])
        .limit(50)
}

/// The queryset `get(Widget::id.eq(id))` runs: the filter plus the
/// `limit(2)` that detects duplicate matches.
fn build_get(db: &Db, id: i64) -> QuerySet<Widget> {
    Widget::objects(db).filter(Widget::id.eq(id)).limit(2)
}

/// An in-memory native SQLite database holding `rows` widgets, with its
/// default dispatch (reads inline on the calling task).
async fn seeded_db(rows: i64) -> Db {
    let backend = NativeSqliteBackend::connect("sqlite::memory:")
        .await
        .unwrap();
    let db = Db::new(backend);
    seed_db(&db, rows).await;
    db
}

async fn seed_db(db: &Db, rows: i64) {
    db.execute_script(SCHEMA).await.unwrap();
    let widgets = (0..rows)
        .map(|i| Widget {
            id: 0,
            name: format!("widget-{i}"),
            price: i,
            active: true,
        })
        .collect();
    Widget::objects(db).bulk_create(widgets).await.unwrap();
}

fn bench_orm(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let db = runtime.block_on(seeded_db(100));

    let fetched = runtime.block_on(Widget::objects(&db).all()).unwrap();
    assert_eq!(fetched.len(), 100);
    let ids: i64 = fetched.iter().map(|row| row.id).sum();
    let prices: i64 = fetched.iter().map(|row| row.price).sum();
    assert_eq!((ids, prices), (5050, 4950));
    assert!(fetched.iter().all(|row| row.active));

    let mut group = c.benchmark_group("orm");
    group.bench_function("queryset_build", |b| b.iter(|| black_box(build(&db))));

    let plan = build(&db).plan().clone();
    group.bench_function("compile/sqlite", |b| {
        b.iter(|| compile(black_box(&plan), &Sqlite).unwrap());
    });
    group.bench_function("compile/postgres", |b| {
        b.iter(|| compile(black_box(&plan), &Postgres).unwrap());
    });
    group.bench_function("sqlite_fetch_100_rows", |b| {
        b.to_async(&runtime)
            .iter(|| async { Widget::objects(&db).all().await.unwrap() });
    });
    let rows = runtime
        .block_on(db.fetch(Widget::objects(&db).plan()))
        .unwrap()
        .rows;
    assert_eq!(rows.len(), 100);
    // Both sides pay for the clone that hands the closure its own rows.
    group.bench_function("decode_100_rows/borrowed", |b| {
        b.iter_batched(|| rows.clone(), borrowed, BatchSize::SmallInput);
    });
    group.bench_function("decode_100_rows/moved", |b| {
        b.iter_batched(|| rows.clone(), moved, BatchSize::SmallInput);
    });
    group.bench_function("decode_100_rows/planned", |b| {
        b.iter_batched(|| rows.clone(), planned, BatchSize::SmallInput);
    });

    let conn = seeded_rusqlite(100);
    let got = runtime
        .block_on(Widget::objects(&db).get(Widget::id.eq(LOOKUP_ID)))
        .unwrap();
    let floor = rusqlite_get(&conn, LOOKUP_ID);
    assert_eq!((got.id, got.price, got.active), (50, 49, true));
    assert_eq!(got.name, "widget-49");
    assert_eq!(
        (floor.id, floor.price, floor.active),
        (got.id, got.price, got.active)
    );
    assert_eq!(floor.name, got.name);
    group.bench_function("get_by_pk/siderite", |b| {
        b.to_async(&runtime).iter(|| async {
            Widget::objects(&db)
                .get(Widget::id.eq(black_box(LOOKUP_ID)))
                .await
                .unwrap()
        });
    });
    group.bench_function("get_by_pk/rusqlite", |b| {
        b.iter(|| rusqlite_get(&conn, black_box(LOOKUP_ID)));
    });
    group.bench_function("get_by_pk/build_compile", |b| {
        b.iter(|| {
            let queryset = build_get(&db, black_box(LOOKUP_ID));
            compile(queryset.plan(), &Sqlite).unwrap()
        });
    });
    group.finish();
}

criterion_group!(benches, bench_orm);
criterion_main!(benches);

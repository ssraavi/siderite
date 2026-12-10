//! Migrations: project state from model metadata, the autodetector, DDL
//! rendering per backend, and applying an initial migration to SQLite.
//!
//! Uses only API that 0.1.0 already had apart from [`sqlite_db`], so the
//! same workloads measure both releases.
#![allow(clippy::unwrap_used, missing_docs)]

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use siderite::orm::{BackendKind, Db, ModelMeta};
use siderite::prelude::*;
use siderite_backends::sqlite::native::NativeSqliteBackend;
use siderite_migrations::schema_editor::statements;
use siderite_migrations::{FieldState, Migration, MigrationGraph};
use siderite_migrations::{Migrator, Operation, ProjectState, SqlType, diff};
use std::hint::black_box;

/// The root every other model points at.
#[derive(Debug, Clone, Model)]
#[model(table = "orgs", ordering = ["id"])]
struct Org {
    #[field(primary_key, auto)]
    id: i64,
    #[field(max_length = 100)]
    name: String,
}

/// Declare a model with a foreign key to [`Org`] and a mix of columns.
macro_rules! models {
    ($($name:ident => $table:literal),+ $(,)?) => {$(
        #[derive(Debug, Clone, Model)]
        #[model(table = $table, ordering = ["id"])]
        struct $name {
            #[field(primary_key, auto)]
            id: i64,
            org: ForeignKey<Org>,
            #[field(max_length = 200, index)]
            title: String,
            body: Option<String>,
            amount: i64,
            ratio: f64,
            active: bool,
            created: DateTime<Utc>,
        }
    )+};
}

models! {
    Project => "projects", Task => "tasks", Comment => "comments",
    Label => "labels", Invoice => "invoices", Payment => "payments",
    Report => "reports", Audit => "audits", Ticket => "tickets",
}

/// Metadata of all ten models.
fn metas() -> Vec<&'static ModelMeta> {
    vec![
        Org::META,
        Project::META,
        Task::META,
        Comment::META,
        Label::META,
        Invoice::META,
        Payment::META,
        Report::META,
        Audit::META,
        Ticket::META,
    ]
}

/// The initial operations for [`metas`].
fn initial_ops(to: &ProjectState) -> Vec<Operation> {
    diff(&ProjectState::new(), to).unwrap()
}

/// A one-migration graph creating every model.
fn graph(ops: Vec<Operation>) -> MigrationGraph {
    let initial = Migration::new("0001_initial", vec![], ops, true, vec![]);
    MigrationGraph::build(vec![initial.unwrap()]).unwrap()
}

/// A fresh in-memory SQLite database.
async fn sqlite_db() -> Db {
    let backend = NativeSqliteBackend::connect("sqlite::memory:").await;
    Db::new(backend.unwrap())
}

fn bench_state(c: &mut Criterion) {
    let metas = metas();
    let to = ProjectState::from_metas(&metas);
    let ops = initial_ops(&to);
    assert!(ops.len() >= 10, "{ops:?}");
    let mut changed = to.clone();
    changed
        .model_mut("Ticket")
        .unwrap()
        .fields
        .push(FieldState::new("priority", "priority", SqlType::Integer));
    assert_eq!(diff(&to, &changed).unwrap().len(), 1);

    let mut group = c.benchmark_group("migrations");
    group.bench_function("state/from_metas_10", |b| {
        b.iter(|| ProjectState::from_metas(black_box(&metas)));
    });
    group.bench_function("autodetect/initial_10", |b| {
        b.iter(|| initial_ops(black_box(&to)));
    });
    group.bench_function("autodetect/add_field", |b| {
        b.iter(|| diff(black_box(&to), &changed).unwrap());
    });
    let kinds = [
        ("sqlite", BackendKind::Sqlite),
        ("postgres", BackendKind::Postgres),
        ("mysql", BackendKind::MySql),
    ];
    let empty = ProjectState::new();
    for (name, kind) in kinds {
        assert!(!statements(kind, &empty, &ops).unwrap().is_empty());
        group.bench_function(format!("ddl_initial_10/{name}"), |b| {
            b.iter(|| statements(kind, &empty, black_box(&ops)).unwrap());
        });
    }
    group.bench_function("graph_build", |b| {
        b.iter_batched(|| ops.clone(), graph, BatchSize::SmallInput);
    });

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let graph = graph(ops);
    group.bench_function("apply_initial_10/sqlite_memory", |b| {
        b.to_async(&runtime).iter(|| async {
            let db = sqlite_db().await;
            let migrator = Migrator::new(&db, &graph);
            migrator.migrate(None, false).await.unwrap()
        });
    });
    group.bench_function("connect/sqlite_memory", |b| {
        b.to_async(&runtime).iter(sqlite_db);
    });
    group.finish();
}

criterion_group!(benches, bench_state);
criterion_main!(benches);

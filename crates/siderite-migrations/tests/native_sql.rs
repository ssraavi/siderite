//! The migrator sends its own SQL through the native path.
//!
//! A backend that rewrites raw placeholders must never scan bookkeeping,
//! lock or probe SQL the migrator already wrote for the dialect. The
//! guard below fails every raw call, so any migrator step that used one
//! fails the run.
#![allow(clippy::unwrap_used)]

#[path = "common/backend.rs"]
mod backend;

use async_trait::async_trait;
use backend::TestSqlite;
use siderite_migrations::{EmbeddedFile, MigrationGraph, Migrator};
use siderite_migrations::{embed_migrations, load_embedded};
use siderite_orm::{Backend, BackendCapabilities, Db, ExecResult, Executor};
use siderite_orm::{IsolationLevel, OrmError, QueryError, QueryPlan};
use siderite_orm::{QueryResult, RowSink, Transaction, Value, WritePlan};
use std::ops::Deref;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

type Binds = Vec<Value>;
type Sink<'a> = &'a mut dyn RowSink;
type Count = Result<u64, OrmError>;
type Rows = Result<QueryResult, OrmError>;
type Res = Result<(), OrmError>;
type Scope = Result<Box<dyn Transaction>, OrmError>;

const FIXTURES: &[EmbeddedFile] = embed_migrations!("tests/fixtures/embedded");

/// Adds a NOT NULL column, then retypes it, so the SQLite probes run.
const RANK: EmbeddedFile = EmbeddedFile {
    name: "0003_tag_rank.json",
    source: r#"{
  "id": "0003_tag_rank",
  "dependencies": ["0002_noop"],
  "operations": [
    {
      "op": "add_field",
      "model": "Tag",
      "field": {
        "name": "rank", "column": "rank", "sql_type": "big_int",
        "nullable": false, "primary_key": false, "auto": false,
        "unique": false, "index": false
      }
    },
    {
      "op": "alter_field",
      "model": "Tag",
      "name": "rank",
      "field": {
        "name": "rank", "column": "rank", "sql_type": "text",
        "nullable": true, "primary_key": false, "auto": false,
        "unique": false, "index": false
      }
    }
  ],
  "atomic": true,
  "checksum": "0000000000000000"
}"#,
};

/// Fails raw SQL and counts native SQL.
struct Guard<P> {
    inner: P,
    native: Arc<AtomicUsize>,
}

impl<P> Guard<P> {
    fn scope(&self, inner: Box<dyn Transaction>) -> Box<dyn Transaction> {
        Box::new(Guard {
            inner,
            native: Arc::clone(&self.native),
        })
    }

    fn native(&self) {
        self.native.fetch_add(1, Ordering::Relaxed);
    }
}

fn scanned(sql: &str) -> OrmError {
    let message = format!("migrator sent raw SQL: {sql}");
    QueryError::InvalidPlan(message).into()
}

#[async_trait]
impl<P> Executor for Guard<P>
where
    P: Deref + Send + Sync + 'static,
    P::Target: Executor,
{
    fn capabilities(&self) -> BackendCapabilities {
        self.inner.capabilities()
    }

    async fn fetch(&self, plan: &QueryPlan) -> Rows {
        self.inner.fetch(plan).await
    }

    async fn execute(&self, plan: &WritePlan) -> Result<ExecResult, OrmError> {
        self.inner.execute(plan).await
    }

    async fn fetch_raw(&self, sql: &str, _params: Binds) -> Rows {
        Err(scanned(sql))
    }

    async fn fetch_raw_each(
        &self,
        sql: &str,
        _params: Binds,
        // Never receives a row.
        _sink: Sink<'_>,
    ) -> Res {
        Err(scanned(sql))
    }

    async fn execute_raw(&self, sql: &str, _params: Binds) -> Count {
        Err(scanned(sql))
    }

    async fn fetch_native(&self, sql: &str, params: Binds) -> Rows {
        self.native();
        self.inner.fetch_native(sql, params).await
    }

    async fn fetch_native_each(
        &self,
        sql: &str,
        params: Binds,
        // Receives every row.
        sink: Sink<'_>,
    ) -> Res {
        self.native();
        self.inner.fetch_native_each(sql, params, sink).await
    }

    async fn execute_native(&self, sql: &str, params: Binds) -> Count {
        self.native();
        self.inner.execute_native(sql, params).await
    }

    async fn execute_script(&self, sql: &str) -> Res {
        self.inner.execute_script(sql).await
    }
}

#[async_trait]
impl Backend for Guard<Arc<dyn Backend>> {
    async fn begin(&self, isolation: Option<IsolationLevel>) -> Scope {
        let inner = self.inner.begin(isolation).await?;
        Ok(self.scope(inner))
    }

    async fn begin_schema(&self, transactional: bool) -> Scope {
        let inner = self.inner.begin_schema(transactional).await?;
        Ok(self.scope(inner))
    }
}

#[async_trait]
impl Transaction for Guard<Box<dyn Transaction>> {
    async fn commit(&self) -> Res {
        self.inner.commit().await
    }

    async fn rollback(&self) -> Res {
        self.inner.rollback().await
    }
}

#[tokio::test]
async fn migrator_never_sends_raw_sql() {
    let sqlite = TestSqlite::connect("sqlite::memory:").await.unwrap();
    let native = Arc::new(AtomicUsize::new(0));
    let guard = Guard {
        inner: Arc::new(sqlite) as Arc<dyn Backend>,
        native: Arc::clone(&native),
    };
    let db = Db::new(guard);
    let mut files = FIXTURES.to_vec();
    files.push(RANK);
    let graph = MigrationGraph::build(load_embedded(&files).unwrap()).unwrap();
    let migrator = Migrator::new(&db, &graph);

    let report = migrator.migrate(None, false).await.unwrap();
    assert_eq!(report.applied.len(), 3, "{:?}", report.applied);
    let shown = migrator.show().await.unwrap();
    assert!(shown.iter().all(|(_, applied)| *applied), "{shown:?}");
    assert!(migrator.lock_holder().await.unwrap().is_none());
    migrator.inspect_recovery().await.unwrap();
    let back = migrator.rollback(None, Some(1), false).await.unwrap();
    assert_eq!(back.applied, ["0003_tag_rank"]);

    assert!(native.load(Ordering::Relaxed) > 0, "no native SQL ran");
}

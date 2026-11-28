//! Which SQLite backend the SQLite tests run against.
//!
//! Tests build their backend with `TestSqlite::connect(url)`: SQLx's
//! `SqliteBackend`, or `NativeSqliteBackend` with `SIDERITE_TEST_SQLITE=
//! native`. The dev-dependency on `siderite-backends` always builds both,
//! so this crate needs no feature of its own. Mirrors
//! `siderite-backends/tests/common/backend.rs`; the unit tests and suites
//! without the rest of `common` include this file alone with `#[path]`.

use async_trait::async_trait;
use siderite_orm::{Backend, BackendCapabilities, BackendError};
use siderite_orm::{ExecResult, Executor, IsolationLevel, OrmError};
use siderite_orm::{QueryPlan, QueryResult, RowSink, Transaction};
use siderite_orm::{Value, WritePlan};
use std::sync::Arc;

/// What every forwarded call returns.
type Res<T> = Result<T, OrmError>;

/// An open transaction.
type Tx = Box<dyn Transaction>;

/// The variable that picks the SQLite backend under test: `sqlx` (or
/// unset) or `native`.
pub const DRIVER_VAR: &str = "SIDERITE_TEST_SQLITE";

/// The SQLite backend under test, picked by [`DRIVER_VAR`] when connecting.
#[derive(Clone)]
pub struct TestSqlite(Arc<dyn Backend>);

impl TestSqlite {
    /// Connect the backend [`DRIVER_VAR`] names to `url`.
    ///
    /// # Panics
    /// When the variable names no SQLite backend this build has.
    pub async fn connect(url: &str) -> Result<Self, BackendError> {
        use siderite_backends::sqlite::SqliteBackend;
        if native() {
            use siderite_backends::sqlite::native::NativeSqliteBackend;
            let native = NativeSqliteBackend::connect(url).await?;
            return Ok(Self(Arc::new(native)));
        }
        Ok(Self(Arc::new(SqliteBackend::connect(url).await?)))
    }
}

/// Whether [`DRIVER_VAR`] picks the native backend.
fn native() -> bool {
    match std::env::var(DRIVER_VAR).as_deref() {
        Err(_) | Ok("" | "sqlx") => false,
        Ok("native") => true,
        Ok(other) => panic!(
            "{DRIVER_VAR}={other}: \
             expected `sqlx` or `native`"
        ),
    }
}

#[async_trait]
impl Executor for TestSqlite {
    fn capabilities(&self) -> BackendCapabilities {
        self.0.capabilities()
    }

    async fn fetch(&self, plan: &QueryPlan) -> Res<QueryResult> {
        self.0.fetch(plan).await
    }

    async fn fetch_each(
        &self,
        plan: &QueryPlan,
        // Receives every row.
        sink: &mut dyn RowSink,
    ) -> Res<()> {
        self.0.fetch_each(plan, sink).await
    }

    async fn execute(&self, plan: &WritePlan) -> Res<ExecResult> {
        self.0.execute(plan).await
    }

    async fn fetch_raw(
        &self,
        sql: &str,
        // Bound, never interpolated.
        params: Vec<Value>,
    ) -> Res<QueryResult> {
        self.0.fetch_raw(sql, params).await
    }

    async fn execute_raw(&self, sql: &str, params: Vec<Value>) -> Res<u64> {
        self.0.execute_raw(sql, params).await
    }

    async fn execute_script(&self, sql: &str) -> Res<()> {
        self.0.execute_script(sql).await
    }
}

#[async_trait]
impl Backend for TestSqlite {
    fn read_parameter_count(&self, plan: &QueryPlan) -> Res<Option<usize>> {
        self.0.read_parameter_count(plan)
    }

    async fn begin(&self, isolation: Option<IsolationLevel>) -> Res<Tx> {
        self.0.begin(isolation).await
    }

    async fn begin_schema(&self, transactional: bool) -> Res<Tx> {
        self.0.begin_schema(transactional).await
    }
}

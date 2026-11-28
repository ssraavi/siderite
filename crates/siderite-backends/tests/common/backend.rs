//! Which SQLite backend the shared suites run against.
//!
//! The suites build their backend with `TestSqlite::connect(url)`: SQLx's
//! `SqliteBackend`, or `NativeSqliteBackend` with `SIDERITE_TEST_SQLITE=
//! native` (and the `sqlite-native` feature). The choice is made at run
//! time, not by the feature, so a build with every feature on (as
//! `cargo test --workspace --all-features` makes) still runs the suites on
//! SQLx; CI runs them a second time with the variable set. Suites without
//! the rest of `common` include this file alone with
//! `#[path = "common/backend.rs"] mod backend;`.

use async_trait::async_trait;
use siderite_orm::{Backend, BackendCapabilities, BackendError, ExecResult};
use siderite_orm::{Executor, IsolationLevel, OrmError, QueryPlan};
use siderite_orm::{QueryResult, RowSink, Transaction, Value, WritePlan};
use std::sync::Arc;

/// What every call [`TestSqlite`] forwards returns.
type Out<T> = Result<T, OrmError>;

/// The row sink [`Executor::fetch_each`] streams into.
type Sink<'a> = &'a mut dyn RowSink;

/// The parameters of a raw statement.
type Params = Vec<Value>;

/// A transaction on the backend under test.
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
            #[cfg(feature = "sqlite-native")]
            {
                use siderite_backends::sqlite::native::NativeSqliteBackend;
                let native = NativeSqliteBackend::connect(url).await?;
                return Ok(Self(Arc::new(native)));
            }
            #[cfg(not(feature = "sqlite-native"))]
            panic!("{DRIVER_VAR}=native needs `--features sqlite-native`");
        }
        Ok(Self(Arc::new(SqliteBackend::connect(url).await?)))
    }
}

/// Whether [`DRIVER_VAR`] picks the native backend.
fn native() -> bool {
    match std::env::var(DRIVER_VAR).as_deref() {
        Err(_) | Ok("" | "sqlx") => false,
        Ok("native") => true,
        Ok(v) => panic!("{DRIVER_VAR}={v}: expected `sqlx` or `native`"),
    }
}

#[async_trait]
impl Executor for TestSqlite {
    fn capabilities(&self) -> BackendCapabilities {
        self.0.capabilities()
    }

    async fn fetch(&self, plan: &QueryPlan) -> Out<QueryResult> {
        self.0.fetch(plan).await
    }

    async fn fetch_each(&self, plan: &QueryPlan, sink: Sink<'_>) -> Out<()> {
        self.0.fetch_each(plan, sink).await
    }

    async fn execute(&self, plan: &WritePlan) -> Out<ExecResult> {
        self.0.execute(plan).await
    }

    async fn fetch_raw(&self, sql: &str, params: Params) -> Out<QueryResult> {
        self.0.fetch_raw(sql, params).await
    }

    async fn execute_raw(&self, sql: &str, params: Params) -> Out<u64> {
        self.0.execute_raw(sql, params).await
    }

    async fn execute_script(&self, sql: &str) -> Out<()> {
        self.0.execute_script(sql).await
    }
}

#[async_trait]
impl Backend for TestSqlite {
    fn read_parameter_count(&self, plan: &QueryPlan) -> Out<Option<usize>> {
        self.0.read_parameter_count(plan)
    }

    async fn begin(&self, isolation: Option<IsolationLevel>) -> Out<Tx> {
        self.0.begin(isolation).await
    }

    async fn begin_schema(&self, transactional: bool) -> Out<Tx> {
        self.0.begin_schema(transactional).await
    }
}

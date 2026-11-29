//! Native PostgreSQL adapter (feature `postgres-native`), through
//! tokio-postgres and without SQLx.
//!
//! It binds and decodes values as [`PgBackend`](super::PgBackend) does
//! (feature `postgres`), classifies errors the same way and pins sessions to
//! UTC, so the same plans and SQL behave the same on both. What differs:
//!
//! - **Statements** are prepared once per connection and kept in a
//!   per-connection LRU cache ([`NativePgOptions::statement_cache`]), keyed
//!   by SQL and parameter types. A cached statement the server invalidated
//!   (`cached plan must not change result type`) is prepared again once,
//!   outside a transaction.
//! - **Transactions** begin with one `BEGIN ISOLATION LEVEL ...` statement.
//!   Dropped without commit, a transaction is rolled back before its
//!   connection is reused.
//! - **Cancellation**: a call dropped mid-flight retires its connection,
//!   since the session state is unknown. Nothing is retried after a
//!   transport error.
//! - **TLS** is always built in. `sslmode` follows libpq: `disable`;
//!   `prefer` (default) and `require` without certificate checks;
//!   `verify-ca` and `verify-full` against `sslrootcert` or the Mozilla
//!   roots.
//!
//! Rows reach models straight from the driver rows through
//! [`fetch_each`](Executor::fetch_each), without building
//! [`Row`](siderite_orm::Row)s.

mod codec;
mod describe;
mod error;
mod pool;
mod tls;

use crate::results::{affected_result, returning_result};
use crate::sql::{CompiledQuery, Postgres, compile, compile_write};
use async_trait::async_trait;
use codec::DriverCells;
use pool::{Lease, Opener, Pool};
use siderite_orm::typed::{Describe, Introspect};
use siderite_orm::{
    Backend, BackendCapabilities, BackendError, ExecResult, Executor, Feature, IsolationLevel,
    OrmError, QueryError, QueryPlan, QueryResult, RowSink, Transaction, Value, WritePlan,
};
use std::fmt;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

/// Pool and statement-cache settings for [`NativePgBackend`].
#[derive(Debug, Clone)]
pub struct NativePgOptions {
    /// Most open connections (default 10).
    pub max_connections: usize,
    /// How long a caller waits for a free connection (default 30 s).
    pub acquire_timeout: Duration,
    /// Prepared statements kept per connection (default 100; 0 disables).
    pub statement_cache: usize,
    /// Statements run on every new connection before the adapter's own
    /// `SET TIME ZONE 'UTC'`.
    pub session_setup: Vec<String>,
}

impl Default for NativePgOptions {
    fn default() -> Self {
        Self {
            max_connections: 10,
            acquire_timeout: Duration::from_secs(30),
            statement_cache: 100,
            session_setup: Vec::new(),
        }
    }
}

/// PostgreSQL adapter on tokio-postgres; see the [module docs](self).
///
/// Clones share the pool.
#[derive(Clone)]
pub struct NativePgBackend {
    pool: Arc<Pool>,
}

impl fmt::Debug for NativePgBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The configuration holds the password.
        f.debug_struct("NativePgBackend").finish_non_exhaustive()
    }
}

impl NativePgBackend {
    /// Connect to `url` (`postgres://user:pass@host/db`) with
    /// [`NativePgOptions::default`].
    ///
    /// # Errors
    /// [`BackendError::Connection`] if the URL is invalid or the first
    /// connection cannot be opened.
    pub async fn connect(url: &str) -> Result<Self, BackendError> {
        Self::connect_with(url, NativePgOptions::default()).await
    }

    /// Connect with explicit options. One connection is opened now, so a
    /// bad URL, password or TLS setting fails here.
    ///
    /// Args:
    ///     url: `postgres://` or `postgresql://` URL; `sslmode` and
    ///         `sslrootcert` as for libpq.
    ///     options: Pool and cache settings.
    ///
    /// Returns:
    ///     The backend.
    ///
    /// # Errors
    /// [`BackendError::Connection`] for an invalid URL or setting, or a
    /// failed first connection. Messages never repeat the URL.
    pub async fn connect_with(url: &str, options: NativePgOptions) -> Result<Self, BackendError> {
        if options.max_connections == 0 {
            return Err(BackendError::Connection(
                "native PostgreSQL needs at least one connection".into(),
            ));
        }
        let split = tls::split(url)?;
        let mut config = tokio_postgres::Config::from_str(&split.url)
            .map_err(|e| BackendError::Connection(e.to_string()))?;
        config.ssl_mode(split.mode);
        let opener = Opener {
            config,
            connector: split.connector,
            setup: Opener::setup(&options.session_setup),
            statement_cache: options.statement_cache,
        };
        let pool = Pool::new(opener, options.max_connections, options.acquire_timeout);
        drop(pool.lease().await.map_err(connection)?);
        Ok(Self { pool })
    }
}

/// A failure to open the first connection, as a connection error.
fn connection(error: OrmError) -> BackendError {
    match error {
        OrmError::Backend(error) => error,
        other => BackendError::Connection(other.to_string()),
    }
}

#[async_trait]
impl Executor for NativePgBackend {
    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities::postgres()
    }

    async fn fetch(&self, plan: &QueryPlan) -> Result<QueryResult, OrmError> {
        let compiled = compile(plan, &Postgres)?;
        fetch(&mut self.pool.lease().await?, &compiled).await
    }

    async fn fetch_each(
        &self,
        plan: &QueryPlan,
        // Fed straight from the driver rows.
        sink: &mut dyn RowSink,
    ) -> Result<(), OrmError> {
        let compiled = compile(plan, &Postgres)?;
        each(
            &mut self.pool.lease().await?,
            &compiled.sql,
            &compiled.params,
            sink,
        )
        .await
    }

    async fn execute(&self, plan: &WritePlan) -> Result<ExecResult, OrmError> {
        let compiled = compile_write(plan, &Postgres)?;
        let returning = !plan.returning().is_empty();
        write(&mut self.pool.lease().await?, &compiled, returning).await
    }

    async fn fetch_raw(&self, sql: &str, params: Vec<Value>) -> Rows {
        raw_fetch(&mut self.pool.lease().await?, sql, &params).await
    }

    async fn fetch_raw_each(
        &self,
        sql: &str,
        params: Vec<Value>,
        // Fed straight from the driver rows.
        sink: &mut dyn RowSink,
    ) -> Result<(), OrmError> {
        each(&mut self.pool.lease().await?, sql, &params, sink).await
    }

    async fn execute_raw(&self, sql: &str, params: Vec<Value>) -> Count {
        self.pool.lease().await?.execute(sql, &params).await
    }

    async fn execute_script(&self, sql: &str) -> Result<(), OrmError> {
        self.pool.lease().await?.script(sql).await
    }
}

#[async_trait]
impl Introspect for NativePgBackend {
    async fn describe(&self, sql: &str) -> Result<Describe, OrmError> {
        self.pool.lease().await?.describe(sql).await
    }
}

#[async_trait]
impl Backend for NativePgBackend {
    fn read_parameter_count(&self, plan: &QueryPlan) -> Result<Option<usize>, OrmError> {
        Ok(Some(compile(plan, &Postgres)?.params.len()))
    }

    async fn begin(
        &self,
        isolation: Option<IsolationLevel>,
    ) -> Result<Box<dyn Transaction>, OrmError> {
        if let Some(level) = isolation {
            self.capabilities().require(Feature::Isolation(level))?;
        }
        let mut lease = self.pool.lease().await?;
        lease.script(begin_sql(isolation)).await?;
        lease.in_transaction(true);
        Ok(Box::new(Pinned::new(lease, Mode::Transaction)))
    }

    async fn begin_schema(&self, transactional: bool) -> Result<Box<dyn Transaction>, OrmError> {
        if transactional {
            return self.begin(None).await;
        }
        let mut lease = self.pool.lease().await?;
        // A session lock (`pg_advisory_lock`) must never reach another
        // caller: the connection is closed when this handle ends.
        lease.retire = true;
        Ok(Box::new(Pinned::new(lease, Mode::Held)))
    }
}

/// `BEGIN` at `level`, as one static statement.
fn begin_sql(level: Option<IsolationLevel>) -> &'static str {
    match level {
        None => "BEGIN",
        Some(IsolationLevel::ReadCommitted) => "BEGIN ISOLATION LEVEL READ COMMITTED",
        Some(IsolationLevel::RepeatableRead) => "BEGIN ISOLATION LEVEL REPEATABLE READ",
        Some(IsolationLevel::Serializable) => "BEGIN ISOLATION LEVEL SERIALIZABLE",
    }
}

type Rows = Result<QueryResult, OrmError>;
type Count = Result<u64, OrmError>;

async fn fetch(lease: &mut Lease, compiled: &CompiledQuery) -> Rows {
    raw_fetch(lease, &compiled.sql, &compiled.params).await
}

async fn raw_fetch(lease: &mut Lease, sql: &str, params: &[Value]) -> Rows {
    let rows = lease.fetch(sql, params).await?;
    Ok(QueryResult {
        rows: codec::decode_rows(&rows)?,
    })
}

async fn each(
    lease: &mut Lease,
    sql: &str,
    params: &[Value],
    sink: &mut dyn RowSink,
) -> Result<(), OrmError> {
    let rows = lease.fetch(sql, params).await?;
    let Some(names) = codec::header(&rows) else {
        return Ok(());
    };
    for row in &rows {
        sink.push(&mut DriverCells::new(&names, row))?;
    }
    Ok(())
}

async fn write(
    lease: &mut Lease,
    compiled: &CompiledQuery,
    returning: bool,
) -> Result<ExecResult, OrmError> {
    if returning {
        Ok(returning_result(fetch(lease, compiled).await?.rows))
    } else {
        let changed = lease.execute(&compiled.sql, &compiled.params).await?;
        Ok(affected_result(changed))
    }
}

/// What a [`Pinned`] connection is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// An SQL transaction: commit or roll it back.
    Transaction,
    /// A connection held outside a transaction (a migration lock): close
    /// it either way.
    Held,
}

/// One connection held for a transaction or a migration lock. Empty once
/// finished, so later use fails with [`QueryError::TransactionClosed`].
struct Pinned {
    lease: Mutex<Option<Lease>>,
    mode: Mode,
}

impl Pinned {
    fn new(lease: Lease, mode: Mode) -> Self {
        Self {
            lease: Mutex::new(Some(lease)),
            mode,
        }
    }

    async fn finish(&self, statement: &str) -> Result<(), OrmError> {
        let mut lease = self
            .lease
            .lock()
            .await
            .take()
            .ok_or(QueryError::TransactionClosed)?;
        if self.mode == Mode::Held {
            return Ok(());
        }
        let done = lease.script(statement).await;
        if done.is_ok() {
            lease.in_transaction(false);
        }
        done
    }
}

/// Run `$body` with `$lease` bound to the held lease.
macro_rules! with_lease {
    ($pinned:expr, $lease:ident => $body:expr) => {{
        let mut guard = $pinned.lease.lock().await;
        let $lease = guard.as_mut().ok_or(QueryError::TransactionClosed)?;
        $body
    }};
}

#[async_trait]
impl Executor for Pinned {
    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities::postgres()
    }

    async fn fetch(&self, plan: &QueryPlan) -> Result<QueryResult, OrmError> {
        let compiled = compile(plan, &Postgres)?;
        with_lease!(self, lease => fetch(lease, &compiled).await)
    }

    async fn fetch_each(
        &self,
        plan: &QueryPlan,
        // Fed straight from the driver rows.
        sink: &mut dyn RowSink,
    ) -> Result<(), OrmError> {
        let compiled = compile(plan, &Postgres)?;
        with_lease!(self, lease => each(lease, &compiled.sql, &compiled.params, sink).await)
    }

    async fn execute(&self, plan: &WritePlan) -> Result<ExecResult, OrmError> {
        let compiled = compile_write(plan, &Postgres)?;
        let returning = !plan.returning().is_empty();
        with_lease!(self, lease => write(lease, &compiled, returning).await)
    }

    async fn fetch_raw(&self, sql: &str, params: Vec<Value>) -> Rows {
        with_lease!(self, lease => raw_fetch(lease, sql, &params).await)
    }

    async fn fetch_raw_each(
        &self,
        sql: &str,
        params: Vec<Value>,
        // Fed straight from the driver rows.
        sink: &mut dyn RowSink,
    ) -> Result<(), OrmError> {
        with_lease!(self, lease => each(lease, sql, &params, sink).await)
    }

    async fn execute_raw(&self, sql: &str, params: Vec<Value>) -> Count {
        with_lease!(self, lease => lease.execute(sql, &params).await)
    }

    async fn execute_script(&self, sql: &str) -> Result<(), OrmError> {
        with_lease!(self, lease => lease.script(sql).await)
    }
}

#[async_trait]
impl Transaction for Pinned {
    async fn commit(&self) -> Result<(), OrmError> {
        self.finish("COMMIT").await
    }

    async fn rollback(&self) -> Result<(), OrmError> {
        self.finish("ROLLBACK").await
    }
}

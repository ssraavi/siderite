//! Native PostgreSQL adapter (feature `postgres-native`), through
//! tokio-postgres.
//!
//! It binds and decodes values as the former SQLx-based backend did (so
//! stored data and error handling carry over), classifies
//! constraint errors, and pins sessions to UTC. In detail:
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
//! - **Poolers**: behind a transaction-mode pooler (PgBouncer, Supabase's
//!   port 6543) statements are sent unnamed and the time zone is set per
//!   transaction; see [`PoolerMode`] for the URL keys and detection.
//!   Per-request settings and Supabase row-level security go through
//!   [`scope`](super::scope).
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
mod env;
mod error;
mod pool;
mod pooler;
mod tls;

pub use pooler::PoolerMode;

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
use std::borrow::Cow;
use std::fmt;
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
    /// The URL key `statement_cache` wins.
    pub statement_cache: usize,
    /// Statements run on every new connection before the adapter's own
    /// `SET TIME ZONE 'UTC'`. Refused behind a transaction-mode pooler,
    /// where they would leak to other clients: use
    /// [`scope`](super::scope) or `ALTER ROLE ... SET` there.
    pub session_setup: Vec<String>,
    /// The pooler in front of the server (default [`PoolerMode::Auto`]).
    /// The URL keys `pooler` and `pgbouncer` win.
    pub pooler: PoolerMode,
}

impl Default for NativePgOptions {
    fn default() -> Self {
        Self {
            max_connections: 10,
            acquire_timeout: Duration::from_secs(30),
            statement_cache: 100,
            session_setup: Vec::new(),
            pooler: PoolerMode::Auto,
        }
    }
}

/// PostgreSQL adapter on tokio-postgres; see the [module docs](self).
///
/// Clones share the pool.
#[derive(Clone)]
pub struct NativePgBackend {
    pool: Arc<Pool>,
    /// One session-mode connection for migration locks, when the pool is
    /// behind a transaction-mode pooler with a known session port.
    session: Option<Arc<Pool>>,
    /// The pool is behind a transaction-mode pooler.
    transaction_mode: bool,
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
    ///         `sslrootcert` as for libpq, and the pooler keys of
    ///         [`PoolerMode`].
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
        let (url, keys) = pooler::split(url)?;
        let resolved = env::resolve(&url)?;
        let pooling = pooler::settle(&keys, options.pooler, &resolved.configs);
        let unnamed = pooling.mode == PoolerMode::Transaction;
        if unnamed && !options.session_setup.is_empty() {
            return Err(BackendError::Connection(
                "session_setup needs a session, and a transaction-mode \
                 pooler shares server sessions between clients; use \
                 postgres::scope or ALTER ROLE ... SET instead"
                    .into(),
            ));
        }
        let cache = options.statement_cache;
        let opener = Opener {
            configs: resolved.configs,
            connector: resolved.connector,
            setup: Opener::setup(&options.session_setup, unnamed),
            statement_cache: keys.statement_cache.unwrap_or(cache),
            unnamed,
        };
        let wait = options.acquire_timeout;
        let session = pooling
            .session_port
            .filter(|_| unnamed)
            .map(|port| Pool::new(opener.on_port(port), 1, wait));
        let pool = Pool::new(opener, options.max_connections, options.acquire_timeout);
        drop(pool.lease().await.map_err(connection)?);
        Ok(Self {
            pool,
            session,
            transaction_mode: unnamed,
        })
    }

    /// Whether this backend runs behind a transaction-mode pooler.
    #[must_use]
    pub fn transaction_mode(&self) -> bool {
        self.transaction_mode
    }

    async fn open(
        &self,
        isolation: Option<IsolationLevel>,
        prelude: &str,
    ) -> Result<Box<dyn Transaction>, OrmError> {
        if let Some(level) = isolation {
            self.capabilities().require(Feature::Isolation(level))?;
        }
        let lease = self.begin_lease(isolation, prelude).await?;
        Ok(Box::new(Pinned::new(lease, Mode::Transaction)))
    }

    async fn begin_lease(
        &self,
        isolation: Option<IsolationLevel>,
        prelude: &str,
    ) -> Result<Lease, OrmError> {
        let mut lease = self.pool.lease().await?;
        let script = begin_script(isolation, self.transaction_mode, prelude);
        // Marked first: a script failing after `BEGIN` leaves the
        // transaction open, and the lease rolls it back when dropped.
        lease.in_transaction(true);
        lease.script(&script).await?;
        Ok(lease)
    }

    /// Keep UTC on the same server session as a statement run through a pooler.
    async fn query_lease(&self) -> Result<Lease, OrmError> {
        if self.transaction_mode {
            self.begin_lease(None, "").await
        } else {
            self.pool.lease().await
        }
    }

    async fn finish_query<T>(
        &self,
        mut lease: Lease,
        result: Result<T, OrmError>,
    ) -> Result<T, OrmError> {
        if !self.transaction_mode {
            return result;
        }
        let end = if result.is_ok() { "COMMIT" } else { "ROLLBACK" };
        let ended = lease.end_transaction(end).await;
        result.and_then(|value| ended.map(|()| value))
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
        let mut lease = self.query_lease().await?;
        let result = fetch(&mut lease, &compiled).await;
        self.finish_query(lease, result).await
    }

    async fn fetch_each(
        &self,
        plan: &QueryPlan,
        // Fed straight from the driver rows.
        sink: &mut dyn RowSink,
    ) -> Result<(), OrmError> {
        let compiled = compile(plan, &Postgres)?;
        let mut lease = self.query_lease().await?;
        let result = each(&mut lease, &compiled.sql, &compiled.params, sink).await;
        self.finish_query(lease, result).await
    }

    async fn execute(&self, plan: &WritePlan) -> Result<ExecResult, OrmError> {
        let compiled = compile_write(plan, &Postgres)?;
        let returning = !plan.returning().is_empty();
        let mut lease = self.query_lease().await?;
        let result = write(&mut lease, &compiled, returning).await;
        self.finish_query(lease, result).await
    }

    async fn fetch_raw(&self, sql: &str, params: Vec<Value>) -> Rows {
        let mut lease = self.query_lease().await?;
        let result = raw_fetch(&mut lease, sql, &params).await;
        self.finish_query(lease, result).await
    }

    async fn fetch_raw_each(
        &self,
        sql: &str,
        params: Vec<Value>,
        // Fed straight from the driver rows.
        sink: &mut dyn RowSink,
    ) -> Result<(), OrmError> {
        let mut lease = self.query_lease().await?;
        let result = each(&mut lease, sql, &params, sink).await;
        self.finish_query(lease, result).await
    }

    async fn execute_raw(&self, sql: &str, params: Vec<Value>) -> Count {
        // Raw commands can include utility statements that require autocommit.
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

    async fn schema_fingerprint(&self) -> Result<String, OrmError> {
        self.pool.lease().await?.schema_fingerprint().await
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
        self.open(isolation, "").await
    }

    async fn begin_with_script(
        &self,
        isolation: Option<IsolationLevel>,
        prelude: &str,
    ) -> Result<Box<dyn Transaction>, OrmError> {
        self.open(isolation, prelude).await
    }

    async fn begin_schema(&self, transactional: bool) -> Result<Box<dyn Transaction>, OrmError> {
        if transactional {
            return self.begin(None).await;
        }
        let pool = match (&self.session, self.transaction_mode) {
            (Some(session), _) => session,
            (None, false) => &self.pool,
            (None, true) => {
                let refused = BackendError::Connection(SESSION_NEEDED.into());
                return Err(refused.into());
            }
        };
        let mut lease = pool.lease().await?;
        // A session lock (`pg_advisory_lock`) must never reach another
        // caller: the connection is closed when this handle ends.
        lease.retire = true;
        Ok(Box::new(Pinned::new(lease, Mode::Held)))
    }
}

/// Why a schema connection cannot be held behind a transaction-mode
/// pooler without a session endpoint.
const SESSION_NEEDED: &str = "migrations hold a session lock, which a \
    transaction-mode pooler cannot keep: add `session_port=<port>` to \
    the URL (Supabase: 5432 on the pooler host) or migrate through the \
    direct connection";

/// The transaction prologue: `BEGIN` at `level`, the time zone when a
/// pooler drops session settings, then `prelude`.
///
/// Args:
///     level: Isolation override.
///     local_zone: Set the time zone for this transaction only.
///     prelude: Caller statements; may be empty.
///
/// Returns:
///     One script, sent in one round trip.
fn begin_script(
    level: Option<IsolationLevel>,
    local_zone: bool,
    prelude: &str,
) -> Cow<'static, str> {
    let begin = begin_sql(level);
    if !local_zone && prelude.is_empty() {
        return Cow::Borrowed(begin);
    }
    let mut script = String::from(begin);
    if local_zone {
        script.push_str("; SET LOCAL TIME ZONE 'UTC'");
    }
    if !prelude.is_empty() {
        script.push_str("; ");
        script.push_str(prelude);
    }
    Cow::Owned(script)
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
        lease.end_transaction(statement).await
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

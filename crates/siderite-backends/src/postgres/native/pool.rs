//! Connections for native PostgreSQL: a bounded pool of sessions, each with
//! its own prepared-statement cache, and the leases that hand them out.
//!
//! - Checkout is a semaphore permit plus a pop from a free list; a closed
//!   connection is dropped and replaced on checkout. Connections open
//!   lazily, up to the limit.
//! - A lease whose operation was cancelled mid-flight is retired: the
//!   session state (an open transaction, a half-read result) is unknown.
//! - A lease handed back inside a transaction rolls it back first, on a
//!   spawned task, so the connection returns clean.

use super::codec::{Param, types};
use super::error;
use super::tls::Connector;
use siderite_orm::{BackendError, OrmError, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_postgres::types::{ToSql, Type};
use tokio_postgres::{Client, Config, NoTls, Statement};

/// Statements run on every new connection, after the caller's.
const SESSION_SETUP: &str = "SET TIME ZONE 'UTC'";

/// How new connections are opened.
pub(super) struct Opener {
    pub(super) config: Config,
    pub(super) connector: Option<Connector>,
    pub(super) setup: String,
    pub(super) statement_cache: usize,
}

impl Opener {
    /// Open, configure and start one connection.
    async fn open(&self) -> Result<Session, OrmError> {
        let refused = |e: tokio_postgres::Error| {
            OrmError::from(BackendError::Connection(error::map(&e).to_string()))
        };
        let client = match &self.connector {
            Some(connector) => {
                let (client, connection) = self
                    .config
                    .connect(connector.clone())
                    .await
                    .map_err(refused)?;
                tokio::spawn(connection);
                client
            }
            None => {
                let (client, connection) = self.config.connect(NoTls).await.map_err(refused)?;
                tokio::spawn(connection);
                client
            }
        };
        client.batch_execute(&self.setup).await.map_err(refused)?;
        Ok(Session {
            client,
            statements: Statements::new(self.statement_cache),
            in_transaction: false,
        })
    }

    /// The setup script: the caller's statements, then the adapter's.
    pub(super) fn setup(extra: &[String]) -> String {
        let mut script = extra.join("; ");
        if !script.is_empty() {
            script.push_str("; ");
        }
        script.push_str(SESSION_SETUP);
        script
    }
}

/// A bounded set of connections.
pub(super) struct Pool {
    opener: Opener,
    idle: Mutex<Vec<Session>>,
    permits: Arc<Semaphore>,
    acquire_timeout: Duration,
}

impl Pool {
    /// A pool of up to `max` connections; none is open yet.
    pub(super) fn new(opener: Opener, max: usize, acquire_timeout: Duration) -> Arc<Self> {
        Arc::new(Self {
            opener,
            idle: Mutex::new(Vec::with_capacity(max)),
            permits: Arc::new(Semaphore::new(max)),
            acquire_timeout,
        })
    }

    /// A connection, waiting up to the acquire timeout for a free slot.
    ///
    /// # Errors
    /// A timeout, or a failure to open a new connection.
    pub(super) async fn lease(self: &Arc<Self>) -> Result<Lease, OrmError> {
        let waiting = Arc::clone(&self.permits).acquire_owned();
        let permit = tokio::time::timeout(self.acquire_timeout, waiting)
            .await
            .map_err(|_| {
                BackendError::Connection("timed out waiting for a PostgreSQL connection".into())
            })?
            .map_err(|_| BackendError::Connection("pool closed".into()))?;
        let reused =
            self.idle.lock().ok().and_then(|mut idle| {
                std::iter::from_fn(|| idle.pop()).find(|s| !s.client.is_closed())
            });
        let session = match reused {
            Some(session) => session,
            None => self.opener.open().await?,
        };
        Ok(Lease {
            session: Some(session),
            pool: Arc::clone(self),
            permit: Some(permit),
            retire: false,
        })
    }

    fn give_back(&self, session: Session) {
        if let Ok(mut idle) = self.idle.lock() {
            idle.push(session);
        }
    }
}

/// One connection and what it remembers.
pub(super) struct Session {
    client: Client,
    statements: Statements,
    pub(super) in_transaction: bool,
}

/// A checked-out connection; see the [module docs](self).
pub(super) struct Lease {
    session: Option<Session>,
    pool: Arc<Pool>,
    permit: Option<OwnedSemaphorePermit>,
    /// Close instead of returning: set while an operation is in flight,
    /// and for connections that held a session lock.
    pub(super) retire: bool,
}

impl Lease {
    fn session(&mut self) -> Result<&mut Session, OrmError> {
        self.session
            .as_mut()
            .ok_or_else(|| siderite_orm::QueryError::TransactionAborted.into())
    }

    /// Run `sql` and return its rows.
    pub(super) async fn fetch(
        &mut self,
        sql: &str,
        params: &[Value],
    ) -> Result<Vec<tokio_postgres::Row>, OrmError> {
        let finished = self.retire;
        self.retire = true;
        let rows = self.session()?.query(sql, params).await;
        self.retire = finished;
        rows
    }

    /// Run `sql` and return the number of rows it changed.
    pub(super) async fn execute(&mut self, sql: &str, params: &[Value]) -> Result<u64, OrmError> {
        let finished = self.retire;
        self.retire = true;
        let changed = self.session()?.execute(sql, params).await;
        self.retire = finished;
        changed
    }

    /// Run a parameterless script through the simple query protocol.
    pub(super) async fn script(&mut self, sql: &str) -> Result<(), OrmError> {
        let finished = self.retire;
        self.retire = true;
        let session = self.session()?;
        let done = session.client.batch_execute(sql).await;
        self.retire = finished;
        done.map_err(|e| error::orm(&e))
    }

    /// Describe `sql` for the SQL macros without running it.
    ///
    /// # Errors
    /// The server's error for invalid SQL.
    pub(super) async fn describe(
        &mut self,
        sql: &str,
    ) -> Result<siderite_orm::typed::Describe, OrmError> {
        let finished = self.retire;
        self.retire = true;
        let described = super::describe::describe(&self.session()?.client, sql).await;
        self.retire = finished;
        described
    }

    /// Mark the lease inside, or outside, an SQL transaction.
    pub(super) fn in_transaction(&mut self, open: bool) {
        if let Some(session) = &mut self.session {
            session.in_transaction = open;
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let Some(session) = self.session.take() else {
            return;
        };
        if self.retire || session.client.is_closed() {
            return;
        }
        if !session.in_transaction {
            self.pool.give_back(session);
            return;
        }
        // Roll back before the connection is reused; the permit stays held
        // until then, so the pool never exceeds its size.
        let (pool, permit) = (Arc::clone(&self.pool), self.permit.take());
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            drop(runtime.spawn(async move {
                let mut session = session;
                if session.client.batch_execute("ROLLBACK").await.is_ok() {
                    session.in_transaction = false;
                    pool.give_back(session);
                }
                drop(permit);
            }));
        }
    }
}

impl Session {
    async fn query(
        &mut self,
        sql: &str,
        params: &[Value],
    ) -> Result<Vec<tokio_postgres::Row>, OrmError> {
        let refs: Vec<Param<'_>> = params.iter().map(Param).collect();
        let args: Vec<&(dyn ToSql + Sync)> =
            refs.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
        let types = types(params);
        let statement = self.statement(sql, &types).await?;
        match self.client.query(&statement, &args).await {
            Err(e) if self.retry(&e) => {
                self.statements.forget(sql, &types);
                let statement = self.statement(sql, &types).await?;
                self.client
                    .query(&statement, &args)
                    .await
                    .map_err(|e| error::orm(&e))
            }
            done => done.map_err(|e| error::orm(&e)),
        }
    }

    async fn execute(&mut self, sql: &str, params: &[Value]) -> Result<u64, OrmError> {
        let refs: Vec<Param<'_>> = params.iter().map(Param).collect();
        let args: Vec<&(dyn ToSql + Sync)> =
            refs.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
        let types = types(params);
        let statement = self.statement(sql, &types).await?;
        match self.client.execute(&statement, &args).await {
            Err(e) if self.retry(&e) => {
                self.statements.forget(sql, &types);
                let statement = self.statement(sql, &types).await?;
                self.client
                    .execute(&statement, &args)
                    .await
                    .map_err(|e| error::orm(&e))
            }
            done => done.map_err(|e| error::orm(&e)),
        }
    }

    /// A stale cached statement is prepared again once, outside a
    /// transaction (inside one, the error has already aborted it).
    fn retry(&self, failure: &tokio_postgres::Error) -> bool {
        !self.in_transaction && error::stale_statement(failure)
    }

    /// The prepared statement for `sql` with parameter `types`, from the
    /// cache or prepared now.
    async fn statement(&mut self, sql: &str, types: &[Type]) -> Result<Statement, OrmError> {
        if let Some(statement) = self.statements.get(sql, types) {
            return Ok(statement);
        }
        let statement = self
            .client
            .prepare_typed(sql, types)
            .await
            .map_err(|e| error::orm(&e))?;
        self.statements.insert(sql, types, statement.clone());
        Ok(statement)
    }
}

/// A per-connection LRU cache of prepared statements, keyed by SQL text and
/// parameter types (a `NULL` and a typed value prepare differently).
struct Statements {
    capacity: usize,
    by_sql: HashMap<String, Vec<Cached>>,
    len: usize,
    clock: u64,
}

struct Cached {
    types: Vec<Type>,
    statement: Statement,
    used: u64,
}

impl Statements {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            by_sql: HashMap::with_capacity(capacity),
            len: 0,
            clock: 0,
        }
    }

    fn get(&mut self, sql: &str, types: &[Type]) -> Option<Statement> {
        self.clock += 1;
        let clock = self.clock;
        let entry = self
            .by_sql
            .get_mut(sql)?
            .iter_mut()
            .find(|cached| cached.types == types)?;
        entry.used = clock;
        Some(entry.statement.clone())
    }

    fn insert(&mut self, sql: &str, types: &[Type], statement: Statement) {
        if self.capacity == 0 {
            return;
        }
        if self.len >= self.capacity {
            self.evict();
        }
        self.clock += 1;
        let cached = Cached {
            types: types.to_vec(),
            statement,
            used: self.clock,
        };
        self.by_sql.entry(sql.to_owned()).or_default().push(cached);
        self.len += 1;
    }

    fn forget(&mut self, sql: &str, types: &[Type]) {
        if let Some(entries) = self.by_sql.get_mut(sql) {
            let before = entries.len();
            entries.retain(|cached| cached.types != types);
            self.len -= before - entries.len();
            if entries.is_empty() {
                self.by_sql.remove(sql);
            }
        }
    }

    /// Drop the least recently used statement (closing it on the server).
    fn evict(&mut self) {
        let oldest = self
            .by_sql
            .iter()
            .flat_map(|(sql, entries)| entries.iter().map(move |cached| (cached.used, sql)))
            .min_by_key(|(used, _)| *used)
            .map(|(used, sql)| (used, sql.clone()));
        if let Some((used, sql)) = oldest
            && let Some(entries) = self.by_sql.get_mut(&sql)
        {
            entries.retain(|cached| cached.used != used);
            self.len -= 1;
            if entries.is_empty() {
                self.by_sql.remove(&sql);
            }
        }
    }
}

//! The SQLx-based MySQL backend ([`MySqlBackend`]), feature `mysql`.

use crate::connection_init::ConnectionInit;
use crate::results::affected_result;
use crate::shared::{ConnSlot, TxSlot, map_error, sql_text, with_conn, with_tx};
use crate::sql::{MySql, compile, compile_write};
use async_trait::async_trait;
use siderite_orm::{
    Backend, BackendCapabilities, BackendError, ExecResult, Executor, IsolationLevel, OrmError,
    QueryPlan, QueryResult, Transaction, Value, WritePlan,
};
use sqlx::Executor as _;
use sqlx::mysql::{MySqlPool, MySqlPoolOptions, MySqlQueryResult};
use std::sync::Arc;

mod sqlx_io;

use super::metadata::TableCache;
use super::returning::{prepare, synthesize, synthesized_result, table_of, write_returning};
use super::{SESSION_SETUP, isolation_sql};
use sqlx_io::{execute_rows, fetch_rows, run};

/// MySQL adapter executing compiled plans on a connection pool.
#[derive(Debug, Clone)]
pub struct MySqlBackend {
    pool: MySqlPool,
    tables: Arc<TableCache>,
}

impl MySqlBackend {
    /// Connect to `url` (`mysql://user:pass@host/db`) with a pool of up to
    /// ten connections, each configured as described in the module docs.
    ///
    /// A connection is **not** checked when it is taken from the pool: SQLx's
    /// `test_before_acquire` costs a round trip per query. The price is that
    /// the first query on a connection the server has closed (a restart,
    /// `wait_timeout`) fails with a connection error instead of being retried
    /// on a fresh connection. To have connections checked, use
    /// [`connect_with`](Self::connect_with) with
    /// `MySqlPoolOptions::new().test_before_acquire(true)`.
    ///
    /// # Errors
    /// [`BackendError::Connection`] if the pool cannot be created.
    pub async fn connect(url: &str) -> Result<Self, BackendError> {
        let options = MySqlPoolOptions::new()
            .max_connections(10)
            .test_before_acquire(false);
        Self::connect_with(url, options).await
    }

    /// Connect with pool settings and mandatory adapter initialization.
    ///
    /// Replaces any after_connect callback already stored in options.
    /// SQLx does not expose that callback for chaining; pass custom setup to
    /// [`Self::connect_with_init`] instead. Other pool options are retained.
    ///
    /// Args:
    ///     url: Database URL.
    ///     options: Pool capacity, timeouts and checkout policy.
    ///
    /// Returns:
    ///     Adapter whose fresh sessions receive mandatory initialization.
    ///
    /// # Errors
    /// Connection or initialization failure within the acquire deadline.
    pub async fn connect_with(url: &str, options: MySqlPoolOptions) -> Result<Self, BackendError> {
        let init: ConnectionInit<sqlx::MySql> =
            std::sync::Arc::new(|_, _| Box::pin(async { Ok(()) }));
        Self::connect_with_init(url, options, init).await
    }

    /// Compose explicit custom setup with mandatory session settings.
    ///
    /// Args:
    ///     url: Database URL.
    ///     options: Pool settings; its stored after_connect is replaced.
    ///     init: Custom hook run first on every new/reconnected session.
    ///
    /// Returns:
    ///     Adapter after custom setup and required settings succeed.
    ///
    /// # Errors
    /// Connection or initialization failure within the acquire deadline.
    pub async fn connect_with_init(
        url: &str,
        options: MySqlPoolOptions,
        init: ConnectionInit<sqlx::MySql>,
    ) -> Result<Self, BackendError> {
        let pool = options
            .after_connect(move |conn, meta| {
                let init = init.clone();
                Box::pin(async move {
                    init(conn, meta).await?;
                    for statement in SESSION_SETUP {
                        conn.execute(statement).await?;
                    }
                    Ok(())
                })
            })
            .connect(url)
            .await
            .map_err(|e| BackendError::Connection(e.to_string()))?;
        Ok(Self::from_pool(pool))
    }

    /// Wrap an existing pool. Its connections should use the session setup
    /// described in the module docs.
    pub fn from_pool(pool: MySqlPool) -> Self {
        Self {
            pool,
            tables: Arc::default(),
        }
    }
}

#[async_trait]
impl Executor for MySqlBackend {
    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities::mysql()
    }

    async fn fetch(&self, plan: &QueryPlan) -> Result<QueryResult, OrmError> {
        let compiled = compile(plan, &MySql)?;
        fetch_rows(&self.pool, sql_text(compiled.sql), compiled.params).await
    }

    async fn execute(&self, plan: &WritePlan) -> Result<ExecResult, OrmError> {
        if plan.returning().is_empty() {
            let compiled = compile_write(plan, &MySql)?;
            let affected =
                execute_rows(&self.pool, sql_text(compiled.sql), compiled.params).await?;
            return Ok(affected_result(affected));
        }
        let prepared = prepare(plan)?;
        let info = self.tables.table(&mut &self.pool, table_of(plan)).await?;
        if let WritePlan::Insert(p) = plan
            && let Some(row) = synthesize(&info, p)
        {
            // One statement and nothing to read back: no transaction needed.
            let write = prepared.write;
            let done = run(&self.pool, sql_text(write.sql), write.params).await?;
            return synthesized_result(&info, row, &done);
        }
        // A write that is read back runs in a transaction even for a single
        // row: the write's row lock is held until the read-back, so a
        // concurrent update or delete cannot change or remove the row in
        // between.
        let mut tx = self.pool.begin().await.map_err(db_error)?;
        let result = write_returning(&mut *tx, &info, plan, prepared).await?;
        tx.commit().await.map_err(db_error)?;
        Ok(result)
    }

    async fn fetch_raw(&self, sql: &str, params: Vec<Value>) -> Result<QueryResult, OrmError> {
        fetch_rows(&self.pool, sql_text(sql), params).await
    }

    async fn execute_raw(&self, sql: &str, params: Vec<Value>) -> Result<u64, OrmError> {
        execute_rows(&self.pool, sql_text(sql), params).await
    }

    async fn execute_script(&self, sql: &str) -> Result<(), OrmError> {
        let done = sqlx::Executor::execute(&self.pool, sql_text(sql)).await;
        // The script may have changed keys or dropped tables.
        self.tables.clear();
        script_result(done)
    }
}

#[async_trait]
impl Backend for MySqlBackend {
    fn read_parameter_count(&self, plan: &QueryPlan) -> Result<Option<usize>, OrmError> {
        Ok(Some(compile(plan, &MySql)?.params.len()))
    }

    async fn begin(
        &self,
        isolation: Option<IsolationLevel>,
    ) -> Result<Box<dyn Transaction>, OrmError> {
        let tx = match isolation {
            None => self.pool.begin().await,
            Some(level) => {
                self.capabilities()
                    .require(siderite_orm::Feature::Isolation(level))?;
                // `SET TRANSACTION` applies to the next transaction only and
                // is an error once one has started, so it must come first.
                self.pool.begin_with(isolation_sql(level).1).await
            }
        }
        .map_err(db_error)?;
        Ok(Box::new(MySqlTransaction {
            slot: TxSlot::new(tx),
            tables: Arc::clone(&self.tables),
        }))
    }

    async fn begin_schema(&self, transactional: bool) -> Result<Box<dyn Transaction>, OrmError> {
        if transactional {
            return self.begin(None).await;
        }
        let conn = self.pool.acquire().await.map_err(db_error)?;
        Ok(Box::new(MySqlHeld {
            slot: ConnSlot::new(conn),
            tables: Arc::clone(&self.tables),
        }))
    }
}

/// An open MySQL transaction. Dropped without commit, it rolls back.
struct MySqlTransaction {
    slot: TxSlot<sqlx::MySql>,
    tables: Arc<TableCache>,
}

#[async_trait]
impl Executor for MySqlTransaction {
    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities::mysql()
    }

    async fn fetch(&self, plan: &QueryPlan) -> Result<QueryResult, OrmError> {
        let compiled = compile(plan, &MySql)?;
        with_tx!(self.slot, conn => fetch_rows(conn, sql_text(compiled.sql), compiled.params).await)
    }

    async fn execute(&self, plan: &WritePlan) -> Result<ExecResult, OrmError> {
        if plan.returning().is_empty() {
            let compiled = compile_write(plan, &MySql)?;
            let affected = with_tx!(self.slot, conn => execute_rows(conn, sql_text(compiled.sql), compiled.params).await)?;
            return Ok(affected_result(affected));
        }
        let prepared = prepare(plan)?;
        with_tx!(self.slot, conn => {
            let info = self.tables.table(&mut *conn, table_of(plan)).await?;
            write_returning(conn, &info, plan, prepared).await
        })
    }

    async fn fetch_raw(&self, sql: &str, params: Vec<Value>) -> Result<QueryResult, OrmError> {
        with_tx!(self.slot, conn => fetch_rows(conn, sql_text(sql), params).await)
    }

    async fn execute_raw(&self, sql: &str, params: Vec<Value>) -> Result<u64, OrmError> {
        with_tx!(self.slot, conn => execute_rows(conn, sql_text(sql), params).await)
    }

    async fn execute_script(&self, sql: &str) -> Result<(), OrmError> {
        let result = with_tx!(self.slot, conn => script_result(sqlx::Executor::execute(conn, sql_text(sql)).await));
        self.tables.clear();
        result
    }
}

#[async_trait]
impl Transaction for MySqlTransaction {
    async fn commit(&self) -> Result<(), OrmError> {
        self.slot.commit().await
    }

    async fn rollback(&self) -> Result<(), OrmError> {
        self.slot.rollback().await
    }
}

/// Pooled connection held for a migration lock (no SQL transaction).
///
/// Like the Postgres held connection, commit and rollback close the
/// connection instead of returning it to the pool so an unreleased
/// `GET_LOCK` is never handed to another caller.
struct MySqlHeld {
    slot: ConnSlot<sqlx::MySql>,
    tables: Arc<TableCache>,
}

#[async_trait]
impl Executor for MySqlHeld {
    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities::mysql()
    }

    async fn fetch(&self, plan: &QueryPlan) -> Result<QueryResult, OrmError> {
        let compiled = compile(plan, &MySql)?;
        with_conn!(self.slot, conn => fetch_rows(conn, sql_text(compiled.sql), compiled.params).await)
    }

    async fn execute(&self, plan: &WritePlan) -> Result<ExecResult, OrmError> {
        if plan.returning().is_empty() {
            let compiled = compile_write(plan, &MySql)?;
            let affected = with_conn!(self.slot, conn => execute_rows(conn, sql_text(compiled.sql), compiled.params).await)?;
            return Ok(affected_result(affected));
        }
        let prepared = prepare(plan)?;
        with_conn!(self.slot, conn => {
            let info = self.tables.table(&mut *conn, table_of(plan)).await?;
            write_returning(conn, &info, plan, prepared).await
        })
    }

    async fn fetch_raw(&self, sql: &str, params: Vec<Value>) -> Result<QueryResult, OrmError> {
        with_conn!(self.slot, conn => fetch_rows(conn, sql_text(sql), params).await)
    }

    async fn execute_raw(&self, sql: &str, params: Vec<Value>) -> Result<u64, OrmError> {
        with_conn!(self.slot, conn => execute_rows(conn, sql_text(sql), params).await)
    }

    async fn execute_script(&self, sql: &str) -> Result<(), OrmError> {
        let result = with_conn!(self.slot, conn => script_result(sqlx::Executor::execute(conn, sql_text(sql)).await));
        self.tables.clear();
        result
    }
}

#[async_trait]
impl Transaction for MySqlHeld {
    async fn commit(&self) -> Result<(), OrmError> {
        let mut conn = self.slot.take().await?;
        conn.close_on_drop();
        drop(conn);
        Ok(())
    }

    async fn rollback(&self) -> Result<(), OrmError> {
        let mut conn = self.slot.take().await?;
        conn.close_on_drop();
        drop(conn);
        Ok(())
    }
}

fn db_error(e: sqlx::Error) -> OrmError {
    map_error(e).into()
}

fn script_result(done: Result<MySqlQueryResult, sqlx::Error>) -> Result<(), OrmError> {
    done.map(|_| ()).map_err(db_error)
}

// ---- RETURNING emulation ----------------------------------------------------

//! Backend wrapper that rewrites raw SQL and forwards everything else.
//!
//! Plans compile their own placeholders and the `*_native` methods carry
//! SQL the typed macros compiled for this dialect, so neither is scanned.
//! Scripts have no parameters. Transactions opened here rewrite raw SQL
//! too.

use super::rewrite::rewrite;
use async_trait::async_trait;
use siderite_orm::Backend;
use siderite_orm::BackendCapabilities;
use siderite_orm::BackendKind;
use siderite_orm::ExecResult;
use siderite_orm::Executor;
use siderite_orm::IsolationLevel;
use siderite_orm::OrmError;
use siderite_orm::QueryPlan;
use siderite_orm::QueryResult;
use siderite_orm::RowSink;
use siderite_orm::Transaction;
use siderite_orm::Value;
use siderite_orm::WritePlan;
use std::ops::Deref;
use std::sync::Arc;

type Binds = Vec<Value>;
type Sink<'a> = &'a mut dyn RowSink;
type Count = Result<u64, OrmError>;
type Rows = Result<QueryResult, OrmError>;
type Res = Result<(), OrmError>;
type Written = Result<ExecResult, OrmError>;
type PlanCount = Result<Option<usize>, OrmError>;
type Scope = Result<Box<dyn Transaction>, OrmError>;
type Level = Option<IsolationLevel>;

/// Wrap `inner` so its raw SQL uses the connected dialect's placeholders.
pub(super) fn wrap(inner: Arc<dyn Backend>) -> Arc<dyn Backend> {
    let kind = inner.capabilities().kind;
    Arc::new(Rewriting { inner, kind })
}

/// A pool (`Arc<dyn Backend>`) or transaction (`Box<dyn Transaction>`)
/// whose raw SQL is rewritten for `kind`.
struct Rewriting<P> {
    inner: P,
    kind: BackendKind,
}

impl<P> Rewriting<P> {
    fn scope(&self, inner: Box<dyn Transaction>) -> Box<dyn Transaction> {
        Box::new(Rewriting {
            inner,
            kind: self.kind,
        })
    }
}

#[async_trait]
impl<P> Executor for Rewriting<P>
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

    async fn fetch_each(&self, plan: &QueryPlan, sink: Sink<'_>) -> Res {
        self.inner.fetch_each(plan, sink).await
    }

    async fn execute(&self, plan: &WritePlan) -> Written {
        self.inner.execute(plan).await
    }

    async fn fetch_raw(&self, sql: &str, params: Binds) -> Rows {
        let raw = rewrite(self.kind, sql, params)?;
        self.inner.fetch_raw(&raw.sql, raw.params).await
    }

    async fn fetch_raw_each(
        &self,
        sql: &str,
        params: Binds,
        // Receives every row.
        sink: Sink<'_>,
    ) -> Res {
        let raw = rewrite(self.kind, sql, params)?;
        let inner = &*self.inner;
        inner.fetch_raw_each(&raw.sql, raw.params, sink).await
    }

    async fn execute_raw(&self, sql: &str, params: Binds) -> Count {
        let raw = rewrite(self.kind, sql, params)?;
        self.inner.execute_raw(&raw.sql, raw.params).await
    }

    async fn fetch_native(&self, sql: &str, params: Binds) -> Rows {
        self.inner.fetch_native(sql, params).await
    }

    async fn fetch_native_each(
        &self,
        sql: &str,
        params: Binds,
        // Receives every row.
        sink: Sink<'_>,
    ) -> Res {
        self.inner.fetch_native_each(sql, params, sink).await
    }

    async fn execute_native(&self, sql: &str, params: Binds) -> Count {
        self.inner.execute_native(sql, params).await
    }

    async fn execute_script(&self, sql: &str) -> Res {
        self.inner.execute_script(sql).await
    }
}

#[async_trait]
impl Backend for Rewriting<Arc<dyn Backend>> {
    fn read_parameter_count(&self, plan: &QueryPlan) -> PlanCount {
        self.inner.read_parameter_count(plan)
    }

    async fn begin(&self, isolation: Option<IsolationLevel>) -> Scope {
        let inner = self.inner.begin(isolation).await?;
        Ok(self.scope(inner))
    }

    async fn begin_with_script(&self, iso: Level, prelude: &str) -> Scope {
        let inner = self.inner.begin_with_script(iso, prelude);
        Ok(self.scope(inner.await?))
    }

    async fn begin_schema(&self, transactional: bool) -> Scope {
        let inner = self.inner.begin_schema(transactional).await?;
        Ok(self.scope(inner))
    }
}

#[async_trait]
impl Transaction for Rewriting<Box<dyn Transaction>> {
    async fn commit(&self) -> Res {
        self.inner.commit().await
    }

    async fn rollback(&self) -> Res {
        self.inner.rollback().await
    }
}

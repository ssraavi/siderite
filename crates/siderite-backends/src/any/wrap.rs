//! Backend wrapper that rewrites raw SQL and forwards everything else.
//!
//! [`fetch`](Executor::fetch) and [`execute`](Executor::execute) compile
//! their own placeholders, so they are not scanned. Scripts have no
//! parameters. Transactions opened here rewrite raw SQL too.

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
use std::sync::Arc;

type Count = Result<u64, OrmError>;
type Rows = Result<QueryResult, OrmError>;
type Res = Result<(), OrmError>;
type PlanCount = Result<Option<usize>, OrmError>;
type Scope = Result<Box<dyn Transaction>, OrmError>;

/// Wrap `inner` so its raw SQL uses the connected dialect's placeholders.
pub(super) fn wrap(inner: Arc<dyn Backend>) -> Arc<dyn Backend> {
    let kind = inner.capabilities().kind;
    Arc::new(RewritingBackend { inner, kind })
}

struct RewritingBackend {
    inner: Arc<dyn Backend>,
    kind: BackendKind,
}

struct RewritingTx {
    inner: Box<dyn Transaction>,
    kind: BackendKind,
}

async fn raw_fetch(
    kind: BackendKind,
    executor: &dyn Executor,
    sql: &str,
    params: Vec<Value>,
) -> Result<QueryResult, OrmError> {
    let raw = rewrite(kind, sql, params)?;
    executor.fetch_raw(&raw.sql, raw.params).await
}

async fn raw_each(
    kind: BackendKind,
    executor: &dyn Executor,
    sql: &str,
    params: Vec<Value>,
    sink: &mut dyn RowSink,
) -> Result<(), OrmError> {
    let raw = rewrite(kind, sql, params)?;
    executor.fetch_raw_each(&raw.sql, raw.params, sink).await
}

async fn raw_exec(
    kind: BackendKind,
    executor: &dyn Executor,
    sql: &str,
    params: Vec<Value>,
) -> Count {
    let raw = rewrite(kind, sql, params)?;
    executor.execute_raw(&raw.sql, raw.params).await
}

#[async_trait]
impl Executor for RewritingBackend {
    fn capabilities(&self) -> BackendCapabilities {
        self.inner.capabilities()
    }

    async fn fetch(&self, plan: &QueryPlan) -> Rows {
        self.inner.fetch(plan).await
    }

    #[rustfmt::skip]
    async fn fetch_each(
        &self,
        plan: &QueryPlan,
        sink: &mut dyn RowSink,
    ) -> Res {
        self.inner.fetch_each(plan, sink).await
    }

    async fn execute(&self, plan: &WritePlan) -> Result<ExecResult, OrmError> {
        self.inner.execute(plan).await
    }

    async fn fetch_raw(&self, sql: &str, params: Vec<Value>) -> Rows {
        raw_fetch(self.kind, self.inner.as_ref(), sql, params).await
    }

    #[rustfmt::skip]
    async fn fetch_raw_each(
        &self,
        sql: &str,
        params: Vec<Value>,
        sink: &mut dyn RowSink,
    ) -> Res {
        raw_each(self.kind, self.inner.as_ref(), sql, params, sink).await
    }

    async fn execute_raw(&self, sql: &str, params: Vec<Value>) -> Count {
        raw_exec(self.kind, self.inner.as_ref(), sql, params).await
    }

    async fn execute_script(&self, sql: &str) -> Res {
        self.inner.execute_script(sql).await
    }
}

#[async_trait]
impl Backend for RewritingBackend {
    fn read_parameter_count(&self, plan: &QueryPlan) -> PlanCount {
        self.inner.read_parameter_count(plan)
    }

    async fn begin(&self, isolation: Option<IsolationLevel>) -> Scope {
        let inner = self.inner.begin(isolation).await?;
        Ok(Box::new(RewritingTx {
            inner,
            kind: self.kind,
        }))
    }

    async fn begin_schema(&self, transactional: bool) -> Scope {
        let inner = self.inner.begin_schema(transactional).await?;
        Ok(Box::new(RewritingTx {
            inner,
            kind: self.kind,
        }))
    }
}

#[async_trait]
impl Executor for RewritingTx {
    fn capabilities(&self) -> BackendCapabilities {
        self.inner.capabilities()
    }

    async fn fetch(&self, plan: &QueryPlan) -> Rows {
        self.inner.fetch(plan).await
    }

    #[rustfmt::skip]
    async fn fetch_each(
        &self,
        plan: &QueryPlan,
        sink: &mut dyn RowSink,
    ) -> Res {
        self.inner.fetch_each(plan, sink).await
    }

    async fn execute(&self, plan: &WritePlan) -> Result<ExecResult, OrmError> {
        self.inner.execute(plan).await
    }

    async fn fetch_raw(&self, sql: &str, params: Vec<Value>) -> Rows {
        raw_fetch(self.kind, self.inner.as_ref(), sql, params).await
    }

    #[rustfmt::skip]
    async fn fetch_raw_each(
        &self,
        sql: &str,
        params: Vec<Value>,
        sink: &mut dyn RowSink,
    ) -> Res {
        raw_each(self.kind, self.inner.as_ref(), sql, params, sink).await
    }

    async fn execute_raw(&self, sql: &str, params: Vec<Value>) -> Count {
        raw_exec(self.kind, self.inner.as_ref(), sql, params).await
    }

    async fn execute_script(&self, sql: &str) -> Res {
        self.inner.execute_script(sql).await
    }
}

#[async_trait]
impl Transaction for RewritingTx {
    async fn commit(&self) -> Result<(), OrmError> {
        self.inner.commit().await
    }

    async fn rollback(&self) -> Result<(), OrmError> {
        self.inner.rollback().await
    }
}

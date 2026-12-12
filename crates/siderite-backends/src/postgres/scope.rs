//! Per-transaction settings for PostgreSQL: a role, `request.jwt.claims`
//! for Supabase row-level security, or any setting such as
//! `search_path`.
//!
//! A [`Scope`] is a list of `set_config(name, value, true)` calls. Its
//! values last until the transaction ends, so they never reach another
//! request through a pooled connection, and they work behind a
//! transaction-mode pooler (Supabase's port 6543), where session `SET`s
//! do not.
//!
//! [`scoped`] wraps a [`Db`]: every transaction it opens starts with the
//! scope, in the same round trip as `BEGIN` on the native backend. A
//! statement run outside a transaction gets one of its own (`BEGIN`,
//! the statement, `COMMIT`). Inside a transaction you already hold, run
//! [`Scope::apply`] instead.
//!
//! ```ignore
//! use siderite_backends::postgres::scope::{Scope, scoped};
//!
//! // Claims of a verified Supabase access token.
//! let db = scoped(&db, Scope::supabase(&claims))?;
//! let mine = Todo::objects(&db).all().await?; // RLS applies
//! ```

use async_trait::async_trait;
use serde_json::Value as Json;
use siderite_orm::{Backend, BackendCapabilities, BackendKind, Db};
use siderite_orm::{ExecResult, Executor, IsolationLevel, OrmError};
use siderite_orm::{QueryError, QueryPlan, QueryResult, RowSink};
use siderite_orm::{Transaction, Value, WritePlan};
use std::sync::Arc;

/// The role Supabase gives requests without a `role` claim.
const ANON: &str = "anon";

/// Settings applied at the start of each transaction; see the
/// [module docs](self).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scope {
    /// `SELECT set_config(...), ...`, or empty.
    prelude: String,
    /// A name or value held a NUL byte, which PostgreSQL text cannot.
    invalid: bool,
}

impl Scope {
    /// An empty scope.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Supabase's request scope: the `role` claim (`anon` when absent) as
    /// the role, and the claims as `request.jwt.claims`, which
    /// `auth.uid()`, `auth.jwt()` and `auth.role()` read.
    ///
    /// Verify the token before trusting its claims.
    ///
    /// Args:
    ///     claims: The decoded JWT payload.
    ///
    /// Returns:
    ///     The scope.
    #[must_use]
    pub fn supabase(claims: &Json) -> Self {
        let role = claims.get("role").and_then(Json::as_str).unwrap_or(ANON);
        Self::new().role(role).jwt_claims(claims)
    }

    /// Switch to `role` (`SET LOCAL ROLE`). The connecting user must be a
    /// member of it.
    ///
    /// Args:
    ///     role: Role name, as written (not quoted).
    ///
    /// Returns:
    ///     The scope.
    #[must_use]
    pub fn role(self, role: &str) -> Self {
        self.setting("role", role)
    }

    /// Set `request.jwt.claims` to `claims` as JSON text.
    ///
    /// Args:
    ///     claims: The decoded JWT payload.
    ///
    /// Returns:
    ///     The scope.
    #[must_use]
    pub fn jwt_claims(self, claims: &Json) -> Self {
        self.setting("request.jwt.claims", &claims.to_string())
    }

    /// Set the run-time setting `name` to `value`, as `set_config(name,
    /// value, true)`: for example `search_path` or an application key
    /// such as `app.tenant_id`.
    ///
    /// Args:
    ///     name: Setting name.
    ///     value: Its value as text.
    ///
    /// Returns:
    ///     The scope.
    #[must_use]
    pub fn setting(mut self, name: &str, value: &str) -> Self {
        self.invalid |= name.contains('\0') || value.contains('\0');
        let call = if self.prelude.is_empty() {
            "SELECT set_config("
        } else {
            ", set_config("
        };
        self.prelude.push_str(call);
        push_literal(&mut self.prelude, name);
        self.prelude.push_str(", ");
        push_literal(&mut self.prelude, value);
        self.prelude.push_str(", true)");
        self
    }

    /// The script that applies the scope; empty for an empty scope.
    #[must_use]
    pub fn prelude(&self) -> &str {
        &self.prelude
    }

    /// Apply the scope to a transaction you already hold.
    ///
    /// Args:
    ///     tx: A transaction handle on PostgreSQL.
    ///
    /// # Errors
    /// [`QueryError::InvalidPlan`] outside a transaction, on another
    /// database or for a NUL byte; otherwise the server's error.
    pub async fn apply(&self, tx: &Db) -> Result<(), OrmError> {
        self.check(tx)?;
        if !tx.in_transaction() {
            return Err(invalid("Scope::apply needs a transaction handle"));
        }
        if self.prelude.is_empty() {
            return Ok(());
        }
        tx.execute_script(&self.prelude).await
    }

    fn check(&self, db: &Db) -> Result<(), OrmError> {
        if db.capabilities().kind != BackendKind::Postgres {
            return Err(invalid("a Scope needs a PostgreSQL database"));
        }
        if self.invalid {
            return Err(invalid("a Scope setting holds a NUL byte"));
        }
        Ok(())
    }
}

/// Append `text` as an escape string literal (`E'...'`), which reads the
/// same whatever `standard_conforming_strings` is.
fn push_literal(out: &mut String, text: &str) {
    out.push_str("E'");
    for ch in text.chars() {
        match ch {
            '\'' => out.push_str("''"),
            '\\' => out.push_str("\\\\"),
            '\0' => {}
            other => out.push(other),
        }
    }
    out.push('\'');
}

fn invalid(reason: &str) -> OrmError {
    QueryError::InvalidPlan(reason.into()).into()
}

/// A [`Db`] whose every transaction starts with `scope`.
///
/// Args:
///     db: A PostgreSQL database; its pool is shared, not copied.
///     scope: The settings.
///
/// Returns:
///     The scoped handle, with `db`'s signals.
///
/// # Errors
/// [`QueryError::InvalidPlan`] for a transaction handle (use
/// [`Scope::apply`]), another database, or a NUL byte.
pub fn scoped(db: &Db, scope: Scope) -> Result<Db, OrmError> {
    scope.check(db)?;
    if db.is_scoped() {
        return Err(invalid(
            "scoped() wraps a pool handle; inside a transaction use \
             Scope::apply",
        ));
    }
    let backend = Scoped {
        inner: db.backend(),
        prelude: scope.prelude.into(),
    };
    Ok(Db::from_arc(Arc::new(backend)).with_signals(db.signals().clone()))
}

/// The pool behind [`scoped`].
struct Scoped {
    inner: Arc<dyn Backend>,
    prelude: Arc<str>,
}

impl Scoped {
    async fn open(&self) -> Tx {
        self.inner.begin_with_script(None, &self.prelude).await
    }
}

/// Commit after success, roll back after failure.
async fn finish<T>(tx: Box<dyn Transaction>, result: Out<T>) -> Out<T> {
    match result {
        Ok(value) => tx.commit().await.map(|()| value),
        Err(error) => {
            // The statement's error is the one to report.
            drop(tx.rollback().await);
            Err(error)
        }
    }
}

/// Run `$body` with `$tx` bound to a new scoped transaction.
macro_rules! in_scope {
    ($self:ident, $tx:ident => $body:expr) => {{
        let $tx = $self.open().await?;
        let result = $body;
        finish($tx, result).await
    }};
}

type Binds = Vec<Value>;
type Out<T> = Result<T, OrmError>;
type Counted = Result<Option<usize>, OrmError>;
type Res = Result<(), OrmError>;
type Rows = Result<QueryResult, OrmError>;
type Count = Result<u64, OrmError>;
type Sink<'a> = &'a mut dyn RowSink;
type Tx = Result<Box<dyn Transaction>, OrmError>;
type Level = Option<IsolationLevel>;
type Written = Result<ExecResult, OrmError>;

#[async_trait]
impl Executor for Scoped {
    fn capabilities(&self) -> BackendCapabilities {
        self.inner.capabilities()
    }

    async fn fetch(&self, plan: &QueryPlan) -> Rows {
        in_scope!(self, tx => tx.fetch(plan).await)
    }

    async fn fetch_each(&self, plan: &QueryPlan, sink: Sink<'_>) -> Res {
        in_scope!(self, tx => tx.fetch_each(plan, sink).await)
    }

    async fn execute(&self, plan: &WritePlan) -> Written {
        in_scope!(self, tx => tx.execute(plan).await)
    }

    async fn fetch_raw(&self, sql: &str, params: Binds) -> Rows {
        in_scope!(self, tx => tx.fetch_raw(sql, params).await)
    }

    async fn fetch_raw_each(&self, sql: &str, p: Binds, s: Sink<'_>) -> Res {
        in_scope!(self, tx => tx.fetch_raw_each(sql, p, s).await)
    }

    async fn execute_raw(&self, sql: &str, params: Binds) -> Count {
        in_scope!(self, tx => tx.execute_raw(sql, params).await)
    }

    async fn fetch_native(&self, sql: &str, params: Binds) -> Rows {
        in_scope!(self, tx => tx.fetch_native(sql, params).await)
    }

    async fn fetch_native_each(&self, q: &str, p: Binds, s: Sink<'_>) -> Res {
        in_scope!(self, tx => tx.fetch_native_each(q, p, s).await)
    }

    async fn execute_native(&self, sql: &str, params: Binds) -> Count {
        in_scope!(self, tx => tx.execute_native(sql, params).await)
    }

    async fn execute_script(&self, sql: &str) -> Res {
        in_scope!(self, tx => tx.execute_script(sql).await)
    }
}

#[async_trait]
impl Backend for Scoped {
    fn read_parameter_count(&self, plan: &QueryPlan) -> Counted {
        self.inner.read_parameter_count(plan)
    }

    async fn begin(&self, isolation: Level) -> Tx {
        self.inner.begin_with_script(isolation, &self.prelude).await
    }

    async fn begin_with_script(&self, isolation: Level, prelude: &str) -> Tx {
        if prelude.is_empty() {
            return self.begin(isolation).await;
        }
        let both = format!("{}; {prelude}", self.prelude);
        let both = both.trim_start_matches("; ");
        self.inner.begin_with_script(isolation, both).await
    }

    /// Schema connections are not scoped: migrations run as the
    /// connecting user.
    async fn begin_schema(&self, transactional: bool) -> Tx {
        self.inner.begin_schema(transactional).await
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use serde_json::json;

    #[test]
    fn settings_become_one_select() {
        let scope = Scope::new().role("authenticated").setting("app.x", "1");
        assert_eq!(
            scope.prelude(),
            "SELECT set_config(E'role', E'authenticated', true), \
             set_config(E'app.x', E'1', true)"
        );
        assert_eq!(Scope::new().prelude(), "");
    }

    #[test]
    fn values_are_escaped() {
        let scope = Scope::new().setting("a", r"it's \ok");
        assert_eq!(
            scope.prelude(),
            r"SELECT set_config(E'a', E'it''s \\ok', true)"
        );
        assert!(Scope::new().setting("a", "x\0y").invalid);
    }

    #[test]
    fn supabase_scope_uses_the_role_claim() {
        let claims = json!({"sub": "u1", "role": "authenticated"});
        let scope = Scope::supabase(&claims);
        let text = scope.prelude();
        assert!(text.contains("E'role', E'authenticated'"), "{text}");
        assert!(text.contains("E'request.jwt.claims', E'{"), "{text}");
        let anon = Scope::supabase(&json!({}));
        assert!(anon.prelude().contains("E'role', E'anon'"));
    }
}

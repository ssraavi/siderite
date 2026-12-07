//! Apply and reverse migrations against a [`siderite_orm::Db`].

use crate::error::MigrationError;
use crate::loader::{MigrationGraph, is_applied};
use crate::migration::Migration;
use crate::operation::Operation;
use crate::registry::MigrationRegistry;
use crate::schema_editor;
use crate::state::ProjectState;
use siderite_orm::{BackendKind, Db, TransactionSupport, Value};
use std::collections::HashSet;
use std::future::Future;

type Res<T> = Result<T, MigrationError>;

mod failure;
mod history;
mod planning;
#[cfg(feature = "mongodb")]
use planning::reverse_operations;
use planning::state_before_migration;

mod sqlite;
use sqlite::{
    load_sqlite_rebuild_extras, reject_lossy_sqlite_cast, reject_not_null_violations,
    restore_sqlite_rebuild_extras,
};
mod operations;
use operations::{apply_ops_in_order, unapply_ops_in_order};
mod progress;
use progress::{
    PROGRESS_APPLY, PROGRESS_UNAPPLY, Progress, clear_progress, load_progress,
    reset_progress_direction, save_progress,
};
mod catalog;
mod intents;
#[cfg(feature = "mongodb")]
mod mongodb;
pub use intents::MigrationIntent;
mod recovery;
pub use recovery::{RecoveryEntry, RecoveryReport};
mod holder;
pub use holder::LockHolder;
mod locks;
use locks::release_migrate_lock;

#[cfg(test)]
mod intent_tests;
#[cfg(test)]
#[path = "../tests/common/backend.rs"]
mod test_backend;
#[cfg(test)]
mod tests;

/// History table written by the migrator.
pub const HISTORY_TABLE: &str = "siderite_migrations";

/// Outcome of [`Migrator::migrate`] or [`Migrator::rollback`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Report {
    /// Migration ids that would be (or were) applied / unapplied, in order.
    pub planned: Vec<String>,
    /// Generated SQL or MongoDB Extended JSON commands, including history
    /// creation.
    pub sql: Vec<String>,
    /// Ids actually written to (or deleted from) the history table.
    pub applied: Vec<String>,
    /// When true, no statement was executed.
    pub dry_run: bool,
}

/// Applies JSON migrations through [`Db`].
pub struct Migrator<'a> {
    db: &'a Db,
    graph: &'a MigrationGraph,
    registry: MigrationRegistry,
    lock_timeout: std::time::Duration,
}

impl<'a> Migrator<'a> {
    /// Plan and execute using `graph`.
    pub fn new(db: &'a Db, graph: &'a MigrationGraph) -> Self {
        Self {
            db,
            graph,
            registry: MigrationRegistry::new(),
            lock_timeout: std::time::Duration::from_secs(30),
        }
    }

    /// Register `RunRust` functions used by the planned migrations.
    #[must_use]
    pub fn with_registry(mut self, registry: MigrationRegistry) -> Self {
        self.registry = registry;
        self
    }

    /// Set the advisory lock acquisition deadline (default: 30 seconds).
    ///
    /// Args:
    ///     timeout: Positive, representable PostgreSQL/MySQL lock wait.
    ///
    /// Returns:
    ///     This migrator with the new acquisition policy.
    ///
    /// Pool acquisition and SQLite BEGIN use backend deadlines. This limit
    /// does not bound migration execution after the lock is held.
    ///
    /// # Errors
    /// Zero or a duration that overflows the runtime clock.
    pub fn with_lock_timeout(mut self, timeout: std::time::Duration) -> Res<Self> {
        if timeout.is_zero() || tokio::time::Instant::now().checked_add(timeout).is_none() {
            return Err(MigrationError::usage("invalid migration lock timeout"));
        }
        self.lock_timeout = timeout;
        Ok(self)
    }

    /// Apply unapplied migrations up to `target` (`None` = all).
    ///
    /// `dry_run` returns the generated statements without executing them
    /// (history is still read).
    ///
    /// # Errors
    /// See [`Migrator::plan_forward`]; also statement execution errors.
    pub async fn migrate(&self, target: Option<&str>, dry_run: bool) -> Res<Report> {
        self.require_backend()?;
        if dry_run {
            let history = self.load_history().await?;
            self.verify_checksums(&history)?;
            let plan = self.forward_plan(&history, target)?;
            let (sql, _) = self.plan_sql(&history, &plan)?;
            return Ok(Report {
                planned: plan,
                sql,
                applied: Vec::new(),
                dry_run: true,
            });
        }
        if self.db.is_scoped() {
            return Err(MigrationError::state(
                "migration execution requires a pool handle; \
                 caller-owned transactions and connections are unsupported",
            ));
        }
        self.with_lock(|session| {
            let this = self;
            async move {
                let history = this.load_history_from(&session).await?;
                this.verify_checksums(&history)?;
                let plan = this.forward_plan(&history, target)?;
                // Preflight the complete plan before creating history or
                // executing any schema operation.
                let (sql, mut state) = this.plan_sql(&history, &plan)?;
                #[cfg(feature = "mongodb")]
                if this.kind() == BackendKind::MongoDb {
                    mongodb::check_pending(&session, &history, &plan, false).await?;
                }
                if !history.table_exists {
                    this.create_history(&session).await?;
                }
                let mut applied = Vec::new();
                for id in &plan {
                    let migration = this.require_migration(id)?.clone();
                    this.apply_one(&session, &migration, &mut state).await?;
                    applied.push(id.clone());
                }
                Ok(Report {
                    planned: plan,
                    sql,
                    applied,
                    dry_run: false,
                })
            }
        })
        .await
    }

    /// Unapply migrations. `target` is the id that should remain the head
    /// (everything after it is rolled back). `steps` unapplies that many of
    /// the most recently applied visible migrations. Exactly one of the two
    /// must be set unless `steps` is `Some(n)`.
    ///
    /// # Errors
    /// Irreversible migrations, checksum mismatch, unknown target, backend
    /// errors.
    pub async fn rollback(
        &self,
        target: Option<&str>,
        steps: Option<u32>,
        dry_run: bool,
    ) -> Res<Report> {
        self.require_backend()?;
        if dry_run {
            let history = self.load_history().await?;
            self.verify_checksums(&history)?;
            let plan = self.rollback_plan(&history, target, steps)?;
            let sql = self.rollback_sql(&history, &plan)?;
            return Ok(Report {
                planned: plan,
                sql,
                applied: Vec::new(),
                dry_run: true,
            });
        }
        if self.db.is_scoped() {
            return Err(MigrationError::state(
                "migration execution requires a pool handle; \
                 caller-owned transactions and connections are unsupported",
            ));
        }
        self.with_lock(|session| {
            let this = self;
            async move {
                let history = this.load_history_from(&session).await?;
                this.verify_checksums(&history)?;
                let plan = this.rollback_plan(&history, target, steps)?;
                let sql = this.rollback_sql(&history, &plan)?;
                #[cfg(feature = "mongodb")]
                if this.kind() == BackendKind::MongoDb {
                    mongodb::check_pending(&session, &history, &plan, true).await?;
                }
                let mut unapplied = Vec::new();
                for id in &plan {
                    let migration = this.require_migration(id)?.clone();
                    let state_before = state_before_migration(this.graph, &history, id)?;
                    this.unapply_one(&session, &migration, &state_before)
                        .await?;
                    unapplied.push(id.clone());
                }
                Ok(Report {
                    planned: plan,
                    sql,
                    applied: unapplied,
                    dry_run: false,
                })
            }
        })
        .await
    }

    /// Every loaded migration with its applied flag (including replaced ids).
    ///
    /// # Errors
    /// History-table or checksum errors.
    pub async fn show(&self) -> Res<Vec<(String, bool)>> {
        let history = self.load_history().await?;
        self.verify_checksums(&history)?;
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        for id in &self.graph.order {
            if let Some(m) = self.graph.get(id) {
                rows.push((id.clone(), is_applied(m, &history.ids)));
                seen.insert(id.clone());
            }
        }
        let mut rest: Vec<&Migration> = self
            .graph
            .all
            .iter()
            .filter(|m| !seen.contains(&m.id))
            .collect();
        rest.sort_by(|a, b| a.id.cmp(&b.id));
        for m in rest {
            rows.push((m.id.clone(), is_applied(m, &history.ids)));
        }
        Ok(rows)
    }

    fn kind(&self) -> BackendKind {
        self.db.capabilities().kind
    }

    async fn with_lock<F, Fut>(&self, f: F) -> Res<Report>
    where
        F: FnOnce(Db) -> Fut,
        Fut: Future<Output = Res<Report>>,
    {
        // SQLite holds a single `BEGIN IMMEDIATE` transaction for the whole
        // run (the transaction *is* the lock): `migrate`/`rollback` there
        // are all-or-nothing, and the per-migration `atomic` flag has no
        // effect. PostgreSQL and MySQL hold a session lock on a
        // non-transactional connection instead, and each migration commits
        // on its own.
        #[cfg(feature = "mongodb")]
        if self.kind() == BackendKind::MongoDb {
            return mongodb::with_lock(self.db, self.lock_timeout, f).await;
        }
        let transactional = self.kind() == BackendKind::Sqlite;
        self.db
            .schema_change(transactional, |session| async move {
                locks::acquire(&session, self.lock_timeout).await?;
                let result = f(session.clone()).await;
                let unlocked = release_migrate_lock(&session).await;
                match (result, unlocked) {
                    (Ok(v), Ok(())) => Ok(v),
                    (Err(e), _) => Err(e),
                    // Work finished but ownership is unconfirmed; say so
                    // instead of surfacing a bare driver error.
                    (Ok(report), Err(e)) => Err(uncertain(report, e)),
                }
            })
            .await
    }

    fn require_backend(&self) -> Res<()> {
        match self.kind() {
            BackendKind::Postgres | BackendKind::Sqlite | BackendKind::MySql => Ok(()),
            #[cfg(feature = "mongodb")]
            BackendKind::MongoDb => Ok(()),
            other => Err(MigrationError::UnsupportedBackend(other)),
        }
    }

    fn require_migration(&self, id: &str) -> Res<&Migration> {
        self.graph
            .get(id)
            .ok_or_else(|| MigrationError::usage(format!("unknown migration `{id}`")))
    }

    async fn apply_one(&self, db: &Db, migration: &Migration, state: &mut ProjectState) -> Res<()> {
        #[cfg(feature = "mongodb")]
        if self.kind() == BackendKind::MongoDb {
            mongodb::execute(
                db,
                migration,
                state.clone(),
                &migration.operations,
                &self.registry,
                false,
            )
            .await?;
            for op in &migration.operations {
                op.apply_to_state(state)?;
            }
            return Ok(());
        }
        let kind = self.kind();
        let migration = migration.clone();
        let start_state = state.clone();
        let run = |db: Db| {
            let migration = migration.clone();
            let registry = self.registry.clone();
            let start_state = start_state.clone();
            async move {
                apply_ops_in_order(&db, kind, &migration, &start_state, &registry).await?;
                Ok::<_, MigrationError>(())
            }
        };
        // Migrations always run under `with_lock`. On SQLite that holds one
        // transaction for the whole run (the lock), so this branch always
        // hits; on other backends each migration gets its own transaction
        // when `runs_in_transaction`.
        if db.in_transaction() {
            run(db.clone()).await?;
        } else if runs_in_transaction(db, &migration) {
            db.transaction(run).await?;
        } else {
            run(db.clone()).await?;
        }
        for op in &migration.operations {
            op.apply_to_state(state)?;
        }
        Ok(())
    }

    async fn unapply_one(
        &self,
        db: &Db,
        migration: &Migration,
        state_before: &ProjectState,
    ) -> Res<()> {
        #[cfg(feature = "mongodb")]
        if self.kind() == BackendKind::MongoDb {
            let (current, ops) = reverse_operations(migration, state_before)?;
            return mongodb::execute(db, migration, current, &ops, &self.registry, true).await;
        }
        let kind = self.kind();
        // See `apply_one`: the whole migration travels into the run closure
        // because the reverse direction needs its id, checksum and `atomic`
        // flag for the progress row alongside its operations.
        let migration = migration.clone();
        let start_state = state_before.clone();
        let run = |db: Db| {
            let migration = migration.clone();
            let registry = self.registry.clone();
            let start_state = start_state.clone();
            async move {
                unapply_ops_in_order(&db, kind, &migration, &start_state, &registry).await?;
                Ok::<_, MigrationError>(())
            }
        };
        // See `apply_one`: SQLite always arrives inside the run-wide
        // transaction held by `with_lock`.
        if db.in_transaction() {
            run(db.clone()).await?;
        } else if runs_in_transaction(db, &migration) {
            db.transaction(run).await?;
        } else {
            run(db.clone()).await?;
        }
        Ok(())
    }
}

fn quote_star(kind: BackendKind, ident: &str) -> String {
    schema_editor::quote_identifier(kind, ident)
}

/// Whether one migration can be wrapped in a transaction that also undoes
/// its DDL. MySQL commits implicitly on every DDL statement, so wrapping it
/// would only suggest an atomicity the database cannot give.
fn runs_in_transaction(db: &Db, migration: &Migration) -> bool {
    let caps = db.capabilities();
    migration.atomic
        && caps.transactions > TransactionSupport::None
        && caps.kind != BackendKind::MySql
}

fn placeholder(kind: BackendKind, index: usize) -> String {
    match kind {
        BackendKind::Postgres => format!("${index}"),
        _ => "?".to_owned(),
    }
}

fn uncertain(report: Report, source: MigrationError) -> MigrationError {
    MigrationError::LockReleaseUncertain {
        applied: report.applied,
        source: Box::new(source),
    }
}

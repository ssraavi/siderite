//! Statement execution and partial-failure handling for non-atomic migrations.

use super::Res;
use crate::error::MigrationError;
use siderite_orm::{BackendKind, Db};

/// What a failed migration leaves behind on the server.
///
/// Decides both whether the executor records per-statement progress (only a
/// run whose earlier statements survive a failure can be resumed) and what a
/// failure reports: MySQL commits DDL implicitly but rolls DML back with the
/// surrounding statement, while a PostgreSQL migration with `atomic: false`
/// runs outside a transaction, where *every* statement autocommits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OnFailure {
    /// A transaction wraps the run: a failure rolls every statement back.
    Rollback,
    /// MySQL: only implicit-commit DDL survives a failure.
    ImplicitCommit,
    /// PostgreSQL with `atomic: false`: no transaction, so every statement
    /// autocommits (DML included).
    Autocommit,
}

impl OnFailure {
    /// Partial-failure behaviour of one migration on `kind`.
    ///
    /// MySQL is always partial, whatever `atomic` says. PostgreSQL is partial
    /// only without the transaction, i.e. when the migration opted out with
    /// `atomic: false` (what `CREATE INDEX CONCURRENTLY` needs). SQLite never
    /// is: the whole `migrate` run is the lock's transaction.
    pub(super) fn of(kind: BackendKind, atomic: bool) -> Self {
        match kind {
            BackendKind::MySql => Self::ImplicitCommit,
            BackendKind::Postgres if !atomic => Self::Autocommit,
            _ => Self::Rollback,
        }
    }

    /// Whether per-statement progress is recorded for this kind of run.
    pub(super) const fn resumes(self) -> bool {
        !matches!(self, Self::Rollback)
    }

    /// Whether an earlier statement of this run is committed for good.
    ///
    /// MySQL counts only implicit-commit DDL, so a failure after mere DML
    /// still reports the plain error; a non-transactional PostgreSQL run
    /// counts anything, because outside a transaction every statement
    /// autocommits.
    pub(super) fn prior_committed(self, committed: bool, ddl: bool) -> bool {
        match self {
            Self::Rollback => false,
            Self::ImplicitCommit => ddl,
            Self::Autocommit => committed,
        }
    }
}

/// [`MigrationError`] for a `RunRust` failure after earlier statements
/// committed. The operation's own error is kept as the source.
pub(super) fn op_partial(
    failure: OnFailure,
    id: &str,
    index: usize,
    total: usize,
    summary: String,
    source: MigrationError,
) -> MigrationError {
    let id = id.to_owned();
    match failure {
        OnFailure::ImplicitCommit => MigrationError::MysqlOpPartial {
            id,
            index,
            total,
            summary,
            source: Box::new(source),
        },
        OnFailure::Autocommit => MigrationError::PostgresOpPartial {
            id,
            index,
            total,
            summary,
            source: Box::new(source),
        },
        OnFailure::Rollback => source,
    }
}

pub(super) async fn execute_one_sql(
    db: &Db,
    failure: OnFailure,
    migration_id: &str,
    index: usize,
    total: usize,
    prior_committed: bool,
    sql: &str,
) -> Res<()> {
    if let Err(err) = db.execute_script(sql).await {
        // With earlier statements committed for good, a re-run replays them
        // and gets stuck, so name the failed statement and what is left
        // behind. Without them (a first-statement failure, or only rolled-back
        // DML before it) the plain error is accurate.
        if prior_committed {
            return Err(match failure {
                OnFailure::ImplicitCommit => MigrationError::MysqlPartial {
                    id: migration_id.to_owned(),
                    index,
                    total,
                    source: err,
                },
                OnFailure::Autocommit => MigrationError::PostgresPartial {
                    id: migration_id.to_owned(),
                    index,
                    total,
                    source: err,
                },
                OnFailure::Rollback => err.into(),
            });
        }
        return Err(err.into());
    }
    Ok(())
}

/// Whether `sql` is (probably) DDL that MySQL commits implicitly, so a
/// later failure leaves it applied. Matches the statement's first keyword,
/// skipping whitespace and `--` / `/* */` comments.
pub(super) fn is_implicit_commit(sql: &str) -> bool {
    matches!(
        first_keyword(sql).as_str(),
        "CREATE" | "ALTER" | "DROP" | "TRUNCATE" | "RENAME"
    )
}

fn first_keyword(sql: &str) -> String {
    let mut rest = sql.trim_start();
    loop {
        if let Some(body) = rest.strip_prefix("--") {
            rest = body
                .split_once('\n')
                .map(|(_, tail)| tail)
                .unwrap_or("")
                .trim_start();
        } else if let Some(body) = rest.strip_prefix("/*") {
            rest = body
                .split_once("*/")
                .map(|(_, tail)| tail)
                .unwrap_or("")
                .trim_start();
        } else {
            break;
        }
    }
    rest.split(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap_or("")
        .to_ascii_uppercase()
}

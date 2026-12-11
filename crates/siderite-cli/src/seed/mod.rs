//! `seed --dataset NAME` and `seed --list`: datasets the application
//! registers with [`AppCli::seed`](crate::AppCli::seed), loaded only when
//! asked for, into the database the global flags select.
//!
//! A seed is not a migration: nothing is recorded in the migration
//! history and there is no rollback. Nothing is deleted or reset first,
//! and no SQL file is read; the callback decides what to write. The
//! dataset runs in one transaction whenever the backend has transactions
//! (SQLite, PostgreSQL and MySQL do), so a failing seed leaves nothing
//! behind. Datasets should be idempotent (look up before inserting, or
//! rely on unique keys) so running one twice is harmless.

use siderite_orm::Db;

#[cfg(feature = "dev")]
mod command;
#[cfg(feature = "dev")]
pub(crate) use command::*;
#[cfg(all(test, feature = "dev"))]
mod tests;

/// What a seed callback returns on failure; the message is redacted
/// before it is shown.
pub type SeedError = Box<dyn std::error::Error + Send + Sync>;

/// What a dataset receives.
#[derive(Debug, Clone)]
pub struct Seeding {
    /// The selected database; inside the dataset's transaction when the
    /// backend has transactions.
    pub db: Db,
    /// The selected alias (`default` unless `--database` names another).
    pub alias: String,
    /// The dataset's name.
    pub dataset: String,
}

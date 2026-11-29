//! SQLite: [`native::NativeSqliteBackend`] (feature `sqlite-native`, the
//! default) runs plans on SQLite in process through rusqlite.
//!
//! Types without a native SQLite storage class are bound in their canonical
//! text form ([`canonical_text`](siderite_orm::types::canonical_text)), so
//! they compare and sort correctly and decode through
//! [`DbType::from_value`](siderite_orm::DbType::from_value). The write gate,
//! the binding rules, group commit and the foreign-key bookkeeping
//! of schema changes.

mod gate;
mod group_commit;
#[cfg(feature = "sqlite-native")]
pub mod native;
mod param;
mod schema;

pub use group_commit::GroupCommit;

/// The former SQLx-based backend's name, now the native backend.
#[cfg(feature = "sqlite-native")]
#[deprecated(note = "use `sqlite::native::NativeSqliteBackend`")]
pub type SqliteBackend = native::NativeSqliteBackend;

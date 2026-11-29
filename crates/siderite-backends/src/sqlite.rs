//! SQLite backends.
//!
//! - [`SqliteBackend`] (feature `sqlite`, default) runs plans through SQLx.
//! - [`native::NativeSqliteBackend`] (feature `sqlite-native`) runs them on
//!   SQLite in process through rusqlite, without SQLx's worker thread. It
//!   does not need the `sqlite` feature or SQLx.
//!
//! Types without a native SQLite storage class are bound in their canonical
//! text form ([`canonical_text`](siderite_orm::types::canonical_text)), so
//! they compare and sort correctly and decode through
//! [`DbType::from_value`](siderite_orm::DbType::from_value). Both backends
//! share the write gate, the binding rules and the foreign-key bookkeeping
//! of schema changes.

mod gate;
mod group_commit;
#[cfg(feature = "sqlite-native")]
pub mod native;
mod param;
mod schema;
#[cfg(feature = "sqlite")]
mod sqlx_backend;

pub use group_commit::GroupCommit;
#[cfg(feature = "sqlite")]
pub use sqlx_backend::SqliteBackend;

//! PostgreSQL: [`native::NativePgBackend`] (feature `postgres-native`)
//! runs plans through tokio-postgres.
//!
//! Every [`Value`](siderite_orm::Value) variant has a native PostgreSQL
//! type (`Uuid` → `uuid`, `Decimal` → `numeric`, `Timestamp` →
//! `timestamptz`, `Json` → `jsonb`, ...), so nothing is stored in a
//! canonical text form. Rows are decoded by PostgreSQL type name into the
//! matching native variant.
//!
//! Connections are pinned to the `UTC` time zone so that `timestamptz`
//! date-part lookups (`EXTRACT`) agree with the values the ORM writes.
//!
//! [`scope`] applies per-transaction settings (a role, Supabase JWT
//! claims for row-level security, `search_path`) to any PostgreSQL
//! [`Db`](siderite_orm::Db).

#[cfg(feature = "postgres-native")]
pub mod native;
#[cfg(feature = "postgres-native")]
pub mod scope;

/// The former SQLx-based backend's name, now the native backend.
#[cfg(feature = "postgres-native")]
#[deprecated(note = "use `postgres::native::NativePgBackend`")]
pub type PgBackend = native::NativePgBackend;

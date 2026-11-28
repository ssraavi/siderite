//! Which SQLite backend the SQLite tests run against.
//!
//! Tests build their backend with `TestSqlite::connect(url)`: SQLx's
//! `SqliteBackend` here. siderite-bench compiles the SQLite suites again
//! with `cfg(siderite_native_sqlite)`, where this is
//! `NativeSqliteBackend`; this crate cannot ask for the backend feature
//! that backend needs, because the published siderite-backends may lack
//! it. The unit tests and suites without the rest of `common` include
//! this file alone with `#[path]`.

use siderite_backends::sqlite;

/// The SQLite backend under test: `SqliteBackend` (SQLx).
#[cfg(not(siderite_native_sqlite))]
pub type TestSqlite = sqlite::SqliteBackend;

/// The SQLite backend under test: `NativeSqliteBackend`.
#[cfg(siderite_native_sqlite)]
pub type TestSqlite = sqlite::native::NativeSqliteBackend;

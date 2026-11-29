//! The SQLite backend the shared suites run against: the native one.
//!
//! Suites without the rest of `common` include this file alone with
//! `#[path = "common/backend.rs"] mod backend;`.

/// The SQLite backend under test.
pub type TestSqlite = siderite_backends::sqlite::native::NativeSqliteBackend;

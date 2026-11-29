//! Which SQLite and MySQL backends the tests run against.
//!
//! Tests build their backend with `TestSqlite::connect(url)`: SQLx's
//! `SqliteBackend` here. siderite-bench compiles the SQLite suites again
//! with `cfg(siderite_native_sqlite)`, where this is
//! `NativeSqliteBackend`; this crate cannot ask for the backend feature
//! that backend needs, because the published siderite-backends may lack
//! it. The unit tests and suites without the rest of `common` include
//! this file alone with `#[path]`.

use siderite_backends::sqlite;
use siderite_orm::{Backend, BackendError};
use std::sync::Arc;

/// The SQLite backend under test: `SqliteBackend` (SQLx).
#[cfg(not(siderite_native_sqlite))]
pub type TestSqlite = sqlite::SqliteBackend;

/// The SQLite backend under test: `NativeSqliteBackend`.
#[cfg(siderite_native_sqlite)]
pub type TestSqlite = sqlite::native::NativeSqliteBackend;

/// The variable that runs the PostgreSQL tests on the native driver.
#[allow(dead_code, reason = "each test binary uses part of this file")]
pub const NATIVE_POSTGRES_VAR: &str = "SIDERITE_TEST_NATIVE_POSTGRES";

/// The PostgreSQL backend under test on `url`: `NativePgBackend` when
/// [`NATIVE_POSTGRES_VAR`] is `1`, SQLx's `PgBackend` otherwise.
///
/// # Errors
/// The backend's connection error.
#[allow(dead_code, reason = "each test binary uses part of this file")]
pub async fn connect_postgres(url: &str) -> Result<Arc<dyn Backend>, BackendError> {
    use siderite_backends::postgres;
    if std::env::var(NATIVE_POSTGRES_VAR).as_deref() == Ok("1") {
        let native = postgres::native::NativePgBackend::connect(url).await?;
        return Ok(Arc::new(native));
    }
    Ok(Arc::new(postgres::PgBackend::connect(url).await?))
}

/// The variable that runs the MySQL tests on the native driver, as for the
/// `siderite-backends` suites.
#[allow(dead_code, reason = "each test binary uses part of this file")]
pub const NATIVE_MYSQL_VAR: &str = "SIDERITE_TEST_NATIVE_MYSQL";

/// The MySQL backend under test on `url`: `NativeMySqlBackend` when
/// [`NATIVE_MYSQL_VAR`] is `1`, SQLx's `MySqlBackend` otherwise.
///
/// # Errors
/// The backend's connection error.
#[allow(dead_code, reason = "each test binary uses part of this file")]
pub async fn connect_mysql(url: &str) -> Result<Arc<dyn Backend>, BackendError> {
    use siderite_backends::mysql;
    if std::env::var(NATIVE_MYSQL_VAR).as_deref() == Ok("1") {
        let native = mysql::native::NativeMySqlBackend::connect(url).await?;
        return Ok(Arc::new(native));
    }
    Ok(Arc::new(mysql::MySqlBackend::connect(url).await?))
}

//! The native backends the migration tests run against.
//!
//! The unit tests and suites without the rest of `common` include this
//! file alone with `#[path]`.

use siderite_backends::sqlite;
use siderite_orm::{Backend, BackendError};
use std::sync::Arc;

/// The SQLite backend under test.
pub type TestSqlite = sqlite::native::NativeSqliteBackend;

/// A connected backend, or its connection error.
#[allow(dead_code, reason = "each test binary uses part of this file")]
pub type Connected = Result<Arc<dyn Backend>, BackendError>;

/// The PostgreSQL backend on `url`.
///
/// # Errors
/// The backend's connection error.
#[allow(dead_code, reason = "each test binary uses part of this file")]
pub async fn connect_postgres(url: &str) -> Connected {
    use siderite_backends::postgres::native::NativePgBackend;
    Ok(Arc::new(NativePgBackend::connect(url).await?))
}

/// The MySQL backend on `url`.
///
/// # Errors
/// The backend's connection error.
#[allow(dead_code, reason = "each test binary uses part of this file")]
pub async fn connect_mysql(url: &str) -> Connected {
    use siderite_backends::mysql::native::NativeMySqlBackend;
    Ok(Arc::new(NativeMySqlBackend::connect(url).await?))
}

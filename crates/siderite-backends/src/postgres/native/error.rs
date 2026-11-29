//! tokio-postgres failures as backend errors, classified as the SQLx
//! backend classifies them.

use siderite_orm::{BackendError, OrmError};
use tokio_postgres::error::SqlState;

/// Classify a driver failure.
///
/// Unique, foreign-key and check violations, and any error naming a
/// constraint, become [`BackendError::Constraint`] with the server's
/// message; other server errors become [`BackendError::Database`] with
/// SQLx's wording, and transport failures keep the driver's text.
///
/// Args:
///     failure: Driver error.
///
/// Returns:
///     The backend error.
pub(super) fn map(failure: &tokio_postgres::Error) -> BackendError {
    let Some(db) = failure.as_db_error() else {
        return BackendError::Database(failure.to_string());
    };
    let code = db.code();
    let constraint = db.constraint().is_some()
        || *code == SqlState::UNIQUE_VIOLATION
        || *code == SqlState::FOREIGN_KEY_VIOLATION
        || *code == SqlState::CHECK_VIOLATION;
    if constraint {
        BackendError::Constraint(db.message().to_owned())
    } else {
        BackendError::Database(format!("error returned from database: {}", db.message()))
    }
}

/// [`map`] as an [`OrmError`].
pub(super) fn orm(failure: &tokio_postgres::Error) -> OrmError {
    map(failure).into()
}

/// Whether a cached statement went stale and may be prepared again:
/// its result type changed, or the server no longer has it.
pub(super) fn stale_statement(failure: &tokio_postgres::Error) -> bool {
    failure.as_db_error().is_some_and(|db| {
        *db.code() == SqlState::FEATURE_NOT_SUPPORTED
            && db
                .message()
                .contains("cached plan must not change result type")
            || *db.code() == SqlState::INVALID_SQL_STATEMENT_NAME
    })
}

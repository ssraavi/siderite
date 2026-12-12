//! tokio-postgres failures as backend errors, classified as the SQLx
//! backend classifies them.

use siderite_orm::{BackendError, OrmError};
use tokio_postgres::error::SqlState;

type PgError = tokio_postgres::Error;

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

/// What to do when a transaction-mode pooler loses a named statement.
const POOLER_HINT: &str = "a transaction-mode pooler cannot keep the \
    named statements the driver uses to look up a type it has not seen \
    (one created after this connection opened, or not used by any table \
    column); cast the value to a built-in type (`::text`) or reconnect";

/// [`orm`], explaining named-statement errors behind a
/// transaction-mode pooler.
///
/// Args:
///     failure: Driver error.
///     unnamed: The connection is behind a transaction-mode pooler.
///
/// Returns:
///     The ORM error.
pub(super) fn orm_with(failure: &PgError, unnamed: bool) -> OrmError {
    if !(unnamed && statement_name(failure)) {
        return orm(failure);
    }
    let reason = format!("{}: {POOLER_HINT}", map(failure));
    BackendError::Database(reason).into()
}

/// Whether the server lost, or already had, a named statement.
pub(super) fn statement_name(failure: &tokio_postgres::Error) -> bool {
    failure.as_db_error().is_some_and(|db| {
        *db.code() == SqlState::INVALID_SQL_STATEMENT_NAME
            || *db.code() == SqlState::DUPLICATE_PSTATEMENT
    })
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

//! Write-result shaping shared by every SQL backend, SQLx-based or native.

use siderite_orm::ExecResult;
#[cfg(any(
    feature = "sqlite",
    feature = "sqlite-native",
    feature = "postgres",
    feature = "postgres-native"
))]
use siderite_orm::Row;

/// Result of a write that used `RETURNING`: the rows are the outcome.
#[cfg(any(
    feature = "sqlite",
    feature = "sqlite-native",
    feature = "postgres",
    feature = "postgres-native"
))]
pub(crate) fn returning_result(rows: Vec<Row>) -> ExecResult {
    ExecResult {
        rows_affected: rows.len() as u64,
        returning: rows,
    }
}

/// Result of a write without `RETURNING`.
pub(crate) fn affected_result(rows_affected: u64) -> ExecResult {
    ExecResult {
        rows_affected,
        returning: Vec::new(),
    }
}

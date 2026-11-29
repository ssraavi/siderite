//! Describing statements for the SQL macros.
//!
//! SQLite reports no parameter types, a declared type (an affinity, not a
//! guarantee, outside `STRICT` tables) for columns read straight from a
//! table, and nothing for expressions. A column is `NOT NULL` only when its
//! source column is (or is the `INTEGER PRIMARY KEY`) and no outer join can
//! null it; `COUNT(..)` without an alias is a non-null integer. Everything
//! else is nullable, and of unknown type for expressions.

use super::error;
use crate::describe::has_outer_join;
use rusqlite::Connection;
use siderite_orm::OrmError;
use siderite_orm::typed::{ColumnInfo, Describe, Kind};

/// Describe `sql` on `conn` without running it.
///
/// # Errors
/// SQLite's error for invalid SQL.
pub(super) fn describe(conn: &Connection, sql: &str) -> Result<Describe, OrmError> {
    let statement = conn.prepare(sql).map_err(error::map)?;
    let outer = has_outer_join(sql);
    let declared: Vec<Option<String>> = statement
        .columns()
        .map(|column| column.decl_type().map(str::to_owned))
        .collect();
    let mut columns = Vec::with_capacity(declared.len());
    for (index, decl) in declared.into_iter().enumerate() {
        let name = statement.column_name(index).map_err(error::map)?.to_owned();
        let meta = statement.column_metadata(index).map_err(error::map)?;
        let (kind, nullable) = match decl {
            Some(decl) => {
                let kind = kind_of(&decl);
                let required = meta.is_some_and(|m| m.5 || (m.6 && kind == Kind::Int));
                (kind, outer || !required)
            }
            None if is_count(&name) => (Kind::Int, false),
            None => (Kind::Unknown, true),
        };
        columns.push(ColumnInfo {
            name,
            kind,
            nullable,
        });
    }
    Ok(Describe {
        params: vec![Kind::Unknown; statement.parameter_count()],
        columns,
    })
}

/// The value family of a declared column type.
fn kind_of(decl: &str) -> Kind {
    let decl = decl.to_ascii_uppercase();
    let has = |part: &str| decl.contains(part);
    if has("BOOL") {
        Kind::Bool
    } else if has("TIMESTAMP") || has("DATETIME") {
        Kind::Timestamp
    } else if decl == "DATE" {
        Kind::Date
    } else if decl == "TIME" {
        Kind::Time
    } else if decl == "UUID" {
        Kind::Uuid
    } else if has("JSON") {
        Kind::Json
    } else if has("DECIMAL") || has("NUMERIC") {
        Kind::Decimal
    } else if has("INT") {
        Kind::Int
    } else if has("CHAR") || has("CLOB") || has("TEXT") {
        Kind::Text
    } else if has("BLOB") {
        Kind::Bytes
    } else if has("REAL") || has("FLOA") || has("DOUB") {
        Kind::Float
    } else {
        Kind::Unknown
    }
}

/// An unaliased `COUNT(..)`, whose column is named after the expression.
fn is_count(name: &str) -> bool {
    name.trim_start().to_ascii_lowercase().starts_with("count(")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_follow_declarations_and_joins() -> Result<(), OrmError> {
        let conn = Connection::open_in_memory().map_err(error::map)?;
        conn.execute_batch(
            "CREATE TABLE a (id INTEGER PRIMARY KEY, name TEXT NOT NULL, \
             note TEXT, at TIMESTAMP NOT NULL, ok BOOLEAN NOT NULL);
             CREATE TABLE b (a_id INTEGER NOT NULL, v REAL NOT NULL);",
        )
        .map_err(error::map)?;
        let plain = describe(&conn, "SELECT id, name, note, at, ok FROM a WHERE id = ?")?;
        let shape: Vec<(Kind, bool)> = plain.columns.iter().map(|c| (c.kind, c.nullable)).collect();
        assert_eq!(
            shape,
            [
                (Kind::Int, false),
                (Kind::Text, false),
                (Kind::Text, true),
                (Kind::Timestamp, false),
                (Kind::Bool, false),
            ]
        );
        assert_eq!(plain.params, [Kind::Unknown]);
        let joined = describe(
            &conn,
            "SELECT a.name, b.v FROM a LEFT JOIN b ON b.a_id = a.id",
        )?;
        assert!(joined.columns.iter().all(|c| c.nullable));
        let counted = describe(&conn, "SELECT COUNT(*), max(id) AS top FROM a")?;
        assert_eq!(
            (counted.columns[0].kind, counted.columns[0].nullable),
            (Kind::Int, false)
        );
        assert_eq!(
            (counted.columns[1].kind, counted.columns[1].nullable),
            (Kind::Unknown, true)
        );
        Ok(())
    }
}

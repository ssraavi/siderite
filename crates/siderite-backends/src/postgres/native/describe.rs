//! Describing statements for the SQL macros.
//!
//! PostgreSQL reports every parameter and column type. A column read
//! straight from a table is `NOT NULL` when `pg_attribute.attnotnull` says
//! so and no outer join can null it; expressions are nullable.

use super::error;
use crate::describe::has_outer_join;
use siderite_orm::OrmError;
use siderite_orm::typed::{ColumnInfo, Describe, Kind};
use std::collections::HashSet;
use tokio_postgres::Client;
use tokio_postgres::types::Type;

/// `NOT NULL` flags of table columns, by `(table OID, attribute number)`.
const NOT_NULL: &str = "SELECT t.r::int8, t.n::int2 \
    FROM unnest($1::oid[], $2::int2[]) AS t(r, n) \
    JOIN pg_catalog.pg_attribute a ON a.attrelid = t.r AND a.attnum = t.n \
    WHERE a.attnotnull";

/// Describe `sql` on `client` without running it.
///
/// # Errors
/// The server's error for invalid SQL.
pub(super) async fn describe(client: &Client, sql: &str) -> Result<Describe, OrmError> {
    let statement = client.prepare(sql).await.map_err(|e| error::orm(&e))?;
    let origins: Vec<(u32, i16)> = statement
        .columns()
        .iter()
        .filter_map(|c| c.table_oid().zip(c.column_id()))
        .collect();
    let required = if origins.is_empty() || has_outer_join(sql) {
        HashSet::new()
    } else {
        let (tables, numbers): (Vec<u32>, Vec<i16>) = origins.into_iter().unzip();
        client
            .query(NOT_NULL, &[&tables, &numbers])
            .await
            .map_err(|e| error::orm(&e))?
            .iter()
            .map(|row| {
                let table: i64 = row.get(0);
                (
                    u32::try_from(table).unwrap_or_default(),
                    row.get::<_, i16>(1),
                )
            })
            .collect()
    };
    let columns = statement
        .columns()
        .iter()
        .map(|column| {
            let origin = column.table_oid().zip(column.column_id());
            ColumnInfo {
                name: column.name().to_owned(),
                kind: kind_of(column.type_()),
                nullable: !origin.is_some_and(|o| required.contains(&o)),
            }
        })
        .collect();
    Ok(Describe {
        params: statement.params().iter().map(kind_of).collect(),
        columns,
    })
}

/// The value family of a PostgreSQL type, as the backend decodes it.
fn kind_of(ty: &Type) -> Kind {
    match *ty {
        Type::BOOL => Kind::Bool,
        Type::INT2 | Type::INT4 | Type::INT8 => Kind::Int,
        Type::FLOAT4 | Type::FLOAT8 => Kind::Float,
        Type::NUMERIC => Kind::Decimal,
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME => Kind::Text,
        Type::BYTEA => Kind::Bytes,
        Type::UUID => Kind::Uuid,
        Type::DATE => Kind::Date,
        Type::TIME => Kind::Time,
        Type::TIMESTAMP | Type::TIMESTAMPTZ => Kind::Timestamp,
        Type::JSON
        | Type::JSONB
        | Type::INT2_ARRAY
        | Type::INT4_ARRAY
        | Type::INT8_ARRAY
        | Type::FLOAT8_ARRAY
        | Type::BOOL_ARRAY
        | Type::TEXT_ARRAY
        | Type::VARCHAR_ARRAY => Kind::Json,
        _ => Kind::Unknown,
    }
}

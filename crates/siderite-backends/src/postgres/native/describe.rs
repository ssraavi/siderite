//! Describing statements for the SQL macros.
//!
//! PostgreSQL reports every parameter and column type. A column read
//! straight from a table is `NOT NULL` when `pg_attribute.attnotnull` says
//! so and no outer join can null it; expressions are nullable.

use super::codec::{base_type, is_extended_array};
use crate::sql_text::has_outer_join;
use siderite_orm::typed::{ColumnInfo, Describe, Kind, SchemaHasher};
use std::collections::HashSet;
use tokio_postgres::Client;
use tokio_postgres::types::{Kind as PgKind, Type};

/// `NOT NULL` flags of table columns, by `(table OID, attribute number)`.
const NOT_NULL: &str = "SELECT t.r::int8, t.n::int2 \
    FROM unnest($1::oid[], $2::int2[]) AS t(r, n) \
    JOIN pg_catalog.pg_attribute a ON a.attrelid = t.r AND a.attnum = t.n \
    WHERE a.attnotnull";

/// Describe `sql` on `client` without running it.
///
/// # Errors
/// The server's error for invalid SQL.
pub(super) async fn describe(
    client: &Client,
    sql: &str,
) -> Result<Describe, tokio_postgres::Error> {
    let statement = client.prepare(sql).await?;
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
            .await?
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
                kind: result_kind(column.type_()),
                nullable: !origin.is_some_and(|o| required.contains(&o)),
            }
        })
        .collect();
    Ok(Describe {
        params: statement.params().iter().map(kind_of).collect(),
        columns,
    })
}

/// The value family of a PostgreSQL type used for parameter inference.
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

/// Extra decode mappings are result-only. Parameter binding still uses the
/// types declared by the ORM values.
fn result_kind(ty: &Type) -> Kind {
    let ty = base_type(ty);
    match *ty {
        Type::INET | Type::CIDR => Kind::Text,
        Type::INTERVAL => Kind::Json,
        _ if matches!(ty.kind(), PgKind::Enum(_)) => Kind::Text,
        _ if is_extended_array(ty) => Kind::Json,
        _ => match kind_of(ty) {
            Kind::Unknown => Kind::Bytes,
            kind => kind,
        },
    }
}

const COLS_SQL: &str = "SELECT n.nspname, c.relname, c.relkind::text, \
    a.attnum::int8, a.attname, \
    pg_catalog.format_type(a.atttypid, a.atttypmod), a.attnotnull \
    FROM pg_catalog.pg_class c \
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
    JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid \
    WHERE LEFT(n.nspname, 3) <> 'pg_' \
      AND n.nspname <> 'information_schema' \
      AND c.relkind IN ('r', 'p', 'v', 'm', 'f') \
      AND c.relname NOT IN \
          ('siderite_migrations', \
           'siderite_migration_progress', \
           'siderite_migration_intents') \
      AND a.attnum > 0 AND NOT a.attisdropped \
    ORDER BY n.nspname, c.relname, a.attnum";

const CONSTRAINTS_SQL: &str = "SELECT n.nspname, c.relname, \
    con.conname, con.contype::text, pg_catalog.pg_get_constraintdef(con.oid) \
    FROM pg_catalog.pg_constraint con \
    JOIN pg_catalog.pg_class c ON c.oid = con.conrelid \
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
    WHERE LEFT(n.nspname, 3) <> 'pg_' \
      AND n.nspname <> 'information_schema' \
      AND c.relname NOT IN \
          ('siderite_migrations', \
           'siderite_migration_progress', \
           'siderite_migration_intents') \
    ORDER BY n.nspname, c.relname, con.conname";

/// Deterministic `sha256:...` digest of PostgreSQL tables and constraints.
///
/// # Errors
/// Catalog query errors.
pub(super) async fn schema_fingerprint(
    // PostgreSQL client on an active lease.
    client: &Client,
) -> Result<String, tokio_postgres::Error> {
    let mut hasher = SchemaHasher::new();
    for row in client.query(COLS_SQL, &[]).await? {
        let schema: &str = row.get(0);
        let rel: &str = row.get(1);
        let kind: &str = row.get(2);
        let attnum: i64 = row.get(3);
        let name: &str = row.get(4);
        let ty: &str = row.get(5);
        let notnull: bool = row.get(6);
        hasher.record(&[
            "col",
            schema,
            rel,
            kind,
            &attnum.to_string(),
            name,
            ty,
            if notnull { "1" } else { "0" },
        ]);
    }
    for row in client.query(CONSTRAINTS_SQL, &[]).await? {
        let schema: &str = row.get(0);
        let rel: &str = row.get(1);
        let name: &str = row.get(2);
        let contype: &str = row.get(3);
        let def: &str = row.get(4);
        hasher.record(&["con", schema, rel, name, contype, def]);
    }
    Ok(hasher.finish())
}

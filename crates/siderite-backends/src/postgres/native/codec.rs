//! ORM values as tokio-postgres parameters and rows.
//!
//! Each parameter is declared with the type its [`Value`] variant stores
//! (`Int` as `int8`, `Text` as `text`, `Timestamp` as `timestamptz`, ...),
//! as the SQLx backend binds them; `NULL` is declared with type OID 0, so
//! the server infers it from context. Rows decode by column type into the
//! matching variant, sharing one column header per result set.

use bytes::BytesMut;
use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use rust_decimal::Decimal;
use serde_json::Value as Json;
use siderite_orm::{Cells, QueryError, Row, Value};
use std::error::Error;
use std::sync::{Arc, LazyLock};
use tokio_postgres::types::{FromSql, IsNull, Kind, ToSql, Type, to_sql_checked};
use uuid::Uuid;

/// The unspecified type (OID 0): the server infers the parameter's type.
static UNSPECIFIED: LazyLock<Type> =
    LazyLock::new(|| Type::new("unknown".into(), 0, Kind::Pseudo, "pg_catalog".into()));

/// The declared type of each parameter, in order.
///
/// Args:
///     params: Bound values.
///
/// Returns:
///     One type per value.
pub(super) fn types(params: &[Value]) -> Vec<Type> {
    params.iter().map(declared).collect()
}

fn declared(value: &Value) -> Type {
    match value {
        Value::Null => UNSPECIFIED.clone(),
        Value::Bool(_) => Type::BOOL,
        Value::Int(_) => Type::INT8,
        Value::Float(_) => Type::FLOAT8,
        Value::Decimal(_) => Type::NUMERIC,
        Value::Text(_) => Type::TEXT,
        Value::Bytes(_) => Type::BYTEA,
        Value::Uuid(_) => Type::UUID,
        Value::Date(_) => Type::DATE,
        Value::Time(_) => Type::TIME,
        Value::Timestamp(_) => Type::TIMESTAMPTZ,
        Value::Json(_) => Type::JSONB,
    }
}

/// A bound value, encoded for the type its statement declared.
#[derive(Debug)]
pub(super) struct Param<'a>(pub(super) &'a Value);

impl ToSql for Param<'_> {
    fn to_sql(
        &self,
        ty: &Type,
        out: &mut BytesMut,
    ) -> Result<IsNull, Box<dyn Error + Sync + Send>> {
        match self.0 {
            Value::Null => Ok(IsNull::Yes),
            Value::Bool(v) => v.to_sql(ty, out),
            Value::Int(v) => v.to_sql(ty, out),
            Value::Float(v) => v.to_sql(ty, out),
            Value::Decimal(v) => v.to_sql(ty, out),
            Value::Text(v) => v.to_sql(ty, out),
            Value::Bytes(v) => v.to_sql(ty, out),
            Value::Uuid(v) => v.to_sql(ty, out),
            Value::Date(v) => v.to_sql(ty, out),
            Value::Time(v) => v.to_sql(ty, out),
            Value::Timestamp(v) => v.to_sql(ty, out),
            Value::Json(v) => v.to_sql(ty, out),
        }
    }

    /// The statement was prepared with each parameter's own type, or the
    /// type the server inferred for a `NULL`.
    fn accepts(_: &Type) -> bool {
        true
    }

    to_sql_checked!();
}

/// The column header of a result set, shared by its rows.
///
/// Args:
///     rows: Driver rows of one statement.
///
/// Returns:
///     The column names, or `None` for an empty result.
pub(super) fn header(rows: &[tokio_postgres::Row]) -> Option<Arc<[String]>> {
    let first = rows.first()?;
    Some(
        first
            .columns()
            .iter()
            .map(|column| column.name().to_owned())
            .collect(),
    )
}

/// Decode a result set into rows sharing one column header.
///
/// Args:
///     rows: Driver rows of one statement.
///
/// Returns:
///     The rows, or the first decode error, naming its column.
pub(super) fn decode_rows(rows: &[tokio_postgres::Row]) -> Result<Vec<Row>, QueryError> {
    let Some(names) = header(rows) else {
        return Ok(Vec::new());
    };
    rows.iter()
        .map(|row| DriverCells::new(&names, row).to_row())
        .collect()
}

/// One driver row read by column index, for [`RowSink`]s.
///
/// [`RowSink`]: siderite_orm::RowSink
pub(super) struct DriverCells<'a> {
    names: &'a Arc<[String]>,
    row: &'a tokio_postgres::Row,
}

impl<'a> DriverCells<'a> {
    /// `row`, whose result set has the header `names`.
    pub(super) fn new(names: &'a Arc<[String]>, row: &'a tokio_postgres::Row) -> Self {
        Self { names, row }
    }
}

impl Cells for DriverCells<'_> {
    fn columns(&self) -> &Arc<[String]> {
        self.names
    }

    fn take(&mut self, index: usize, out: &mut Value) -> Result<bool, QueryError> {
        let Some(name) = self.names.get(index) else {
            return Ok(false);
        };
        *out = cell(self.row, index).map_err(|reason| QueryError::Decode {
            column: name.clone(),
            reason,
        })?;
        Ok(true)
    }

    fn to_row(&mut self) -> Result<Row, QueryError> {
        let values = (0..self.names.len())
            .map(|index| {
                let mut value = Value::Null;
                self.take(index, &mut value)?;
                Ok(value)
            })
            .collect::<Result<Vec<_>, QueryError>>()?;
        Ok(Row::with_columns(Arc::clone(self.names), values))
    }
}

/// Read the cell at `index` as `Option<T>`, converted with `into`.
fn get<'r, T: FromSql<'r>>(
    row: &'r tokio_postgres::Row,
    index: usize,
    into: impl FnOnce(T) -> Value,
) -> Result<Value, String> {
    row.try_get::<_, Option<T>>(index)
        .map(|cell| cell.map_or(Value::Null, into))
        .map_err(|e| e.to_string())
}

/// A one-dimensional array as a JSON array; `NULL` elements become
/// JSON `null`.
fn array<'r, T>(row: &'r tokio_postgres::Row, index: usize) -> Result<Value, String>
where
    T: FromSql<'r>,
    Json: From<T>,
{
    get::<Vec<Option<T>>>(row, index, |items| {
        let items = items
            .into_iter()
            .map(|item| item.map_or(Json::Null, Json::from));
        Value::Json(Json::Array(items.collect()))
    })
}

/// Decode one cell by its column type.
fn cell(row: &tokio_postgres::Row, index: usize) -> Result<Value, String> {
    let ty = row.columns()[index].type_().clone();
    match ty {
        Type::BOOL => get(row, index, Value::Bool),
        Type::INT2 => get(row, index, |v: i16| Value::Int(i64::from(v))),
        Type::INT4 => get(row, index, |v: i32| Value::Int(i64::from(v))),
        Type::INT8 => get(row, index, Value::Int),
        Type::FLOAT4 => get(row, index, |v: f32| Value::Float(f64::from(v))),
        Type::FLOAT8 => get(row, index, Value::Float),
        Type::NUMERIC => get(row, index, |v: Decimal| Value::Decimal(v)),
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME => get(row, index, Value::Text),
        Type::BYTEA => get(row, index, Value::Bytes),
        Type::UUID => get(row, index, |v: Uuid| Value::Uuid(v)),
        Type::DATE => get(row, index, |v: NaiveDate| Value::Date(v)),
        Type::TIME => get(row, index, |v: NaiveTime| Value::Time(v)),
        Type::TIMESTAMPTZ => get(row, index, |v: DateTime<Utc>| Value::Timestamp(v)),
        Type::TIMESTAMP => get(row, index, |v: NaiveDateTime| Value::Timestamp(v.and_utc())),
        Type::JSON | Type::JSONB => get(row, index, Value::Json),
        Type::INT2_ARRAY => array::<i16>(row, index),
        Type::INT4_ARRAY => array::<i32>(row, index),
        Type::INT8_ARRAY => array::<i64>(row, index),
        Type::FLOAT8_ARRAY => array::<f64>(row, index),
        Type::BOOL_ARRAY => array::<bool>(row, index),
        Type::TEXT_ARRAY | Type::VARCHAR_ARRAY => array::<String>(row, index),
        other => Err(format!(
            "unsupported PostgreSQL type {}",
            other.name().to_uppercase()
        )),
    }
}

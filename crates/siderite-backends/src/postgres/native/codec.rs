//! ORM values as tokio-postgres parameters and rows.
//!
//! Each parameter is declared with the type its [`Value`] variant stores
//! (`Int` as `int8`, `Text` as `text`, `Timestamp` as `timestamptz`, ...),
//! as the SQLx backend binds them; `NULL` is declared with type OID 0, so
//! the server infers it from context. Rows decode by column type into the
//! matching variant, sharing one column header per result set.
//! Network addresses (with prefix length) and enum labels decode as text.
//! Intervals decode as JSON with signed months, days and microseconds.
//! Domains use their base type. One-dimensional arrays of network
//! addresses, intervals and enum labels decode as JSON. Other unmapped
//! types decode as PostgreSQL wire bytes.

use bytes::{Buf, BytesMut};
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

type WireError = Box<dyn Error + Sync + Send>;

/// A one-dimensional array as a JSON array with JSON null elements.
fn array<'a, T>(ty: &Type, raw: &'a [u8]) -> Result<Value, WireError>
where
    T: FromSql<'a>,
    Json: From<T>,
{
    let items = Vec::<Option<T>>::from_sql(ty, raw)?;
    let items = items
        .into_iter()
        .map(|item| item.map_or(Json::Null, Json::from));
    Ok(Value::Json(Json::Array(items.collect())))
}

fn cell(row: &tokio_postgres::Row, index: usize) -> Result<Value, String> {
    row.try_get::<_, Option<Decoded>>(index)
        .map(|cell| cell.map_or(Value::Null, |value| value.0))
        .map_err(|error| error.to_string())
}

pub(super) fn base_type(mut ty: &Type) -> &Type {
    while let Kind::Domain(base) = ty.kind() {
        ty = base;
    }
    ty
}

fn is_extended_scalar(ty: &Type) -> bool {
    let ty = base_type(ty);
    matches!(*ty, Type::INET | Type::CIDR | Type::INTERVAL) || matches!(ty.kind(), Kind::Enum(_))
}

pub(super) fn is_extended_array(ty: &Type) -> bool {
    matches!(ty.kind(), Kind::Array(member) if is_extended_scalar(member))
}

struct Decoded(Value);

impl FromSql<'_> for Decoded {
    fn from_sql(ty: &Type, raw: &[u8]) -> Result<Self, WireError> {
        decode(base_type(ty), raw).map(Self)
    }

    fn accepts(_: &Type) -> bool {
        true
    }
}

fn decode(ty: &Type, raw: &[u8]) -> Result<Value, WireError> {
    Ok(match *ty {
        Type::BOOL => Value::Bool(bool::from_sql(ty, raw)?),
        Type::INT2 => Value::Int(i64::from(i16::from_sql(ty, raw)?)),
        Type::INT4 => Value::Int(i64::from(i32::from_sql(ty, raw)?)),
        Type::INT8 => Value::Int(i64::from_sql(ty, raw)?),
        Type::FLOAT4 => Value::Float(f64::from(f32::from_sql(ty, raw)?)),
        Type::FLOAT8 => Value::Float(f64::from_sql(ty, raw)?),
        Type::NUMERIC => Value::Decimal(Decimal::from_sql(ty, raw)?),
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME => {
            Value::Text(String::from_sql(ty, raw)?)
        }
        Type::BYTEA => Value::Bytes(Vec::<u8>::from_sql(ty, raw)?),
        Type::UUID => Value::Uuid(Uuid::from_sql(ty, raw)?),
        Type::DATE => Value::Date(NaiveDate::from_sql(ty, raw)?),
        Type::TIME => Value::Time(NaiveTime::from_sql(ty, raw)?),
        Type::TIMESTAMPTZ => Value::Timestamp(DateTime::<Utc>::from_sql(ty, raw)?),
        Type::TIMESTAMP => Value::Timestamp(NaiveDateTime::from_sql(ty, raw)?.and_utc()),
        Type::JSON | Type::JSONB => Value::Json(Json::from_sql(ty, raw)?),
        Type::INT2_ARRAY => array::<i16>(ty, raw)?,
        Type::INT4_ARRAY => array::<i32>(ty, raw)?,
        Type::INT8_ARRAY => array::<i64>(ty, raw)?,
        Type::FLOAT8_ARRAY => array::<f64>(ty, raw)?,
        Type::BOOL_ARRAY => array::<bool>(ty, raw)?,
        Type::TEXT_ARRAY | Type::VARCHAR_ARRAY => array::<String>(ty, raw)?,
        Type::INET | Type::CIDR => {
            let network = postgres_protocol::types::inet_from_sql(raw)?;
            let (address, prefix) = (network.addr(), network.netmask());
            Value::Text(format!("{address}/{prefix}"))
        }
        Type::INTERVAL => interval(raw)?,
        _ if matches!(ty.kind(), Kind::Enum(_)) => {
            Value::Text(std::str::from_utf8(raw)?.to_owned())
        }
        _ if is_extended_array(ty) => {
            let values = Vec::<Option<Decoded>>::from_sql(ty, raw)?;
            let values: Vec<_> = values
                .into_iter()
                .map(|item| item.map(|value| value.0))
                .collect();
            Value::Json(serde_json::to_value(values)?)
        }
        _ => Value::Bytes(raw.to_vec()),
    })
}

fn interval(mut raw: &[u8]) -> Result<Value, WireError> {
    if raw.len() != 16 {
        return Err("invalid PostgreSQL interval length".into());
    }
    let microseconds = raw.get_i64();
    let days = raw.get_i32();
    let months = raw.get_i32();
    Ok(Value::Json(serde_json::json!({
        "months": months,
        "days": days,
        "microseconds": microseconds,
    })))
}

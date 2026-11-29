//! Compile-time checked SQL: what a database reports about a statement
//! ([`Describe`], through [`Introspect`]) and the runtime the `query!`,
//! `query_as!` and `query_scalar!` macros expand to.
//!
//! The macros check each statement against a live database or the offline
//! cache at build time, then emit a [`TypedQuery`] whose decoder reads each
//! column by index straight from the backend's rows (through
//! [`Executor::fetch_raw_each`](crate::Executor::fetch_raw_each)), without
//! a lookup by name.

use crate::cells::{Cells, RowSink};
use crate::db::Db;
use crate::error::{OrmError, QueryError};
use crate::types::DbType;
use crate::value::Value;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// `numeric` / `DECIMAL` columns.
pub type Decimal = rust_decimal::Decimal;
/// `uuid` columns.
pub type Uuid = uuid::Uuid;
/// `date` columns.
pub type Date = chrono::NaiveDate;
/// `time` columns.
pub type Time = chrono::NaiveTime;
/// `timestamptz` / `DATETIME` columns, in UTC.
pub type Timestamp = chrono::DateTime<chrono::Utc>;
/// `json` / `jsonb` columns.
pub type Json = serde_json::Value;

/// The value family a column or parameter holds, as the ORM decodes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// `bool`.
    Bool,
    /// `i64`.
    Int,
    /// `f64`.
    Float,
    /// [`Decimal`].
    Decimal,
    /// `String`.
    Text,
    /// `Vec<u8>`.
    Bytes,
    /// [`Uuid`].
    Uuid,
    /// [`Date`].
    Date,
    /// [`Time`].
    Time,
    /// [`Timestamp`].
    Timestamp,
    /// [`Json`].
    Json,
    /// Anything else, or a type the database does not report: a [`Value`].
    Unknown,
}

/// One result column of a described statement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnInfo {
    /// Column name (or alias).
    pub name: String,
    /// Value family.
    pub kind: Kind,
    /// Whether the column can be `NULL`. `false` only when proven.
    pub nullable: bool,
}

/// What a database reports about a statement, without running it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Describe {
    /// Parameter types, in placeholder order ([`Kind::Unknown`] when the
    /// database does not say, as MySQL and SQLite do not).
    pub params: Vec<Kind>,
    /// Result columns, in order; empty for a statement without rows.
    pub columns: Vec<ColumnInfo>,
}

/// A backend that can describe statements for the SQL macros.
#[async_trait]
pub trait Introspect: Send + Sync {
    /// Prepare `sql` and report its parameters and columns.
    ///
    /// # Errors
    /// The database's error for invalid SQL, or a connection error.
    async fn describe(&self, sql: &str) -> Result<Describe, OrmError>;
}

/// Decodes one row of a typed query.
pub type Decoder<R> = fn(&mut dyn Cells) -> Result<R, QueryError>;

/// A checked statement returning rows of `R`; built by `query!`,
/// `query_as!` and `query_scalar!`.
#[must_use = "a query does nothing until it is fetched"]
pub struct TypedQuery<R> {
    sql: &'static str,
    params: Vec<Value>,
    decode: Decoder<R>,
}

impl<R: Send + 'static> TypedQuery<R> {
    /// A query running `sql` with `params`, decoding rows with `decode`.
    #[doc(hidden)]
    pub fn new(sql: &'static str, params: Vec<Value>, decode: Decoder<R>) -> Self {
        Self {
            sql,
            params,
            decode,
        }
    }

    /// Every row.
    ///
    /// # Errors
    /// Backend or decode errors.
    pub async fn fetch_all(self, db: &Db) -> Result<Vec<R>, OrmError> {
        let mut sink = Collect {
            decode: self.decode,
            rows: Vec::new(),
            limit: usize::MAX,
        };
        db.raw_sql_each(self.sql, self.params, &mut sink).await?;
        Ok(sink.rows)
    }

    /// The first row, or `None`.
    ///
    /// # Errors
    /// Backend or decode errors.
    pub async fn fetch_optional(self, db: &Db) -> Result<Option<R>, OrmError> {
        let mut sink = Collect {
            decode: self.decode,
            rows: Vec::with_capacity(1),
            limit: 1,
        };
        db.raw_sql_each(self.sql, self.params, &mut sink).await?;
        Ok(sink.rows.pop())
    }

    /// The first row.
    ///
    /// # Errors
    /// [`QueryError::DoesNotExist`] without rows; backend or decode errors.
    pub async fn fetch_one(self, db: &Db) -> Result<R, OrmError> {
        self.fetch_optional(db)
            .await?
            .ok_or_else(|| QueryError::DoesNotExist.into())
    }

    /// Run the statement and return the number of rows it changed,
    /// ignoring any rows it returns.
    ///
    /// # Errors
    /// Backend errors.
    pub async fn execute(self, db: &Db) -> Result<u64, OrmError> {
        db.raw_execute(self.sql, self.params).await
    }
}

/// Collects decoded rows, stopping decoding after `limit`.
struct Collect<R> {
    decode: Decoder<R>,
    rows: Vec<R>,
    limit: usize,
}

impl<R: Send> RowSink for Collect<R> {
    fn push(&mut self, cells: &mut dyn Cells) -> Result<(), QueryError> {
        if self.rows.len() < self.limit {
            self.rows.push((self.decode)(cells)?);
        }
        Ok(())
    }
}

/// Read column `index` (named `name`) of `cells` as `T`.
///
/// # Errors
/// [`QueryError::Decode`] naming the column.
#[doc(hidden)]
pub fn read<T: DbType>(cells: &mut dyn Cells, index: usize, name: &str) -> Result<T, QueryError> {
    let mut value = Value::Null;
    if !cells.take(index, &mut value)? {
        return Err(QueryError::Decode {
            column: name.to_owned(),
            reason: "missing column".into(),
        });
    }
    T::from_value(value).map_err(|reason| QueryError::Decode {
        column: name.to_owned(),
        reason,
    })
}

/// Read column `index` as a raw [`Value`] (columns of unknown type).
///
/// # Errors
/// [`QueryError::Decode`] when the backend cannot decode the cell.
#[doc(hidden)]
pub fn read_value(cells: &mut dyn Cells, index: usize, _name: &str) -> Result<Value, QueryError> {
    let mut value = Value::Null;
    cells.take(index, &mut value)?;
    Ok(value)
}

/// A Rust value accepted for a parameter the database declared as `T`.
pub trait Param<T> {
    /// The bind value.
    fn bind(&self) -> Value;
}

impl<T: DbType> Param<T> for T {
    fn bind(&self) -> Value {
        self.to_value()
    }
}

impl<T: DbType> Param<T> for &T {
    fn bind(&self) -> Value {
        (*self).to_value()
    }
}

impl<T: DbType> Param<T> for Option<T> {
    fn bind(&self) -> Value {
        self.as_ref().map_or(Value::Null, DbType::to_value)
    }
}

impl<T: DbType> Param<T> for Option<&T> {
    fn bind(&self) -> Value {
        self.map_or(Value::Null, DbType::to_value)
    }
}

impl Param<String> for &str {
    fn bind(&self) -> Value {
        Value::Text((*self).to_owned())
    }
}

impl Param<String> for Option<&str> {
    fn bind(&self) -> Value {
        self.map_or(Value::Null, |text| Value::Text(text.to_owned()))
    }
}

impl Param<Vec<u8>> for &[u8] {
    fn bind(&self) -> Value {
        Value::Bytes(self.to_vec())
    }
}

/// Integer widths accepted for an `i64` parameter.
macro_rules! widen {
    ($($t:ty),*) => {$(
        impl Param<i64> for $t {
            fn bind(&self) -> Value {
                Value::Int(i64::from(*self))
            }
        }
    )*};
}
widen!(i8, i16, i32, u8, u16, u32);

impl Param<f64> for f32 {
    fn bind(&self) -> Value {
        Value::Float(f64::from(*self))
    }
}

/// Bind `value` for a parameter declared as `T`; a mismatched Rust type is
/// a compile error at the argument.
#[doc(hidden)]
pub fn param<T, P: Param<T> + ?Sized>(value: &P) -> Value {
    value.bind()
}

/// Bind `value` for a parameter of unknown type (MySQL and SQLite report
/// none): anything that converts into a [`Value`].
#[doc(hidden)]
pub fn any_param<T: Clone + Into<Value>>(value: &T) -> Value {
    value.clone().into()
}

//! The `Edition` model (table `editions`).

use siderite::prelude::*;
use std::{result, string};

/// Values for the `status` column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditionStatus {
    /// Stored as `Draft`.
    Draft,
    /// Stored as `Published`.
    Published,
}

impl orm::DbType for EditionStatus {
    const SQL_TYPE: orm::SqlType = orm::SqlType::Text;

    fn to_value(&self) -> orm::Value {
        let text = match self {
            Self::Draft => "Draft",
            Self::Published => "Published",
        };
        orm::Value::Text(text.to_owned())
    }

    fn from_value(value: orm::Value) -> result::Result<Self, string::String> {
        let text = <string::String as orm::DbType>::from_value(value)?;
        match text.as_str() {
            "Draft" => Ok(Self::Draft),
            "Published" => Ok(Self::Published),
            _ => Err(format!("unknown EditionStatus value: {text:?}")),
        }
    }
}

/// A row of `editions`.
#[derive(Debug, Clone, Model)]
#[model(table = "editions", ordering = ["id"])]
pub struct Edition {
    /// Database key, assigned on insert.
    #[field(primary_key, auto)]
    pub id: i64,
    /// The `book_id` column.
    pub book: orm::ForeignKey<super::book::Book>,
    /// The `companion_id` column; `None` is `NULL`.
    pub companion: Option<orm::OneToOne<crate::models::book::Book>>,
    /// The `status` column; `None` is `NULL`.
    #[field(db_default = "Draft")]
    pub status: Option<EditionStatus>,
    /// The `title` column.
    #[field(db_default = "Reader's \"pick\"=yes")]
    pub title: String,
    /// The `copies` column.
    #[field(db_default = -1)]
    pub copies: i32,
    /// The `listed` column.
    #[field(db_default = true)]
    pub listed: bool,
    /// The `rate` column; `None` is `NULL`.
    #[field(db_default = -0.10000000000000002)]
    pub rate: Option<f64>,
}

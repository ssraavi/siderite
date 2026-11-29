//! Compile-time checked SQL for siderite.
//!
//! `query!`, `query_as!`, `query_scalar!` and their `query_file*!` twins
//! check a statement against the database at build time (or the offline
//! cache in `.siderite/`), then expand to a [`TypedQuery`] whose rows
//! decode by column index with the types the database reported:
//!
//! ```ignore
//! let todo = siderite::query!("SELECT id, title FROM todos WHERE id = ?", id)
//!     .fetch_one(&db)
//!     .await?;
//! println!("{}: {}", todo.id, todo.title);
//! ```
//!
//! - `db = "alias"` checks against `SIDERITE_DATABASE_URL_<ALIAS>`;
//!   `dbs = ["a", "b"]` checks against multiple databases and requires
//!   compatible parameter and column types.
//! - `#[sql_query("...")]` generates fields and `fetch_*` methods on a
//!   named struct.
//! - `sql!("... :id ...", id)` translates neutral `:name` placeholders to
//!   `$n` / `?` at compile time and returns a [`DialectQuery`].
//! - `*_unchecked!` skips database introspection and checks placeholder
//!   arity only.
//!
//! [`TypedQuery`]: siderite_orm::typed::TypedQuery
//! [`DialectQuery`]: siderite_orm::typed::DialectQuery
#![forbid(unsafe_code)]

mod cache;
mod columns;
mod dialect;
mod expand;
mod input;
mod item_query;
mod multi;

use proc_macro::TokenStream;

/// A checked query whose rows are an anonymous `Record` struct, one field
/// per column.
#[proc_macro]
pub fn query(input: TokenStream) -> TokenStream {
    expand::query(input.into()).into()
}

/// A checked query whose rows decode into the given struct, field by
/// column name: `query_as!(Todo, "SELECT id, title FROM todos")`.
#[proc_macro]
pub fn query_as(input: TokenStream) -> TokenStream {
    expand::query_as(input.into()).into()
}

/// A checked query of one column, whose rows are that column's values.
#[proc_macro]
pub fn query_scalar(input: TokenStream) -> TokenStream {
    expand::query_scalar(input.into()).into()
}

/// As [`query!`], reading the SQL statement from a file relative to
/// `CARGO_MANIFEST_DIR`.
#[proc_macro]
pub fn query_file(input: TokenStream) -> TokenStream {
    expand::query_file(input.into()).into()
}

/// As [`query_as!`], reading the SQL statement from a file relative to
/// `CARGO_MANIFEST_DIR`.
#[proc_macro]
pub fn query_file_as(input: TokenStream) -> TokenStream {
    expand::query_file_as(input.into()).into()
}

/// As [`query_scalar!`], reading the SQL statement from a file relative to
/// `CARGO_MANIFEST_DIR`.
#[proc_macro]
pub fn query_file_scalar(input: TokenStream) -> TokenStream {
    expand::query_file_scalar(input.into()).into()
}

/// Unchecked raw query (arity-checked only), decoding rows as [`Row`].
///
/// [`Row`]: siderite_orm::Row
#[proc_macro]
pub fn query_unchecked(input: TokenStream) -> TokenStream {
    expand::query_unchecked(input.into()).into()
}

/// Unchecked query (arity-checked only), decoding into a `Model` or
/// `FromValues` type.
#[proc_macro]
pub fn query_as_unchecked(input: TokenStream) -> TokenStream {
    expand::query_as_unchecked(input.into()).into()
}

/// Unchecked single-column query (arity-checked only), decoding column 0
/// into the inferred `DbType`.
#[proc_macro]
pub fn query_scalar_unchecked(input: TokenStream) -> TokenStream {
    expand::query_scalar_unchecked(input.into()).into()
}

/// As [`query_unchecked!`], reading the SQL from a file relative to
/// `CARGO_MANIFEST_DIR`.
#[proc_macro]
pub fn query_file_unchecked(input: TokenStream) -> TokenStream {
    expand::query_file_unchecked(input.into()).into()
}

/// As [`query_as_unchecked!`], reading the SQL from a file relative to
/// `CARGO_MANIFEST_DIR`.
#[proc_macro]
pub fn query_file_as_unchecked(input: TokenStream) -> TokenStream {
    expand::query_file_as_unchecked(input.into()).into()
}

/// As [`query_scalar_unchecked!`], reading the SQL from a file relative to
/// `CARGO_MANIFEST_DIR`.
#[proc_macro]
pub fn query_file_scalar_unchecked(input: TokenStream) -> TokenStream {
    expand::query_file_scalar_unchecked(input.into()).into()
}

/// Compile-time item form of [`query!`]: generates result fields (on a
/// unit or empty struct) and `query` / `fetch_all` / `fetch_one` /
/// `fetch_optional` / `execute` methods.
#[proc_macro_attribute]
pub fn sql_query(args: TokenStream, item: TokenStream) -> TokenStream {
    item_query::expand(args.into(), item.into()).into()
}

/// Compile-time multi-dialect SQL: translates neutral `:name`
/// placeholders into `$1` (PostgreSQL) and `?` (MySQL/SQLite) with zero
/// runtime SQL parsing.
#[proc_macro]
pub fn sql(input: TokenStream) -> TokenStream {
    dialect::expand(input.into()).into()
}

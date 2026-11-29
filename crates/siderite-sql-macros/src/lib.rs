//! Compile-time checked SQL for siderite.
//!
//! `query!`, `query_as!` and `query_scalar!` check a statement against the
//! database at build time (or the offline cache in `.siderite/`), then
//! expand to a [`TypedQuery`] whose rows decode by column index with the
//! types the database reported:
//!
//! ```ignore
//! let todo = siderite::query!("SELECT id, title FROM todos WHERE id = ?", id)
//!     .fetch_one(&db)
//!     .await?;
//! println!("{}: {}", todo.id, todo.title);
//! ```
//!
//! - Arguments are checked against the parameter types the database
//!   reports (PostgreSQL does; MySQL and SQLite report none).
//! - Columns are `Option<T>` unless the database proves them `NOT NULL`;
//!   override in the alias: `AS "id!"`, `AS "note?"`, `AS "at: Timestamp"`.
//! - `db = "alias"` checks against `SIDERITE_DATABASE_URL_<ALIAS>`.
//!
//! The database comes from `SIDERITE_DATABASE_URL` or `DATABASE_URL`;
//! with none (or `SIDERITE_OFFLINE=true`) the offline cache written by
//! `siderite sql prepare` is used. Live checks need the `sqlite`,
//! `postgres` or `mysql` feature.
//!
//! [`TypedQuery`]: https://docs.rs/siderite-orm/latest/siderite_orm/typed/struct.TypedQuery.html
#![forbid(unsafe_code)]

mod cache;
mod columns;
mod expand;
mod input;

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

//! `siderite-backends`: query compilers and database adapters.
//!
//! * [`sql`] compiles a [`QueryPlan`](siderite_orm::QueryPlan) into
//!   parameterised SQL for a [`Dialect`](sql::Dialect). Values are **always**
//!   bound, never interpolated.
//! * [`sqlite`] (feature `sqlite-native`, default) runs plans on SQLite in
//!   process through rusqlite.
//! * `postgres` (feature `postgres-native`) runs them through
//!   tokio-postgres.
//! * `mysql` (feature `mysql-native`) runs them through mysql_async.
//!
//! The features `sqlite`, `postgres` and `mysql`, which once selected
//! SQLx-based backends, are aliases of the native ones.
//! * `mongodb` (feature `mongodb`) compiles the supported plan subset to
//!   filters and aggregation pipelines.
//! * [`any`] connects the SQL backend a database URL names.
//! * `redis` (feature `redis`) is a key/hash/set store
//!   (`redis::RedisStore`), not a QuerySet backend.
#![forbid(unsafe_code)]

pub mod any;

#[cfg(feature = "mongodb")]
pub mod mongodb;
#[cfg(feature = "mysql-native")]
pub mod mysql;
#[cfg(feature = "postgres-native")]
pub mod postgres;
#[cfg(feature = "redis")]
pub mod redis;
#[cfg(any(
    feature = "sqlite-native",
    feature = "postgres-native",
    feature = "mysql-native"
))]
mod results;
pub mod sql;
#[cfg(any(
    feature = "sqlite-native",
    feature = "postgres-native",
    feature = "mysql-native"
))]
mod sql_text;
#[cfg(feature = "sqlite-native")]
pub mod sqlite;
#[cfg(any(feature = "sqlite-native", feature = "postgres-native"))]
mod url_query;

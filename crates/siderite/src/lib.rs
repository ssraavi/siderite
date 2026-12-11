//! siderite: a batteries-included, type-driven web framework.
//!
//! ```no_run
//! use siderite::prelude::*;
//!
//! async fn index() -> PlainText<&'static str> {
//!     PlainText("hello")
//! }
//!
//! # async fn run() -> Result<(), ServerError> {
//! App::new().route("/", get(index)).run("0.0.0.0:8000").await
//! # }
//! ```
#![forbid(unsafe_code)]

#[cfg(feature = "cache")]
pub use siderite_cache as cache;
pub use siderite_config as config;
pub use siderite_core::*;
pub use siderite_macros::{
    Model, Schema, Validate, delete, get, head, model_hooks, options, patch, post, put, receiver,
    routes, ws,
};
pub use siderite_openapi as openapi;
#[cfg(feature = "orm")]
pub use siderite_sql_macros::query_file_as_unchecked;
#[cfg(feature = "orm")]
pub use siderite_sql_macros::query_file_scalar_unchecked;
#[cfg(feature = "orm")]
pub use siderite_sql_macros::{query, query_as, query_scalar};
#[cfg(feature = "orm")]
pub use siderite_sql_macros::{query_as_unchecked, query_scalar_unchecked};
#[cfg(feature = "orm")]
pub use siderite_sql_macros::{query_file, query_file_as, query_file_scalar};
#[cfg(feature = "orm")]
pub use siderite_sql_macros::{query_file_unchecked, query_unchecked};
#[cfg(feature = "orm")]
pub use siderite_sql_macros::{sql, sql_query};

/// The ORM, plus the column-type crates (`chrono`, `uuid`, `rust_decimal`) its
/// field types come from.
#[cfg(feature = "orm")]
pub mod orm {
    pub use siderite_orm::*;
    pub use {chrono, rust_decimal, uuid};
}
pub use siderite_validation as validation;

/// Everything needed to write a typical application.
pub mod prelude {
    #[cfg(feature = "orm")]
    pub use crate::orm;
    pub use chrono::{DateTime, Utc};
    pub use serde::{Deserialize, Serialize};
    #[cfg(feature = "forms")]
    pub use siderite_core::Form;
    pub use siderite_core::{
        ApiError, ApiResult, App, BackgroundTaskError, BackgroundTaskLimits, BackgroundTasks,
        Cached, Cookies, Dependency, Depends, FromRequest, FromRequestParts, Header, Html,
        IntoResponse, Json, MethodRouter, NoContent, Path, PlainText, Provided, Query, Redirect,
        ResolveContext, Resource, Route, ServerError, State, WithStatus, delete, get, head,
        options, patch, post, put,
    };
    #[cfg(feature = "ws")]
    pub use siderite_core::{Message, WebSocket, WebSocketUpgrade};
    pub use siderite_macros::{
        Model, Schema, Validate, delete, get, head, model_hooks, options, patch, post, put, routes,
        ws,
    };
    #[cfg(feature = "orm")]
    pub use siderite_orm::{
        Db, DbType, Expr, Field, ForeignKey, Model, ModelOps, OneToOne, OrmError, QuerySet, Related,
    };
    pub use siderite_validation::{Change, FieldsSet};
    pub use siderite_validation::{
        Schema, SchemaObject, SchemaRegistry, Validate, ValidationError, ValidationResult,
    };
}

/// Support code for macro expansions. Not part of the public API.
#[doc(hidden)]
pub mod __private;

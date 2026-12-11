//! Pick a backend at runtime from a database URL.
//!
//! The URL scheme (matched in any letter case) selects the backend; the
//! build must enable its feature:
//!
//! | Scheme | Backend | Feature |
//! |---|---|---|
//! | `sqlite:` | `NativeSqliteBackend` | `sqlite-native` |
//! | `postgres://`, `postgresql://` | `NativePgBackend` | `postgres-native` |
//! | `mysql://`, `mariadb://` | `NativeMySqlBackend` | `mysql-native` |
//! | `mongodb://`, `mongodb+srv://` | `MongoBackend` | `mongodb` |
//!
//! Every backend still compiles plans for its own dialect, so a
//! [`QuerySet`](siderite_orm::QuerySet) runs unchanged on any of them.
//! Raw SQL is passed through as written. `?` is also a PostgreSQL JSON
//! operator, so placeholders are rewritten only when
//! [`AnyOptions::rewrite_placeholders`] is set.
//!
//! With that flag, a raw statement may use bare `?` or `$n`. PostgreSQL
//! receives `$1`, `$2`, ... and SQLite and MySQL receive `?`, with binds
//! reordered to match `$n`. Every bound parameter must be referenced by
//! some `$n`. Strings, comments, identifiers and dollar quotes are left
//! alone. On PostgreSQL, `@?`, `?|` and `?&` stay operators. A statement
//! that already mixes `$n` with a bare `?` is left unchanged on
//! PostgreSQL and rejected on SQLite and MySQL. Plans, scripts and the
//! typed SQL macros ([`sql!`](siderite_orm::typed::DialectQuery),
//! `query!` and friends) already target the connected dialect and are
//! never rewritten.
//!
//! Error messages name the scheme only, never the URL, which may hold a
//! password.

mod rewrite;
mod wrap;

type Opened = Result<Db, AnyError>;

use siderite_orm::typed::Introspect;
use siderite_orm::{Backend, BackendError, BackendKind, Db};
use std::fmt;
use std::sync::Arc;

/// Why [`connect`] did not return a backend.
#[derive(Debug)]
pub enum AnyError {
    /// The URL has no `scheme:` prefix.
    NoScheme,
    /// The scheme names no backend for this operation.
    Unsupported {
        /// The scheme, lowercased.
        scheme: String,
    },
    /// The backend exists but this build lacks its feature.
    Disabled {
        /// The backend the scheme names.
        kind: BackendKind,
        /// The `siderite-backends` feature that enables it.
        feature: &'static str,
    },
    /// The backend refused the connection.
    Backend(BackendError),
}

impl fmt::Display for AnyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoScheme => f.write_str(
                "database URL has no scheme (expected sqlite:, postgres://, \
                 mysql:// or mongodb://)",
            ),
            Self::Unsupported { scheme } => write!(
                f,
                "unsupported database URL scheme `{scheme}` (expected \
                 sqlite:, postgres:// or mysql://)"
            ),
            Self::Disabled { kind, feature } => write!(
                f,
                "{kind:?} URLs need siderite-backends built with the \
                 `{feature}` feature"
            ),
            Self::Backend(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for AnyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Backend(error) => Some(error),
            _ => None,
        }
    }
}

impl From<BackendError> for AnyError {
    fn from(error: BackendError) -> Self {
        Self::Backend(error)
    }
}

/// The lowercased scheme of `url`, if it has a valid one (RFC 3986:
/// a letter, then letters, digits, `+`, `-` or `.`).
///
/// Args:
///     url: Database URL.
///
/// Returns:
///     The scheme without its `:`.
#[must_use]
pub fn url_scheme(url: &str) -> Option<String> {
    let (scheme, _) = url.split_once(':')?;
    let mut chars = scheme.chars();
    let first = chars.next()?;
    let valid = first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    valid.then(|| scheme.to_ascii_lowercase())
}

/// The backend kind `url`'s scheme names, SQL or not.
///
/// Args:
///     url: Database URL.
///
/// Returns:
///     The kind, or `None` for an unknown or missing scheme.
#[must_use]
pub fn backend_kind(url: &str) -> Option<BackendKind> {
    match url_scheme(url)?.as_str() {
        "sqlite" => Some(BackendKind::Sqlite),
        "postgres" | "postgresql" => Some(BackendKind::Postgres),
        "mysql" | "mariadb" => Some(BackendKind::MySql),
        "mongodb" | "mongodb+srv" => Some(BackendKind::MongoDb),
        "redis" | "rediss" => Some(BackendKind::Redis),
        _ => None,
    }
}

/// Options for [`connect_with`] and [`connect_backend_with`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AnyOptions {
    /// Rewrite raw-SQL `?` and `$n` to the connected dialect.
    ///
    /// Off by default. See the module docs for what is and is not
    /// rewritten. Compiled plans and scripts are never scanned.
    pub rewrite_placeholders: bool,
}

/// Connect the backend `url` names.
///
/// Raw SQL is not rewritten. Use [`connect_backend_with`] to opt in.
///
/// Args:
///     url: `sqlite:`, `postgres://` or `mysql://` URL.
///
/// Returns:
///     The backend, shared.
///
/// # Errors
/// [`AnyError`]: no or unknown scheme, a backend this build lacks, or the
/// backend's connection error.
pub async fn connect_backend(url: &str) -> Result<Arc<dyn Backend>, AnyError> {
    connect_backend_with(url, AnyOptions::default()).await
}

/// [`connect_backend`] with [`AnyOptions`].
///
/// Args:
///     url: `sqlite:`, `postgres://`, `mysql://` or `mongodb://` URL.
///     options: Placeholder rewriting. Other connection settings stay
///         on each backend's own options.
///
/// Returns:
///     The backend, shared. With rewriting on, SQLite, PostgreSQL and
///     MySQL are wrapped. MongoDB is returned as connected.
///
/// # Errors
/// As [`connect_backend`].
pub async fn connect_backend_with(
    url: &str,
    options: AnyOptions,
) -> Result<Arc<dyn Backend>, AnyError> {
    let backend = open(url).await?;
    let sql = matches!(
        backend.capabilities().kind,
        BackendKind::Sqlite | BackendKind::Postgres | BackendKind::MySql
    );
    if options.rewrite_placeholders && sql {
        Ok(wrap::wrap(backend))
    } else {
        Ok(backend)
    }
}

/// Open `url` with no placeholder rewriting.
async fn open(url: &str) -> Result<Arc<dyn Backend>, AnyError> {
    let Some(scheme) = url_scheme(url) else {
        return Err(AnyError::NoScheme);
    };
    match backend_kind(url) {
        Some(BackendKind::Sqlite) => sqlite(url).await,
        Some(BackendKind::Postgres) => postgres(url).await,
        Some(BackendKind::MySql) => mysql(url).await,
        Some(BackendKind::MongoDb) => mongo(url).await,
        _ => Err(AnyError::Unsupported { scheme }),
    }
}

/// [`connect_backend`], wrapped in a [`Db`].
///
/// Raw SQL is not rewritten. Use [`connect_with`] to opt in.
///
/// # Errors
/// As [`connect_backend`].
pub async fn connect(url: &str) -> Result<Db, AnyError> {
    connect_with(url, AnyOptions::default()).await
}

/// [`connect`] with [`AnyOptions`].
///
/// Args:
///     url: `sqlite:`, `postgres://` or `mysql://` URL.
///     options: See [`connect_backend_with`].
///
/// Returns:
///     The database handle.
///
/// # Errors
/// As [`connect_backend`].
pub async fn connect_with(url: &str, options: AnyOptions) -> Opened {
    connect_backend_with(url, options).await.map(Db::from_arc)
}

/// A native backend that can describe statements for the SQL macros, for
/// the database `url` names.
///
/// Args:
///     url: `sqlite:`, `postgres://` or `mysql://` URL.
///
/// Returns:
///     The kind of database and its introspector.
///
/// # Errors
/// [`AnyError`]: no or unknown scheme, a native backend this build lacks
/// (only native backends describe), or a connection error.
pub async fn introspector(url: &str) -> Result<(BackendKind, Arc<dyn Introspect>), AnyError> {
    let Some(scheme) = url_scheme(url) else {
        return Err(AnyError::NoScheme);
    };
    match backend_kind(url) {
        Some(kind @ BackendKind::Sqlite) => Ok((kind, sqlite_describer(url).await?)),
        Some(kind @ BackendKind::Postgres) => Ok((kind, postgres_describer(url).await?)),
        Some(kind @ BackendKind::MySql) => Ok((kind, mysql_describer(url).await?)),
        _ => Err(AnyError::Unsupported { scheme }),
    }
}

/// Whether this build can open `kind` through [`connect`]: its feature
/// (`sqlite-native`, `postgres-native`, `mysql-native` or `mongodb`) is
/// on. Other kinds are not opened by [`connect`] and report `true`.
#[must_use]
pub const fn enabled(kind: BackendKind) -> bool {
    let sqlite = cfg!(feature = "sqlite-native");
    let postgres = cfg!(feature = "postgres-native");
    let mysql = cfg!(feature = "mysql-native");
    let mongodb = cfg!(feature = "mongodb");
    match kind {
        BackendKind::Sqlite => sqlite,
        BackendKind::Postgres => postgres,
        BackendKind::MySql => mysql,
        BackendKind::MongoDb => mongodb,
        _ => true,
    }
}

type Describer = Result<Arc<dyn Introspect>, AnyError>;

#[cfg(feature = "sqlite-native")]
async fn sqlite_describer(url: &str) -> Describer {
    use crate::sqlite::native::NativeSqliteBackend;
    Ok(Arc::new(NativeSqliteBackend::connect(url).await?))
}

#[cfg(not(feature = "sqlite-native"))]
async fn sqlite_describer(_url: &str) -> Describer {
    Err(AnyError::Disabled {
        kind: BackendKind::Sqlite,
        feature: "sqlite-native",
    })
}

#[cfg(feature = "postgres-native")]
async fn postgres_describer(url: &str) -> Describer {
    use crate::postgres::native::NativePgBackend;
    Ok(Arc::new(NativePgBackend::connect(url).await?))
}

#[cfg(not(feature = "postgres-native"))]
async fn postgres_describer(_url: &str) -> Describer {
    Err(AnyError::Disabled {
        kind: BackendKind::Postgres,
        feature: "postgres-native",
    })
}

#[cfg(feature = "mysql-native")]
async fn mysql_describer(url: &str) -> Describer {
    use crate::mysql::native::NativeMySqlBackend;
    Ok(Arc::new(NativeMySqlBackend::connect(url).await?))
}

#[cfg(not(feature = "mysql-native"))]
async fn mysql_describer(_url: &str) -> Describer {
    Err(AnyError::Disabled {
        kind: BackendKind::MySql,
        feature: "mysql-native",
    })
}

#[cfg(feature = "sqlite-native")]
async fn sqlite(url: &str) -> Result<Arc<dyn Backend>, AnyError> {
    use crate::sqlite::native::NativeSqliteBackend;
    Ok(Arc::new(NativeSqliteBackend::connect(url).await?))
}

#[cfg(not(feature = "sqlite-native"))]
async fn sqlite(_url: &str) -> Result<Arc<dyn Backend>, AnyError> {
    Err(disabled(BackendKind::Sqlite, "sqlite-native"))
}

#[cfg(feature = "postgres-native")]
async fn postgres(url: &str) -> Result<Arc<dyn Backend>, AnyError> {
    use crate::postgres::native::NativePgBackend;
    Ok(Arc::new(NativePgBackend::connect(url).await?))
}

#[cfg(not(feature = "postgres-native"))]
async fn postgres(_url: &str) -> Result<Arc<dyn Backend>, AnyError> {
    Err(disabled(BackendKind::Postgres, "postgres-native"))
}

#[cfg(feature = "mysql-native")]
async fn mysql(url: &str) -> Result<Arc<dyn Backend>, AnyError> {
    use crate::mysql::native::NativeMySqlBackend;
    Ok(Arc::new(NativeMySqlBackend::connect(url).await?))
}

#[cfg(not(feature = "mysql-native"))]
async fn mysql(_url: &str) -> Result<Arc<dyn Backend>, AnyError> {
    Err(disabled(BackendKind::MySql, "mysql-native"))
}

#[cfg(not(all(
    feature = "sqlite-native",
    feature = "postgres-native",
    feature = "mysql-native",
    feature = "mongodb"
)))]
fn disabled(kind: BackendKind, feature: &'static str) -> AnyError {
    AnyError::Disabled { kind, feature }
}

#[cfg(feature = "mongodb")]
async fn mongo(url: &str) -> Result<Arc<dyn Backend>, AnyError> {
    use crate::mongodb::MongoBackend;
    use mongodb::{Client, options::ClientOptions};

    let options = ClientOptions::parse(url)
        .await
        .map_err(|error| BackendError::Connection(error.to_string()))?;
    let database = options
        .default_database
        .clone()
        .ok_or_else(|| BackendError::Connection("MongoDB URLs must name a database".into()))?;
    let client = Client::with_options(options)
        .map_err(|error| BackendError::Connection(error.to_string()))?;
    Ok(Arc::new(
        MongoBackend::connect_client(client, &database).await?,
    ))
}

#[cfg(not(feature = "mongodb"))]
async fn mongo(_url: &str) -> Result<Arc<dyn Backend>, AnyError> {
    Err(disabled(BackendKind::MongoDb, "mongodb"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn schemes_select_backends() {
        let cases = [
            ("sqlite::memory:", Some(BackendKind::Sqlite)),
            ("SQLITE://a.db", Some(BackendKind::Sqlite)),
            ("postgres://h/db", Some(BackendKind::Postgres)),
            ("postgresql://h/db", Some(BackendKind::Postgres)),
            ("mysql://h/db", Some(BackendKind::MySql)),
            ("mariadb://h/db", Some(BackendKind::MySql)),
            ("mongodb+srv://h", Some(BackendKind::MongoDb)),
            ("redis://h", Some(BackendKind::Redis)),
            ("ftp://h", None),
            ("no-scheme", None),
            ("1bad://x", None),
        ];
        for (url, kind) in cases {
            assert_eq!(backend_kind(url), kind, "{url}");
        }
    }

    #[tokio::test]
    async fn refusals_name_the_scheme_only() {
        let message =
            |url: &'static str| async move { connect(url).await.err().map(|e| e.to_string()) };
        assert_eq!(
            message("ftp://user:secret@h").await.as_deref(),
            Some(
                "unsupported database URL scheme `ftp` (expected sqlite:, \
                 postgres:// or mysql://)"
            )
        );
        assert!(matches!(
            connect("no-scheme").await,
            Err(AnyError::NoScheme)
        ));
        assert!(matches!(
            connect("redis://h").await,
            Err(AnyError::Unsupported { .. })
        ));
    }

    #[test]
    fn placeholder_rewriting_is_off_by_default() {
        assert!(!AnyOptions::default().rewrite_placeholders);
    }

    #[cfg(feature = "sqlite-native")]
    #[tokio::test]
    async fn sqlite_urls_connect() -> Result<(), AnyError> {
        let db = connect("sqlite::memory:").await?;
        assert_eq!(db.capabilities().kind, BackendKind::Sqlite);
        Ok(())
    }

    #[cfg(feature = "sqlite-native")]
    #[tokio::test]
    async fn rewritten_raw_sql_accepts_either_placeholder() {
        use siderite_orm::{OrmError, QueryError, Value, params};

        let db = connect_with("sqlite::memory:", rewriting())
            .await
            .unwrap_or_else(|err| panic!("{err}"));
        let create = concat!(
            "CREATE TABLE names ",
            "(id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
        );
        db.execute_script(create).await.unwrap();
        db.raw_execute(
            "INSERT INTO names (id, name) VALUES (?, ?)",
            params![1_i64, "ann"],
        )
        .await
        .unwrap();
        let swapped = db
            .raw_sql(
                "SELECT $2, $1 FROM names WHERE id = $1",
                params![1_i64, "via-dollar"],
            )
            .await
            .unwrap();
        assert_eq!(text_at(&swapped, 0), "via-dollar");
        assert_eq!(text_at(&swapped, 1), "1");
        let mixed = db
            .raw_sql("SELECT $1, ?", params![1_i64, 2_i64])
            .await
            .unwrap_err();
        assert!(
            matches!(mixed, OrmError::Query(QueryError::InvalidPlan(_))),
            "{mixed}"
        );
        db.transaction(|tx| async move {
            tx.raw_execute(
                "INSERT INTO names (id, name) VALUES ($1, $2)",
                params![2_i64, "bea"],
            )
            .await?;
            Ok::<(), OrmError>(())
        })
        .await
        .unwrap();
        let name = db
            .raw_sql("SELECT name FROM names WHERE id = ?", params![2_i64])
            .await
            .unwrap();
        assert_eq!(text_at(&name, 0), "bea");
        let mismatch = db
            .raw_execute(
                "INSERT INTO names (id, name) VALUES ($1, $2)",
                params![3_i64],
            )
            .await;
        assert!(mismatch.is_err());
        let count = db
            .raw_sql("SELECT COUNT(*) FROM names", vec![])
            .await
            .unwrap();
        assert_eq!(count.scalar(), Some(&Value::Int(2)));
    }

    #[cfg(feature = "sqlite-native")]
    fn rewriting() -> AnyOptions {
        AnyOptions {
            rewrite_placeholders: true,
        }
    }

    #[cfg(feature = "sqlite-native")]
    fn text_at(result: &siderite_orm::QueryResult, index: usize) -> String {
        match result.rows[0].column_at(index).map(|(_, value)| value) {
            Some(siderite_orm::Value::Text(text)) => text.clone(),
            Some(siderite_orm::Value::Int(n)) => n.to_string(),
            other => panic!("column {index}: {other:?}"),
        }
    }
}

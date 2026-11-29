//! Pick a SQL backend at runtime from a database URL: the counterpart of
//! SQLx's `AnyPool`.
//!
//! The URL scheme selects the backend, and the fastest driver the build has
//! serves it:
//!
//! | Scheme | Backend |
//! |---|---|
//! | `sqlite:` | `NativeSqliteBackend` (`sqlite-native`), else `SqliteBackend` (`sqlite`) |
//! | `postgres://`, `postgresql://` | `NativePgBackend` (`postgres-native`), else `PgBackend` (`postgres`) |
//! | `mysql://`, `mariadb://` | `NativeMySqlBackend` (`mysql-native`), else `MySqlBackend` (`mysql`) |
//!
//! Every backend still compiles plans for its own dialect, so a
//! [`QuerySet`](siderite_orm::QuerySet) runs unchanged on any of them. Raw
//! SQL is passed through as written: placeholders are not rewritten (`?` is
//! also a PostgreSQL JSON operator).
//!
//! Error messages name the scheme only, never the URL, which may hold a
//! password.

use siderite_orm::typed::Introspect;
use siderite_orm::{Backend, BackendError, BackendKind, Db};
use std::fmt;
use std::sync::Arc;

/// Why [`connect`] did not return a backend.
#[derive(Debug)]
pub enum AnyError {
    /// The URL has no `scheme:` prefix.
    NoScheme,
    /// The scheme names no SQL backend.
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
                "database URL has no scheme (expected sqlite:, postgres:// or \
                 mysql://)",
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

/// Connect the SQL backend `url` names.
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
    let Some(scheme) = url_scheme(url) else {
        return Err(AnyError::NoScheme);
    };
    match backend_kind(url) {
        Some(BackendKind::Sqlite) => sqlite(url).await,
        Some(BackendKind::Postgres) => postgres(url).await,
        Some(BackendKind::MySql) => mysql(url).await,
        _ => Err(AnyError::Unsupported { scheme }),
    }
}

/// [`connect_backend`], wrapped in a [`Db`].
///
/// # Errors
/// As [`connect_backend`].
pub async fn connect(url: &str) -> Result<Db, AnyError> {
    connect_backend(url).await.map(Db::from_arc)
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

#[cfg(all(feature = "sqlite", not(feature = "sqlite-native")))]
async fn sqlite(url: &str) -> Result<Arc<dyn Backend>, AnyError> {
    Ok(Arc::new(crate::sqlite::SqliteBackend::connect(url).await?))
}

#[cfg(not(any(feature = "sqlite", feature = "sqlite-native")))]
async fn sqlite(_url: &str) -> Result<Arc<dyn Backend>, AnyError> {
    Err(disabled(BackendKind::Sqlite, "sqlite-native"))
}

#[cfg(feature = "postgres-native")]
async fn postgres(url: &str) -> Result<Arc<dyn Backend>, AnyError> {
    use crate::postgres::native::NativePgBackend;
    Ok(Arc::new(NativePgBackend::connect(url).await?))
}

#[cfg(all(feature = "postgres", not(feature = "postgres-native")))]
async fn postgres(url: &str) -> Result<Arc<dyn Backend>, AnyError> {
    Ok(Arc::new(crate::postgres::PgBackend::connect(url).await?))
}

#[cfg(not(any(feature = "postgres", feature = "postgres-native")))]
async fn postgres(_url: &str) -> Result<Arc<dyn Backend>, AnyError> {
    Err(disabled(BackendKind::Postgres, "postgres-native"))
}

#[cfg(feature = "mysql-native")]
async fn mysql(url: &str) -> Result<Arc<dyn Backend>, AnyError> {
    use crate::mysql::native::NativeMySqlBackend;
    Ok(Arc::new(NativeMySqlBackend::connect(url).await?))
}

#[cfg(all(feature = "mysql", not(feature = "mysql-native")))]
async fn mysql(url: &str) -> Result<Arc<dyn Backend>, AnyError> {
    Ok(Arc::new(crate::mysql::MySqlBackend::connect(url).await?))
}

#[cfg(not(any(feature = "mysql", feature = "mysql-native")))]
async fn mysql(_url: &str) -> Result<Arc<dyn Backend>, AnyError> {
    Err(disabled(BackendKind::MySql, "mysql-native"))
}

#[cfg(not(all(
    any(feature = "sqlite", feature = "sqlite-native"),
    any(feature = "postgres", feature = "postgres-native"),
    any(feature = "mysql", feature = "mysql-native")
)))]
fn disabled(kind: BackendKind, feature: &'static str) -> AnyError {
    AnyError::Disabled { kind, feature }
}

#[cfg(test)]
mod tests {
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

    #[cfg(any(feature = "sqlite", feature = "sqlite-native"))]
    #[tokio::test]
    async fn sqlite_urls_connect() -> Result<(), AnyError> {
        let db = connect("sqlite::memory:").await?;
        assert_eq!(db.capabilities().kind, BackendKind::Sqlite);
        Ok(())
    }
}

//! Open a [`Db`] from a database URL.
//!
//! The URL scheme picks the backend: `sqlite:`, `postgres://` (feature
//! `postgres`) or `mysql://` (feature `mysql`). Error messages name the
//! scheme only, never the URL, which may hold a password.

use siderite_backends::any::{self, AnyError};
pub use siderite_backends::any::{backend_kind, url_scheme};
use siderite_migrations::MigrationError;
use siderite_orm::{BackendKind, Db, OrmError};

/// The file path of a `sqlite:` URL, unless it is in memory.
pub(crate) fn sqlite_path(url: &str) -> Option<&str> {
    let rest = url.split_once(':').map_or("", |(_, rest)| rest);
    let rest = rest.trim_start_matches("//");
    let path = rest.split('?').next().unwrap_or_default();
    (!path.is_empty() && path != ":memory:").then_some(path)
}

/// Open the database `url` names through [`any::connect`].
///
/// Args:
///     url: `sqlite:`, `postgres://` or `mysql://` URL.
///
/// Returns:
///     The database handle.
///
/// # Errors
/// A usage error naming the scheme (never the URL) for an unknown scheme
/// or a backend this CLI was built without; the backend's error otherwise.
pub async fn connect_url(url: &str) -> Result<Db, MigrationError> {
    any::connect(url).await.map_err(map_error)
}

/// A connection error as a [`MigrationError`] that never holds the URL.
fn map_error(error: AnyError) -> MigrationError {
    match error {
        AnyError::Backend(error) => OrmError::from(error).into(),
        AnyError::Disabled { kind, .. } => MigrationError::usage(match kind {
            BackendKind::Sqlite => {
                "SQLite URLs require siderite-cli built with \
                 `--features sqlite`"
            }
            BackendKind::Postgres => {
                "PostgreSQL URLs require siderite-cli built with \
                 `--features postgres`"
            }
            BackendKind::MySql => {
                "MySQL URLs require siderite-cli built with \
                 `--features mysql`"
            }
            BackendKind::MongoDb => {
                "MongoDB URLs require siderite-cli built with `--features \
                    mongodb`"
            }
            _ => "this database URL scheme is not built into siderite-cli",
        }),
        other => MigrationError::usage(other.to_string()),
    }
}

/// An in-memory SQLite database (feature `sqlite`).
///
/// `makemigrations` and `squashmigrations` no longer need one: they run
/// through [`siderite_migrations::cli::run_offline`].
///
/// # Errors
/// A connection failure.
#[cfg(feature = "sqlite")]
pub async fn scratch_db() -> Result<Db, MigrationError> {
    connect_url("sqlite::memory:").await
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn schemes_select_backends() {
        assert_eq!(backend_kind("sqlite::memory:"), Some(BackendKind::Sqlite));
        assert_eq!(backend_kind("SQLITE://a.db"), Some(BackendKind::Sqlite));
        assert_eq!(backend_kind("postgres://h/db"), Some(BackendKind::Postgres));
        assert_eq!(
            backend_kind("postgresql://h/db"),
            Some(BackendKind::Postgres)
        );
        assert_eq!(backend_kind("mysql://h/db"), Some(BackendKind::MySql));
        assert_eq!(backend_kind("mongodb+srv://h"), Some(BackendKind::MongoDb));
        assert_eq!(backend_kind("redis://h"), Some(BackendKind::Redis));
        assert_eq!(backend_kind("ftp://h"), None);
        assert_eq!(backend_kind("no-scheme"), None);
        assert_eq!(backend_kind("1bad://x"), None);
    }

    #[tokio::test]
    async fn sqlite_connects() {
        let db = connect_url("sqlite::memory:").await.unwrap();
        assert_eq!(db.capabilities().kind, BackendKind::Sqlite);
    }

    #[tokio::test]
    async fn unknown_scheme_error_hides_the_url() {
        let err = connect_url("ftp://user:hunter2@host/db").await.unwrap_err();
        let text = err.to_string();
        assert!(
            text.contains("unsupported database URL scheme `ftp`"),
            "{text}"
        );
        assert!(!text.contains("hunter2"), "{text}");
        assert!(!text.contains("host"), "{text}");
    }

    #[tokio::test]
    async fn missing_scheme_is_a_usage_error() {
        let err = connect_url("just-a-secret").await.unwrap_err();
        let text = err.to_string();
        assert!(text.contains("no scheme"), "{text}");
        assert!(!text.contains("secret"), "{text}");
    }

    #[test]
    fn disabled_sqlite_names_the_feature() {
        let err = AnyError::Disabled {
            kind: BackendKind::Sqlite,
            feature: "sqlite-native",
        };
        let text = map_error(err).to_string();
        assert!(text.contains("--features sqlite"), "{text}");
    }

    #[tokio::test]
    async fn postgres_urls_need_the_feature() {
        // Another package's features can enable the driver in a
        // workspace build.
        if siderite_backends::any::enabled(BackendKind::Postgres) {
            return;
        }
        let err = connect_url("postgres://u:hunter2@localhost/db")
            .await
            .unwrap_err();
        let text = err.to_string();
        assert!(text.contains("--features postgres"), "{text}");
        assert!(!text.contains("hunter2"), "{text}");
    }

    #[tokio::test]
    async fn mysql_urls_need_the_feature() {
        // Another package's features can enable the driver in a
        // workspace build.
        if siderite_backends::any::enabled(BackendKind::MySql) {
            return;
        }
        let err = connect_url("mysql://u:hunter2@localhost/db")
            .await
            .unwrap_err();
        let text = err.to_string();
        assert!(text.contains("--features mysql"), "{text}");
        assert!(!text.contains("hunter2"), "{text}");
    }

    /// Needs a server: `MYSQL_URL=mysql://... cargo test -p siderite-cli
    /// --features mysql -- --ignored`.
    #[cfg(feature = "mysql")]
    #[tokio::test]
    #[ignore = "needs a MySQL server: set MYSQL_URL"]
    async fn mysql_connects() {
        let Some(url) = ["MYSQL_URL", "DATABASE_URL"]
            .into_iter()
            .filter_map(|key| std::env::var(key).ok())
            .find(|url| backend_kind(url) == Some(BackendKind::MySql))
        else {
            eprintln!("MYSQL_URL not set; skipping");
            return;
        };
        let db = connect_url(&url).await.unwrap();
        assert_eq!(db.capabilities().kind, BackendKind::MySql);
    }
}

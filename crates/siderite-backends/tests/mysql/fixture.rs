//! Isolated live fixtures on native MySQL.

use super::{Db, SCHEMA};
use siderite_backends::mysql::native::{NativeMySqlBackend, NativeMySqlOptions};
use siderite_orm::Executor;

/// A private database and an independent administrative connection.
pub(super) struct TestDb {
    pub(super) db: Db,
    pub(super) admin: NativeMySqlBackend,
    pub(super) name: String,
    backend: NativeMySqlBackend,
}

impl TestDb {
    /// Create the schema in a fresh database.
    ///
    /// Returns:
    ///     Isolated database; missing live configuration fails explicitly.
    pub(super) async fn open() -> Option<Self> {
        let Some(url) = ["MYSQL_URL", "DATABASE_URL"]
            .into_iter()
            .filter_map(|var| std::env::var(var).ok())
            .find(|url| url.starts_with("mysql"))
        else {
            panic!("live MySQL tests require MYSQL_URL");
        };
        let name = format!("siderite_test_{}", uuid::Uuid::new_v4().simple());
        let admin = NativeMySqlBackend::connect(&url).await.unwrap();
        admin
            .execute_script(&format!("CREATE DATABASE {name}"))
            .await
            .unwrap();
        let (server, _) = url.rsplit_once('/').unwrap();
        let backend = connect(&format!("{server}/{name}")).await;
        let db = Db::new(backend.clone());
        db.execute_script(SCHEMA).await.unwrap();
        Some(Self {
            db,
            admin,
            name,
            backend,
        })
    }

    /// Disconnect the pool and remove only this disposable database.
    pub(super) async fn cleanup(self) {
        self.backend.close().await.unwrap();
        self.admin
            .execute_script(&format!("DROP DATABASE {}", self.name))
            .await
            .unwrap();
        self.admin.close().await.unwrap();
    }
}

/// Connect a constrained test user to an already-created database.
///
/// Args:
///     url: URL for the disposable database.
///
/// Returns:
///     Database handle.
pub(super) async fn database(url: &str) -> Db {
    Db::new(connect(url).await)
}

async fn connect(url: &str) -> NativeMySqlBackend {
    let options = NativeMySqlOptions {
        max_connections: 4,
        ..NativeMySqlOptions::default()
    };
    NativeMySqlBackend::connect_with(url, options)
        .await
        .unwrap()
}

//! Migration history storage and checksum validation.

#[cfg(feature = "mongodb")]
use super::mongodb;
use super::{HISTORY_TABLE, Migrator, Res, catalog, placeholder, quote_star};
use crate::error::MigrationError;
use crate::migration::Migration;
use chrono::Utc;
use siderite_orm::types::TIMESTAMP_FORMAT;
use siderite_orm::{BackendKind, Db, Value};
use std::collections::{HashMap, HashSet};

pub(super) struct History {
    pub(super) ids: HashSet<String>,
    pub(super) checksums: HashMap<String, String>,
    pub(super) table_exists: bool,
}

impl Migrator<'_> {
    pub(super) fn history_definition(&self) -> Res<String> {
        #[cfg(feature = "mongodb")]
        if self.kind() == BackendKind::MongoDb {
            return Ok(serde_json::to_string(&mongodb::history_definition())?);
        }
        Ok(create_history_sql(self.kind()))
    }

    pub(super) async fn create_history(&self, db: &Db) -> Res<()> {
        #[cfg(feature = "mongodb")]
        if self.kind() == BackendKind::MongoDb {
            mongodb::write(db, false, mongodb::history_definition()).await?;
            return Ok(());
        }
        db.execute_script(&create_history_sql(self.kind())).await?;
        Ok(())
    }

    pub(super) fn verify_checksums(&self, history: &History) -> Res<()> {
        for migration in &self.graph.all {
            if let Some(stored) = history.checksums.get(&migration.id)
                && stored != &migration.checksum
            {
                return Err(MigrationError::ChecksumMismatch {
                    id: migration.id.clone(),
                    history: stored.clone(),
                    file: migration.checksum.clone(),
                });
            }
        }
        Ok(())
    }

    pub(super) async fn load_history(&self) -> Res<History> {
        self.load_history_from(self.db).await
    }

    pub(super) async fn load_history_from(&self, db: &Db) -> Res<History> {
        #[cfg(feature = "mongodb")]
        if self.kind() == BackendKind::MongoDb {
            return mongodb::history(db).await;
        }
        if !self.history_table_exists_on(db).await? {
            return Ok(History {
                ids: HashSet::new(),
                checksums: HashMap::new(),
                table_exists: false,
            });
        }
        // Any failure past this point (permissions, a dropped connection, a
        // damaged table) must surface: treating it as an empty history would
        // replay every migration against a live database.
        let result = db
            .native_sql(
                &format!(
                    "SELECT {} as id, {} as checksum FROM {}",
                    quote_star(self.kind(), "id"),
                    quote_star(self.kind(), "checksum"),
                    quote_star(self.kind(), HISTORY_TABLE)
                ),
                Vec::new(),
            )
            .await?;
        let mut ids = HashSet::new();
        let mut checksums = HashMap::new();
        for row in result.rows {
            let Some(Value::Text(id)) = row.get("id") else {
                return Err(MigrationError::state(format!(
                    "`{HISTORY_TABLE}` has a row without a text `id`"
                )));
            };
            let checksum = match row.get("checksum") {
                Some(Value::Text(s)) => s.clone(),
                _ => String::new(),
            };
            ids.insert(id.clone());
            checksums.insert(id.clone(), checksum);
        }
        Ok(History {
            ids,
            checksums,
            table_exists: true,
        })
    }

    /// Ask the catalog whether the history table exists, so a failing read
    /// of the table itself is never mistaken for a fresh database.
    async fn history_table_exists_on(&self, db: &Db) -> Res<bool> {
        self.table_exists_on(db, HISTORY_TABLE).await
    }

    pub(super) async fn table_exists_on(&self, db: &Db, table: &str) -> Res<bool> {
        catalog::table_exists(db, table).await
    }
}

pub(super) fn create_history_sql(kind: BackendKind) -> String {
    // MySQL cannot key a TEXT column without a prefix length.
    let key_type = if kind == BackendKind::MySql {
        "VARCHAR(255)"
    } else {
        "TEXT"
    };
    format!(
        "CREATE TABLE IF NOT EXISTS {} (\n  {} {key_type} PRIMARY KEY,\n  {} TEXT NOT NULL,\n  {} TEXT NOT NULL\n)",
        quote_star(kind, HISTORY_TABLE),
        quote_star(kind, "id"),
        quote_star(kind, "checksum"),
        quote_star(kind, "applied_at"),
    )
}

pub(super) async fn record_history(db: &Db, kind: BackendKind, migration: &Migration) -> Res<()> {
    let sql = format!(
        "INSERT INTO {} ({}, {}, {}) VALUES ({}, {}, {})",
        quote_star(kind, HISTORY_TABLE),
        quote_star(kind, "id"),
        quote_star(kind, "checksum"),
        quote_star(kind, "applied_at"),
        placeholder(kind, 1),
        placeholder(kind, 2),
        placeholder(kind, 3),
    );
    let applied_at = Utc::now().format(TIMESTAMP_FORMAT).to_string();
    db.native_execute(
        &sql,
        vec![
            Value::Text(migration.id.clone()),
            Value::Text(migration.checksum.clone()),
            Value::Text(applied_at),
        ],
    )
    .await?;
    Ok(())
}

pub(super) async fn delete_history(db: &Db, kind: BackendKind, id: &str) -> Res<()> {
    let sql = format!(
        "DELETE FROM {} WHERE {} = {}",
        quote_star(kind, HISTORY_TABLE),
        quote_star(kind, "id"),
        placeholder(kind, 1),
    );
    db.native_execute(&sql, vec![Value::Text(id.to_owned())])
        .await?;
    Ok(())
}

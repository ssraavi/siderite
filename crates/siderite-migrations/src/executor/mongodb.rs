//! Non-transactional MongoDB DDL, serialized by a durable owner document.

use super::history::History;
use super::{LockHolder, Migration, MigrationError as Error, MigrationIntent};
use super::{RecoveryEntry, RecoveryReport, Report};
use crate::operation::Operation;
use crate::registry::MigrationRegistry;
use crate::schema_editor::mongodb::{LOCK, PROGRESS, Step, steps};
use crate::state::ProjectState;
use bson::{Bson, Document, doc};
use serde::{Deserialize, Serialize};
use siderite_orm::{BackendError, Db, OrmError};
use std::future::Future;
use std::time::Duration;

type Result<T> = std::result::Result<T, Error>;
const HISTORY: &str = super::HISTORY_TABLE;
const ACTIVE: &str = "active";

pub(super) fn history_definition() -> Document {
    doc! { "create": HISTORY }
}

pub(super) fn database(db: &Db) -> Result<&str> {
    db.mongo_database_name()
        .ok_or_else(|| Error::state("MongoDB database name is unavailable"))
}

pub(super) fn render(db: &Db, state: &ProjectState, operation: &Operation) -> Result<Vec<String>> {
    let name = database(db)?;
    steps(state, operation)?
        .iter()
        .map(|step| {
            let (_, command) = step.command(name);
            Ok(serde_json::to_string(&command)?)
        })
        .collect()
}

pub(super) async fn collection_exists(db: &Db, name: &str) -> Result<bool> {
    Ok(!db
        .mongo_query(doc! {
            "listCollections": 1, "filter": { "name": name }, "nameOnly": true,
        })
        .await?
        .is_empty())
}

pub(super) async fn history(db: &Db) -> Result<History> {
    let table_exists = collection_exists(db, HISTORY).await?;
    let mut checksums = std::collections::HashMap::new();
    if table_exists {
        for row in find(db, HISTORY, doc! {}).await? {
            checksums.insert(
                string(&row, "_id")?.to_owned(),
                string(&row, "checksum")?.to_owned(),
            );
        }
    }
    let ids = checksums.keys().cloned().collect();
    Ok(History {
        ids,
        checksums,
        table_exists,
    })
}

async fn find(db: &Db, collection: &str, filter: Document) -> Result<Vec<Document>> {
    Ok(db
        .mongo_query(doc! {
            "find": collection, "filter": filter,
            "readConcern": { "level": "majority" },
        })
        .await?)
}

pub(super) async fn write(db: &Db, admin: bool, mut command: Document) -> Result<Document> {
    command.insert("writeConcern", doc! { "w": "majority" });
    Ok(db.mongo_command(command, admin).await?)
}

pub(super) async fn with_lock<F, Fut>(db: &Db, timeout: Duration, f: F) -> Result<Report>
where
    F: FnOnce(Db) -> Fut,
    Fut: Future<Output = Result<Report>>,
{
    let owner = uuid::Uuid::new_v4().to_string();
    let acquired_at = bson::DateTime::now();
    let acquire = doc! {
        "findAndModify": LOCK, "query": { "_id": ACTIVE },
        "update": { "$setOnInsert": {
            "owner": &owner,
            "pid": i64::from(std::process::id()),
            "acquired_at": acquired_at,
        } },
        "upsert": true, "new": true,
    };
    let attempt = || write(db, false, acquire.clone());
    wait_for_lock(timeout, &owner, attempt).await?;

    // A dropped future intentionally keeps the owner document. A BSON
    // command or callback may still have effects after cancellation.
    let result = f(db.clone()).await;
    let released = write(
        db,
        false,
        doc! {
            "findAndModify": LOCK,
            "query": { "_id": ACTIVE, "owner": &owner },
            "remove": true,
        },
    )
    .await
    .and_then(|reply| {
        reply
            .get_document("value")
            .map(|_| ())
            .map_err(|_| Error::state("MongoDB migration lock owner changed"))
    });
    match (result, released) {
        (Ok(report), Ok(())) => Ok(report),
        (Err(error), Ok(())) => Err(error),
        (Ok(report), Err(error)) => Err(super::uncertain(report, error)),
        (Err(error), Err(release)) => Err(Error::state(format!(
            "{error}; could not confirm MongoDB migration lock release: \
                {release}"
        ))),
    }
}

async fn wait_for_lock<F, Fut>(timeout: Duration, owner: &str, mut attempt: F) -> Result<()>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Document>>,
{
    tokio::time::timeout(timeout, async {
        loop {
            match attempt().await {
                Ok(reply) => {
                    let missing = "MongoDB lock response has no owner";
                    let lock = reply
                        .get_document("value")
                        .map_err(|_| Error::state(missing))?;
                    if string(lock, "owner")? == owner {
                        return Ok(());
                    }
                }
                Err(Error::Orm(OrmError::Backend(BackendError::Constraint(message))))
                    if message.contains("E11000") || message.contains("Error code 11000 ") => {}
                Err(err) => return Err(err),
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .map_err(|_| Error::LockTimeout)?
}

pub(super) async fn holder(db: &Db) -> Result<Option<LockHolder>> {
    let mut rows = find(db, LOCK, doc! { "_id": ACTIVE }).await?;
    rows.pop()
        .map(|row| {
            let missing = "MongoDB migration lock has no pid";
            Ok(LockHolder {
                session: row.get_i64("pid").map_err(|_| Error::state(missing))?,
                user: None,
                client: None,
                application: Some(format!(
                    "MongoDB migration owner {}",
                    string(&row, "owner")?
                )),
                state: None,
                seconds: None,
            })
        })
        .transpose()
}

#[derive(Debug, Serialize, Deserialize)]
struct Journal {
    id: String,
    checksum: String,
    direction: String,
    op: usize,
    step: usize,
    started: bool,
    finished: bool,
    callback: Option<String>,
}

impl Journal {
    fn new(migration: &Migration, reverse: bool) -> Self {
        Self {
            id: migration.id.clone(),
            checksum: migration.checksum.clone(),
            direction: direction(reverse).into(),
            op: 0,
            step: 0,
            started: false,
            finished: false,
            callback: None,
        }
    }

    async fn read(db: &Db) -> Result<Option<Self>> {
        find(db, PROGRESS, doc! { "_id": ACTIVE })
            .await?
            .pop()
            .map(|doc| {
                bson::deserialize_from_document(doc).map_err(|error| {
                    Error::state(format!(
                        "invalid MongoDB migration journal: \
                        {error}"
                    ))
                })
            })
            .transpose()
    }

    async fn save(&self, db: &Db) -> Result<()> {
        let record = bson::serialize_to_document(self);
        let record = record.map_err(|error| Error::state(error.to_string()))?;
        write(
            db,
            false,
            doc! {
                "findAndModify": PROGRESS, "query": { "_id": ACTIVE },
                "update": { "$set": record }, "upsert": true,
            },
        )
        .await?;
        Ok(())
    }

    async fn clear(db: &Db) -> Result<()> {
        write(
            db,
            false,
            doc! {
                "findAndModify": PROGRESS,
                "query": { "_id": ACTIVE }, "remove": true,
            },
        )
        .await?;
        Ok(())
    }

    fn history_confirmed(&self, history: &History) -> bool {
        self.finished
            && !self.started
            && match self.direction.as_str() {
                "apply" => history.checksums.get(&self.id) == Some(&self.checksum),
                "unapply" => !history.ids.contains(&self.id),
                _ => false,
            }
    }
}

fn direction(reverse: bool) -> &'static str {
    if reverse { "unapply" } else { "apply" }
}

fn string<'a>(doc: &'a Document, key: &str) -> Result<&'a str> {
    doc.get_str(key).map_err(|_| {
        Error::state(format!(
            "MongoDB migration metadata has no \
            text `{key}`"
        ))
    })
}

/// A partial migration must be resumed before running unrelated work in
/// either direction. History is authoritative after it confirms completion.
pub(super) async fn check_pending(
    db: &Db,
    history: &History,
    plan: &[String],
    reverse: bool,
) -> Result<()> {
    if let Some(journal) = Journal::read(db).await? {
        if journal.history_confirmed(history) {
            Journal::clear(db).await?;
        } else if journal.direction != direction(reverse)
            || plan.first().is_none_or(|id| id != &journal.id)
        {
            return Err(Error::state(format!(
                "MongoDB migration `{}` has an unfinished {}; resume it before \
                    changing the plan",
                journal.id, journal.direction,
            )));
        }
    }
    Ok(())
}

pub(super) async fn execute(
    db: &Db,
    migration: &Migration,
    mut state: ProjectState,
    operations: &[Operation],
    registry: &MigrationRegistry,
    reverse: bool,
) -> Result<()> {
    let name = database(db)?;
    let mut journal = Journal::read(db)
        .await?
        .unwrap_or_else(|| Journal::new(migration, reverse));
    if journal.id != migration.id
        || journal.checksum != migration.checksum
        || journal.direction != direction(reverse)
    {
        return Err(Error::state(
            "MongoDB migration journal does not match the selected file or \
                direction",
        ));
    }
    if journal.op > operations.len()
        || (journal.op == operations.len() && (journal.started || journal.step != 0))
        || (journal.finished && journal.op != operations.len())
    {
        return Err(Error::state("invalid MongoDB migration journal position"));
    }
    for (op, operation) in operations.iter().enumerate() {
        if op >= journal.op {
            if let Operation::RunRust { name, .. } = operation {
                callback(db, registry, &mut journal, name).await?;
            } else {
                let steps = steps(&state, operation)?;
                execute_steps(db, name, &mut journal, steps).await?;
            }
            journal.op = op + 1;
            journal.step = 0;
            journal.started = false;
            journal.callback = None;
            journal.save(db).await?;
        }
        operation.apply_to_state(&mut state)?;
    }
    journal.finished = true;
    journal.save(db).await?;
    let query = doc! { "_id": &migration.id, "checksum": &migration.checksum };
    if reverse {
        let reply = write(
            db,
            false,
            doc! {
                "findAndModify": HISTORY, "query": query, "remove": true,
            },
        )
        .await?;
        if !matches!(reply.get("value"), Some(Bson::Document(_))) {
            return Err(Error::state(
                "MongoDB history row disappeared before rollback was recorded",
            ));
        }
    } else {
        write(
            db,
            false,
            doc! {
                "findAndModify": HISTORY, "query": query,
                "update": { "$setOnInsert": {
                    "applied_at": bson::DateTime::now(),
                } },
                "upsert": true,
            },
        )
        .await?;
    }
    Journal::clear(db).await
}

async fn callback(
    db: &Db,
    registry: &MigrationRegistry,
    journal: &mut Journal,
    name: &str,
) -> Result<()> {
    if journal.step != 0 {
        return Err(Error::state("invalid MongoDB callback position"));
    }
    if journal.started
        && (journal.callback.as_deref() != Some(name) || !registry.is_replay_safe(name))
    {
        return Err(Error::UncertainRustStep {
            id: journal.id.clone(),
            callback: name.into(),
            operation: journal.op,
        });
    }
    if !registry.contains(name) {
        return Err(Error::UnregisteredRust(name.into()));
    }
    journal.callback = Some(name.into());
    journal.started = true;
    journal.save(db).await?;
    registry.run(name, db).await
}

async fn execute_steps(
    db: &Db,
    database: &str,
    journal: &mut Journal,
    steps: Vec<Step>,
) -> Result<()> {
    if journal.step > steps.len()
        || (journal.step == steps.len() && journal.started)
        || journal.callback.is_some()
    {
        return Err(Error::state("invalid MongoDB schema command position"));
    }
    if journal.started {
        return Err(Error::UncertainMongoStep {
            id: journal.id.clone(),
            operation: journal.op,
            statement: journal.step,
        });
    }
    for (index, step) in steps.into_iter().enumerate().skip(journal.step) {
        let (admin, command) = step.command(database);
        if let Step::Probe { reason, .. } = step {
            if !db.mongo_query(command).await?.is_empty() {
                return Err(Error::state(reason));
            }
        } else {
            journal.started = true;
            journal.save(db).await?;
            write(db, admin, command)
                .await
                .map_err(|source| Error::MongoCommand {
                    id: journal.id.clone(),
                    operation: journal.op,
                    statement: index,
                    source: Box::new(source),
                })?;
        }
        journal.step = index + 1;
        journal.started = false;
        journal.save(db).await?;
    }
    Ok(())
}

pub(super) async fn inspect(
    db: &Db,
    graph: &crate::loader::MigrationGraph,
    history: &History,
) -> Result<RecoveryReport> {
    let mut applied: Vec<_> = history.ids.iter().cloned().collect();
    applied.sort();
    let mut report = RecoveryReport {
        applied,
        partial: Vec::new(),
        uncertain_steps: Vec::new(),
    };
    if let Some(journal) = Journal::read(db).await? {
        if !matches!(journal.direction.as_str(), "apply" | "unapply") {
            return Err(Error::state(
                "invalid MongoDB migration journal \
                direction",
            ));
        }
        if journal.history_confirmed(history) {
            return Ok(report);
        }
        let known = graph.get(&journal.id);
        if journal.started {
            report.uncertain_steps.push(MigrationIntent {
                migration_id: journal.id.clone(),
                checksum: journal.checksum.clone(),
                direction: journal.direction.clone(),
                operation: journal.op,
                callback: journal.callback,
            });
        }
        report.partial.push(RecoveryEntry {
            history_applied: history.ids.contains(&journal.id),
            total_operations: known.map(|m| m.operations.len()),
            file_matches: known.map(|m| m.checksum == journal.checksum),
            migration_id: journal.id,
            checksum: journal.checksum,
            direction: journal.direction,
            completed_operations: journal.op,
            completed_statements: journal.step,
        });
    }
    Ok(report)
}

#[cfg(test)]
mod lock_tests {
    use super::*;

    #[tokio::test]
    async fn concurrent_lock_insert_retries() {
        let mut responses = [
            Err(OrmError::from(BackendError::Constraint(
                "Error code 11000 (DuplicateKey): lock exists".into(),
            ))
            .into()),
            Ok(doc! { "value": { "owner": "another migrator" } }),
            Ok(doc! { "value": { "owner": "this migrator" } }),
        ]
        .into_iter();
        let result = wait_for_lock(Duration::from_secs(2), "this migrator", || {
            std::future::ready(
                responses
                    .next()
                    .unwrap_or_else(|| Err(Error::state("unexpected retry"))),
            )
        })
        .await;
        assert!(result.is_ok(), "{result:?}");
    }

    #[tokio::test]
    async fn lock_does_not_retry_unrelated_constraint_errors() {
        let result = wait_for_lock(Duration::from_secs(2), "owner", || {
            std::future::ready(Err(OrmError::from(BackendError::Constraint(
                "Error code 121 (DocumentValidationFailure)".into(),
            ))
            .into()))
        })
        .await;
        assert!(matches!(result, Err(Error::Orm(_))), "{result:?}");
    }
}

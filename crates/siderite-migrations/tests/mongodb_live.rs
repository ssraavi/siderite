//! MongoDB migrations against an isolated database on an explicit fixture.
#![cfg(feature = "mongodb")]
#![allow(clippy::unwrap_used)]

use bson::{Bson, Document, doc};
use siderite_backends::mongodb::MongoBackend;
use siderite_migrations::state::{
    ConstraintState, DbDefault, FieldState, IndexState, ModelState, SqlType,
};
use siderite_migrations::{
    Migration, MigrationError, MigrationGraph, MigrationRegistry, Migrator, Operation,
};
use siderite_orm::Db;
use std::time::Duration;

async fn database() -> (MongoBackend, Db) {
    let url = std::env::var("MONGODB_URL").unwrap();
    let id = uuid::Uuid::new_v4().simple();
    let name = format!("siderite_migrations_{id}");
    let backend = MongoBackend::connect(&url, &name).await.unwrap();
    (backend.clone(), Db::new(backend))
}

fn model() -> ModelState {
    let mut id = FieldState::new("id", "id", SqlType::BigInt);
    id.primary_key = true;
    id.auto = true;
    let name = FieldState::new("name", "name", SqlType::Text);
    let mut nickname = FieldState::new("nickname", "nickname", SqlType::Text);
    nickname.nullable = true;
    nickname.unique = true;
    ModelState {
        name: "Person".into(),
        table: "people".into(),
        fields: vec![id, name, nickname],
        indexes: Vec::new(),
        constraints: Vec::new(),
    }
}

fn make(id: &str, deps: &[&str], operations: Vec<Operation>) -> Migration {
    Migration::new(
        id,
        deps.iter().map(|s| (*s).into()).collect(),
        operations,
        true,
        Vec::new(),
    )
    .unwrap()
}

fn initial() -> Migration {
    make(
        "0001_initial",
        &[],
        vec![Operation::CreateModel { model: model() }],
    )
}

async fn rows(db: &Db, collection: &str) -> Vec<Document> {
    db.mongo_query(doc! { "find": collection, "sort": { "_id": 1 } })
        .await
        .unwrap()
}

#[tokio::test]
#[ignore = "requires MONGODB_URL and an isolated MongoDB service"]
async fn schema_operations_round_trip() {
    let (backend, db) = database().await;
    let mut code = FieldState::new("code", "code", SqlType::Text);
    code.default = Some(DbDefault::Text("42".into()));
    let mut number = FieldState::new("code", "code", SqlType::Integer);
    number.default = Some(DbDefault::Int(42));
    let mut rate = FieldState::new("rate", "rate", SqlType::Double);
    rate.default = Some(DbDefault::Float(-1.25));
    let migrations = vec![
        initial(),
        make(
            "0002_change",
            &["0001_initial"],
            vec![
                Operation::AddField {
                    model: "Person".into(),
                    field: code,
                },
                Operation::AlterField {
                    model: "Person".into(),
                    name: "code".into(),
                    field: number,
                },
                Operation::AddField {
                    model: "Person".into(),
                    field: rate,
                },
                Operation::RenameField {
                    model: "Person".into(),
                    old_name: "name".into(),
                    new_name: "full_name".into(),
                },
                Operation::CreateIndex {
                    model: "Person".into(),
                    index: IndexState {
                        name: "name_code".into(),
                        columns: vec!["full_name".into(), "code".into()],
                        unique: false,
                    },
                },
                Operation::AddConstraint {
                    model: "Person".into(),
                    constraint: ConstraintState::Unique {
                        name: "person_code".into(),
                        columns: vec!["code".into(), "full_name".into()],
                    },
                },
                Operation::RenameModel {
                    old_name: "Person".into(),
                    new_name: "Customer".into(),
                    table: "customers".into(),
                },
            ],
        ),
    ];
    let graph = MigrationGraph::build(migrations).unwrap();
    let migrator = Migrator::new(&db, &graph);
    let dry = migrator.migrate(None, true).await.unwrap();
    let index = dry
        .sql
        .iter()
        .find(|line| line.contains("\"name\":\"name_code\""))
        .unwrap();
    assert!(index.starts_with("{\"createIndexes\""));
    assert!(index.contains("\"key\":{\"full_name\":1,\"code\":1}"));
    assert!(
        dry.sql
            .iter()
            .any(|command| command.contains("renameCollection"))
    );
    assert!(
        backend
            .database()
            .list_collection_names()
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        migrator
            .migrate(Some("0001_initial"), false)
            .await
            .unwrap()
            .applied,
        ["0001_initial"]
    );

    db.mongo_command(
        doc! {
            "insert": "people", "documents": [
                { "_id": 1_i64, "name": "Ada", "nickname": Bson::Null },
                { "_id": 2_i64, "name": "Grace", "nickname": Bson::Null },
                { "_id": 3_i64, "name": "Lin", "nickname": "lin" },
            ],
        },
        false,
    )
    .await
    .unwrap();
    for document in [
        doc! { "_id": 4_i64 },
        doc! { "_id": 4_i64, "name": "duplicate", "nickname": "lin" },
    ] {
        assert!(
            db.mongo_command(doc! { "insert": "people", "documents": [document] }, false)
                .await
                .is_err()
        );
    }
    db.mongo_command(
        doc! { "insert": "siderite_counters", "documents": [
            { "_id": "people", "seq": 64_i64 },
        ] },
        false,
    )
    .await
    .unwrap();

    assert_eq!(
        migrator.migrate(None, false).await.unwrap().applied,
        ["0002_change"]
    );
    assert!(
        migrator
            .migrate(None, false)
            .await
            .unwrap()
            .applied
            .is_empty()
    );
    let row = rows(&db, "customers").await.remove(0);
    assert_eq!(row.get_str("full_name").unwrap(), "Ada");
    assert_eq!(row.get_i64("code").unwrap(), 42);
    assert_eq!(row.get("rate"), Some(&Bson::Double(-1.25)));
    assert!(!row.contains_key("name"));
    let counters = rows(&db, "siderite_counters").await;
    assert_eq!(counters[0].get_str("_id").unwrap(), "customers");
    assert_eq!(counters[0].get_i64("seq").unwrap(), 64);
    let indexes = db
        .mongo_query(doc! { "listIndexes": "customers" })
        .await
        .unwrap();
    assert!(
        indexes
            .iter()
            .any(|index| index.get_str("name").ok() == Some("person_code"))
    );
    assert_eq!(migrator.show().await.unwrap().len(), 2);

    assert_eq!(
        migrator
            .rollback(None, Some(1), false)
            .await
            .unwrap()
            .applied,
        ["0002_change"]
    );
    let row = rows(&db, "people").await.remove(0);
    assert_eq!(row.get_str("name").unwrap(), "Ada");
    assert!(!row.contains_key("code"));
    assert!(!row.contains_key("rate"));
    assert_eq!(
        migrator
            .rollback(None, Some(1), false)
            .await
            .unwrap()
            .applied,
        ["0001_initial"]
    );
    assert!(rows(&db, "people").await.is_empty());
    assert!(
        migrator
            .inspect_recovery()
            .await
            .unwrap()
            .applied
            .is_empty()
    );
    backend.database().drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires MONGODB_URL and an isolated MongoDB service"]
async fn failed_validation_resumes_and_lock_prevents_concurrent_execution() {
    let (backend, db) = database().await;
    let graph = MigrationGraph::build(vec![
        initial(),
        make(
            "0002_age",
            &["0001_initial"],
            vec![Operation::AddField {
                model: "Person".into(),
                field: FieldState::new("age", "age", SqlType::Integer),
            }],
        ),
    ])
    .unwrap();
    let contended = Migrator::new(&db, &graph)
        .with_lock_timeout(Duration::from_millis(100))
        .unwrap();
    db.mongo_command(
        doc! { "insert": "siderite_migration_lock", "documents": [
            { "_id": "active", "owner": "another-migrator", "pid": 42_i64 },
        ] },
        false,
    )
    .await
    .unwrap();
    assert!(matches!(
        contended.migrate(None, false).await,
        Err(MigrationError::LockTimeout)
    ));
    assert_eq!(contended.lock_holder().await.unwrap().unwrap().session, 42);
    db.mongo_command(
        doc! { "delete": "siderite_migration_lock", "deletes": [
            {
                "q": { "_id": "active", "owner": "another-migrator" },
                "limit": 1,
            },
        ] },
        false,
    )
    .await
    .unwrap();
    let migrator = Migrator::new(&db, &graph);
    migrator.migrate(Some("0001_initial"), false).await.unwrap();
    db.mongo_command(
        doc! {
            "insert": "people",
            "documents": [{ "_id": 1, "name": "Ada" }],
        },
        false,
    )
    .await
    .unwrap();
    let error = migrator.migrate(None, false).await.unwrap_err();
    assert!(
        error.to_string().contains("violate the new schema"),
        "{error}"
    );
    assert_eq!(
        migrator.show().await.unwrap(),
        [("0001_initial".into(), true), ("0002_age".into(), false)]
    );
    db.mongo_command(
        doc! {
            "update": "people", "updates": [{
                "q": { "_id": 1 }, "u": { "$set": { "age": 45 } },
            }],
        },
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        migrator.migrate(None, false).await.unwrap().applied,
        ["0002_age"]
    );
    backend.database().drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires MONGODB_URL and an isolated MongoDB service"]
async fn interrupted_callback_is_reported_and_replays_only_when_declared_safe() {
    let (backend, db) = database().await;
    let graph = MigrationGraph::build(vec![make(
        "0001_callback",
        &[],
        vec![Operation::RunRust {
            name: "data".into(),
            backwards: None,
        }],
    )])
    .unwrap();
    let mut registry = MigrationRegistry::new();
    registry.register("data", |_| {
        Box::pin(async { Err(MigrationError::state("fixture callback stopped")) })
    });
    let migrator = Migrator::new(&db, &graph).with_registry(registry);
    assert!(
        migrator
            .migrate(None, false)
            .await
            .unwrap_err()
            .to_string()
            .contains("fixture callback stopped")
    );
    let report = migrator.inspect_recovery().await.unwrap();
    assert_eq!(report.partial[0].migration_id, "0001_callback");
    assert_eq!(report.uncertain_steps[0].callback.as_deref(), Some("data"));
    assert!(matches!(
        migrator.migrate(None, false).await,
        Err(MigrationError::UncertainRustStep { .. })
    ));
    let mut registry = MigrationRegistry::new();
    registry.register_replay_safe("data", |_| Box::pin(async { Ok(()) }));
    let migrator = Migrator::new(&db, &graph).with_registry(registry);
    assert_eq!(
        migrator.migrate(None, false).await.unwrap().applied,
        ["0001_callback"]
    );
    assert!(
        migrator
            .inspect_recovery()
            .await
            .unwrap()
            .partial
            .is_empty()
    );
    backend.database().drop().await.unwrap();
}

#[test]
fn mongodb_refuses_sql_only_constraints_and_scripts() {
    let mut model = model();
    model.constraints.push(ConstraintState::Check {
        name: "sql_check".into(),
        sql: "1 = 1".into(),
    });
    let state = siderite_migrations::state::ProjectState::new();
    use siderite_migrations::schema_editor::mongodb::commands;
    let render = |op| commands("fixture", &state, &op);
    assert!(
        render(Operation::CreateModel { model })
            .unwrap_err()
            .to_string()
            .contains("SQL check constraint")
    );
    assert!(
        render(Operation::RunSQL {
            sql: "SELECT 1".into(),
            reverse_sql: None
        })
        .unwrap_err()
        .to_string()
        .contains("cannot run SQL")
    );
}

#[tokio::test]
#[ignore = "requires MONGODB_URL and an isolated MongoDB service"]
async fn failed_ddl_requires_reconciliation_before_replay() {
    let (backend, db) = database().await;
    let graph = MigrationGraph::build(vec![
        initial(),
        make(
            "0002_unique",
            &["0001_initial"],
            vec![Operation::AddConstraint {
                model: "Person".into(),
                constraint: ConstraintState::Unique {
                    name: "person_name".into(),
                    columns: vec!["name".into()],
                },
            }],
        ),
    ])
    .unwrap();
    let migrator = Migrator::new(&db, &graph);
    migrator.migrate(Some("0001_initial"), false).await.unwrap();
    db.mongo_command(
        doc! { "insert": "people", "documents": [
            { "_id": 1, "name": "Ada" }, { "_id": 2, "name": "Ada" },
        ] },
        false,
    )
    .await
    .unwrap();
    assert!(matches!(
        migrator.migrate(None, false).await,
        Err(MigrationError::MongoCommand { .. })
    ));
    assert!(matches!(
        migrator.migrate(None, false).await,
        Err(MigrationError::UncertainMongoStep { .. })
    ));
    assert!(
        migrator
            .rollback(None, Some(1), false)
            .await
            .unwrap_err()
            .to_string()
            .contains("unfinished apply")
    );
    let report = migrator.inspect_recovery().await.unwrap();
    assert_eq!(report.partial[0].completed_operations, 0);
    assert_eq!(report.uncertain_steps[0].migration_id, "0002_unique");

    let indexes = db
        .mongo_query(doc! { "listIndexes": "people" })
        .await
        .unwrap();
    assert!(
        !indexes
            .iter()
            .any(|index| index.get_str("name").ok() == Some("person_name"))
    );
    db.mongo_command(
        doc! { "update": "people", "updates": [
            { "q": { "_id": 2 }, "u": { "$set": { "name": "Grace" } } },
        ] },
        false,
    )
    .await
    .unwrap();
    db.mongo_command(
        doc! { "update": "siderite_migration_progress", "updates": [
            {
                "q": { "_id": "active", "id": "0002_unique" },
                "u": { "$set": { "started": false } },
            },
        ] },
        false,
    )
    .await
    .unwrap();

    assert_eq!(
        migrator.migrate(None, false).await.unwrap().applied,
        ["0002_unique"]
    );
    assert!(
        migrator
            .inspect_recovery()
            .await
            .unwrap()
            .partial
            .is_empty()
    );
    backend.database().drop().await.unwrap();
}

#[test]
fn mongodb_schema_requires_a_primary_key_and_rejects_redundant_id_indexes() {
    use siderite_migrations::{ProjectState, schema_editor::mongodb::commands};

    let state = ProjectState::new();
    let mut missing_key = model();
    missing_key.fields.retain(|field| !field.primary_key);
    let error = commands(
        "fixture",
        &state,
        &Operation::CreateModel { model: missing_key },
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("requires a declared primary key")
    );

    let mut duplicate = model();
    duplicate.indexes.push(IndexState {
        name: "duplicate_pk".into(),
        columns: vec!["id".into()],
        unique: true,
    });
    let error = commands(
        "fixture",
        &state,
        &Operation::CreateModel { model: duplicate },
    )
    .unwrap_err();
    assert!(error.to_string().contains("built-in `_id` index"));
}

#[tokio::test]
#[ignore = "requires MONGODB_URL and an isolated MongoDB service"]
async fn empty_rollback_does_not_create_migration_history() {
    let (backend, db) = database().await;
    let graph = MigrationGraph::build(vec![initial()]).unwrap();
    let report = Migrator::new(&db, &graph)
        .rollback(None, Some(1), false)
        .await
        .unwrap();
    assert!(report.applied.is_empty() && report.sql.is_empty());
    assert!(
        !backend
            .database()
            .list_collection_names()
            .await
            .unwrap()
            .contains(&"siderite_migrations".into())
    );
    backend.database().drop().await.unwrap();
}

//! Compile portable migration operations into BSON commands.

use crate::error::MigrationError as Error;
use crate::operation::Operation;
use crate::state::{
    ConstraintState, DbDefault, FieldState, IndexState, ModelState, ProjectState, SqlType as Type,
    auto_index_name,
};
use bson::{Bson, Document, doc};
use std::collections::BTreeMap;

type Res<T> = std::result::Result<T, Error>;

pub(crate) const LOCK: &str = "siderite_migration_lock";
pub(crate) const PROGRESS: &str = "siderite_migration_progress";
const COUNTERS: &str = "siderite_counters";

pub(crate) enum Step {
    Command(Document),
    Rename {
        from: String,
        to: String,
    },
    Probe {
        collection: String,
        filter: Document,
        reason: String,
    },
}

impl Step {
    pub(crate) fn command(&self, database: &str) -> (bool, Document) {
        match self {
            Self::Command(command) => (false, command.clone()),
            Self::Rename { from, to } => (
                true,
                doc! {
                    "renameCollection": format!("{database}.{from}"),
                    "to": format!("{database}.{to}"),
                    "dropTarget": false,
                },
            ),
            Self::Probe {
                collection, filter, ..
            } => (
                false,
                doc! {
                    "find": collection, "filter": filter,
                    "projection": { "_id": 1 },
                    "limit": 1, "singleBatch": true,
                },
            ),
        }
    }
}

impl From<Document> for Step {
    fn from(command: Document) -> Self {
        Self::Command(command)
    }
}

/// Render an operation as BSON commands in execution order. A
/// `renameCollection` command runs on `admin`. A `find` command is a
/// preflight check and must return zero documents.
///
/// # Errors
/// Invalid project state or an operation that has no MongoDB equivalent.
pub fn commands(database: &str, state: &ProjectState, operation: &Operation) -> Res<Vec<Document>> {
    Ok(steps(state, operation)?
        .iter()
        .map(|step| step.command(database).1)
        .collect())
}

pub(crate) fn steps(state: &ProjectState, operation: &Operation) -> Res<Vec<Step>> {
    use Operation::*;
    Ok(match operation {
        CreateModel { model } => {
            let validator = schema(model)?;
            let create = doc! {
                "create": &model.table, "validator": validator
            };
            let mut steps = vec![create.into()];
            let indexes = indexes(model)?;
            steps.extend(create_indexes(&model.table, indexes.into_values()));
            steps
        }
        DeleteModel { name } => {
            let table = &state.require(name)?.table;
            valid_collection(table)?;
            vec![doc! { "drop": table }.into()]
        }
        RenameModel {
            old_name,
            new_name,
            table,
        } => {
            let old = state.require(old_name)?;
            let mut next = state.clone();
            operation.apply_to_state(&mut next)?;
            let new = next.require(new_name)?;
            valid_collection(&old.table)?;
            valid_collection(table)?;
            if old.table == *table {
                return Ok(Vec::new());
            }
            let (drop, create) = index_changes(old, new)?;
            let mut steps = Vec::new();
            if old
                .fields
                .iter()
                .any(|field| field.primary_key && field.auto)
            {
                steps.push(copy_counter(&old.table, table));
            }
            steps.push(Step::Rename {
                from: old.table.clone(),
                to: table.clone(),
            });
            steps.extend(drop);
            steps.extend(create);
            steps
        }
        AddField { model, .. }
        | RemoveField { model, .. }
        | AlterField { model, .. }
        | RenameField { model, .. } => {
            let old = state.require(model)?;
            let mut next = state.clone();
            operation.apply_to_state(&mut next)?;
            let new = next.require(model)?;
            fields(old, new, operation)?
        }
        CreateIndex { model, .. }
        | DeleteIndex { model, .. }
        | AddConstraint { model, .. }
        | DeleteConstraint { model, .. } => {
            let old = state.require(model)?;
            let mut next = state.clone();
            operation.apply_to_state(&mut next)?;
            let new = next.require(model)?;
            valid_collection(&old.table)?;
            let (mut drop, create) = index_changes(old, new)?;
            drop.extend(create);
            drop
        }
        RunSQL { .. } => {
            return Err(Error::state(
                "MongoDB migrations cannot run SQL; use a RunRust callback \
                    with BSON commands",
            ));
        }
        RunRust { .. } => Vec::new(),
    })
}

fn valid_collection(name: &str) -> Res<()> {
    valid_field(name)?;
    if [
        LOCK,
        PROGRESS,
        COUNTERS,
        crate::executor::HISTORY_TABLE,
        "siderite_migration_intents",
    ]
    .contains(&name)
    {
        return Err(Error::state(format!(
            "MongoDB collection `{name}` is reserved"
        )));
    }
    Ok(())
}

fn valid_field(name: &str) -> Res<()> {
    if name.is_empty() || name.starts_with('$') || name.contains(['.', '\0']) {
        return Err(Error::state(format!(
            "invalid MongoDB schema name `{name}`"
        )));
    }
    Ok(())
}

fn field_of<'a>(model: &'a ModelState, column: &str) -> Res<&'a FieldState> {
    model
        .fields
        .iter()
        .find(|field| field.column == column)
        .ok_or_else(|| {
            Error::state(format!(
                "MongoDB index on unknown field `{}.{column}`",
                model.table
            ))
        })
}

fn field_name(field: &FieldState) -> &str {
    if field.primary_key {
        "_id"
    } else {
        &field.column
    }
}

fn bson_types(field: &FieldState) -> &[&str] {
    match field.sql_type {
        Type::SmallInt | Type::Integer | Type::BigInt | Type::Duration => &["int", "long"],
        Type::Real | Type::Double => &["double", "int", "long"],
        Type::Decimal => &["decimal"],
        Type::Bool => &["bool"],
        Type::Text | Type::Date | Type::Time | Type::IpAddr => &["string"],
        Type::Binary | Type::Uuid => &["binData"],
        Type::Timestamp => &["date"],
        Type::Json => &["object", "array", "string"],
    }
}

fn schema(model: &ModelState) -> Res<Document> {
    valid_collection(&model.table)?;
    let mut properties = Document::new();
    let mut required = Vec::new();
    let mut primary = false;
    let mut decimal_rules = Vec::new();
    for field in &model.fields {
        valid_field(&field.column)?;
        let key = field_name(field);
        if field.fk.is_some() {
            return Err(Error::state(format!(
                "MongoDB cannot enforce the foreign key on `{}.{key}`",
                model.table
            )));
        }
        let reserved = !field.primary_key && key == "_id";
        if reserved || properties.contains_key(key) {
            return Err(Error::state(format!(
                "duplicate or reserved BSON field `{}.{key}`",
                model.table
            )));
        }
        if field.primary_key {
            if primary || field.nullable {
                return Err(Error::state(
                    "MongoDB requires a single non-null primary key",
                ));
            }
            primary = true;
        }
        if field.auto
            && (!field.primary_key
                || !matches!(
                    field.sql_type,
                    Type::SmallInt | Type::Integer | Type::BigInt
                ))
        {
            return Err(Error::state(
                "MongoDB auto-generated fields must be integer primary keys",
            ));
        }
        let mut types = bson_types(field).to_vec();
        if field.nullable {
            types.push("null");
        } else {
            required.push(key);
        }
        let mut property = doc! { "bsonType": types };
        match field.sql_type {
            Type::SmallInt => {
                property.insert("minimum", i32::from(i16::MIN));
                property.insert("maximum", i32::from(i16::MAX));
            }
            Type::Integer => {
                property.insert("minimum", i32::MIN);
                property.insert("maximum", i32::MAX);
            }
            Type::Decimal => {
                if let Some(rule) = decimal_rule(field)? {
                    decimal_rules.push(rule);
                }
            }
            _ => {}
        }
        if let Some(length) = field.max_length {
            property.insert("maxLength", i64::from(length));
        }
        properties.insert(key, property);
    }
    if !primary {
        return Err(Error::state(format!(
            "MongoDB collection `{}` requires a declared primary key",
            model.table
        )));
    }
    let mut shape = doc! { "bsonType": "object", "properties": properties };
    if !required.is_empty() {
        shape.insert("required", required);
    }
    let shape = doc! { "$jsonSchema": shape };
    if decimal_rules.is_empty() {
        return Ok(shape);
    }
    let mut predicates = vec![shape];
    predicates.push(doc! { "$expr": { "$and": decimal_rules } });
    Ok(doc! { "$and": predicates })
}

fn decimal_rule(field: &FieldState) -> Res<Option<Document>> {
    if field.max_digits.is_none() && field.decimal_places.is_none() {
        return Ok(None);
    }
    let scale = field.decimal_places.unwrap_or(0);
    if scale > 100
        || field
            .max_digits
            .is_some_and(|digits| digits == 0 || digits < scale)
    {
        return Err(Error::state("invalid MongoDB decimal precision or scale"));
    }
    let value = format!("${}", field_name(field));
    let mut rules = Vec::new();
    if let Some(digits) = field.max_digits {
        let exponent = digits - scale;
        let bound = format!("1E{exponent}").parse::<bson::Decimal128>();
        let bound = bound.map_err(|_| {
            Error::state(
                "decimal precision is outside the BSON \
                range",
            )
        })?;
        rules.push(doc! { "$lt": [{ "$abs": &value }, bound] });
    }
    if field.decimal_places.is_some() {
        rules.push(doc! { "$eq": [
            &value, { "$round": [&value, i64::from(scale)] },
        ] });
    }
    Ok(Some(doc! { "$cond": [
        { "$eq": [{ "$type": &value }, "decimal"] },
        { "$and": rules },
        true,
    ] }))
}

fn indexes(model: &ModelState) -> Res<BTreeMap<String, Document>> {
    let mut indexes = BTreeMap::new();
    for field in &model.fields {
        if !field.primary_key && (field.unique || field.index) {
            let index = IndexState {
                name: auto_index_name(&model.table, &field.column),
                columns: vec![field.column.clone()],
                unique: field.unique,
            };
            add_index(model, &mut indexes, &index)?;
        }
    }
    for index in &model.indexes {
        add_index(model, &mut indexes, index)?;
    }
    for constraint in &model.constraints {
        match constraint {
            ConstraintState::Unique { name, columns } => add_index(
                model,
                &mut indexes,
                &IndexState {
                    name: name.clone(),
                    columns: columns.clone(),
                    unique: true,
                },
            )?,
            ConstraintState::Check { name, .. } => {
                return Err(Error::state(format!(
                    "MongoDB cannot enforce SQL check constraint `{}.{name}`",
                    model.table
                )));
            }
        }
    }
    Ok(indexes)
}

fn add_index(
    model: &ModelState,
    indexes: &mut BTreeMap<String, Document>,
    index: &IndexState,
) -> Res<()> {
    if index.name.is_empty()
        || index.name == "*"
        || index.name == "_id_"
        || index.name.contains('\0')
        || index.columns.is_empty()
    {
        return Err(Error::state(format!(
            "invalid MongoDB index `{}`",
            index.name
        )));
    }
    let mut key = Document::new();
    let mut partial = Document::new();
    for column in &index.columns {
        let field = field_of(model, column)?;
        let stored = field_name(field);
        let unique_json = index.unique && field.sql_type == Type::Json;
        if key.insert(stored, 1).is_some() || unique_json {
            return Err(Error::state(format!(
                "unsupported MongoDB index key `{column}`"
            )));
        }
        if index.unique && field.nullable {
            let types = bson_types(field).to_vec();
            partial.insert(stored, doc! { "$type": types });
        }
    }
    if key.len() == 1 && key.contains_key("_id") {
        return Err(Error::state(format!(
            "MongoDB index `{}` duplicates the built-in `_id` index",
            index.name
        )));
    }
    let mut spec = doc! { "key": key, "name": &index.name };
    if index.unique {
        spec.insert("unique", true);
    }
    if !partial.is_empty() {
        spec.insert("partialFilterExpression", partial);
    }
    if indexes.insert(index.name.clone(), spec).is_some() {
        return Err(Error::state(format!(
            "duplicate MongoDB index `{}`",
            index.name
        )));
    }
    Ok(())
}

fn create_indexes(table: &str, list: impl Iterator<Item = Document>) -> Option<Step> {
    let indexes: Vec<_> = list.collect();
    (!indexes.is_empty()).then(|| {
        let command = doc! { "createIndexes": table, "indexes": indexes };
        command.into()
    })
}

fn index_changes(old: &ModelState, new: &ModelState) -> Res<(Vec<Step>, Option<Step>)> {
    let before = indexes(old)?;
    let after = indexes(new)?;
    let drop = before
        .iter()
        .filter(|(name, spec)| after.get(*name) != Some(*spec))
        .map(|(name, _)| {
            let command = doc! { "dropIndexes": &new.table, "index": name };
            command.into()
        })
        .collect();
    let create = create_indexes(
        &new.table,
        after
            .into_iter()
            .filter(|(name, spec)| before.get(name) != Some(spec))
            .map(|(_, spec)| spec),
    );
    Ok((drop, create))
}

fn fields(old: &ModelState, new: &ModelState, operation: &Operation) -> Res<Vec<Step>> {
    let before = schema(old)?;
    let after = schema(new)?;
    let (mut drop, create) = index_changes(old, new)?;
    let table = &old.table;
    let (from, to) = match operation {
        Operation::AddField { field, .. } => (None, Some(field)),
        Operation::RemoveField { name, .. } => (old.field(name), None),
        Operation::AlterField { name, field, .. } => (old.field(name), Some(field)),
        Operation::RenameField {
            old_name, new_name, ..
        } => (old.field(old_name), new.field(new_name)),
        _ => return Err(Error::state("expected a MongoDB field change")),
    };
    let was_primary = from.is_some_and(|f| f.primary_key);
    let is_primary = to.is_some_and(|f| f.primary_key);
    if was_primary != is_primary {
        return Err(Error::state(
            "MongoDB cannot add or remove a primary key on an existing \
                collection",
        ));
    }
    let transform = match (from, to) {
        (None, Some(field)) => default_update(table, field)?,
        (Some(field), None) => Some(update(
            table,
            doc! { field_name(field): { "$exists": true } },
            doc! { "$unset": { field_name(field): "" } }.into(),
        )),
        (Some(from), Some(to)) if field_name(from) != field_name(to) => {
            let from = field_name(from);
            let to = field_name(to);
            // Check before dropping indexes or moving fields.
            drop.insert(
                0,
                Step::Probe {
                    collection: table.clone(),
                    filter: doc! { to: { "$exists": true } },
                    reason: format!(
                        "cannot rename `{table}.{from}`: destination field \
                            `{to}` already exists"
                    ),
                },
            );
            Some(update(
                table,
                doc! { from: { "$exists": true } },
                doc! { "$rename": { from: to } }.into(),
            ))
        }
        _ => None,
    };
    let conversion = match (from, to) {
        (Some(from), Some(to)) if !from.primary_key && from.sql_type != to.sql_type => {
            conversion_steps(table, from, to)
        }
        _ => None,
    };
    let moves_data = transform.is_some() || conversion.is_some();
    let convert = conversion.map(|(probe, command)| {
        drop.insert(0, probe);
        command
    });
    drop.extend(transform);
    drop.extend(convert);
    if before != after || moves_data {
        let probe = Step::Probe {
            collection: table.clone(),
            filter: doc! { "$nor": [after.clone()] },
            reason: format!(
                "documents in `{table}` violate the new schema; backfill or \
                    convert them before retrying"
            ),
        };
        if moves_data {
            drop.push(probe);
        } else {
            drop.insert(0, probe);
        }
        if before != after {
            drop.push(
                doc! {
                    "collMod": table, "validator": after,
                    "validationLevel": "strict", "validationAction": "error",
                }
                .into(),
            );
        }
    }
    drop.extend(create);
    Ok(drop)
}

/// Conversions between numeric and text storage must round-trip every
/// existing value. BSON's default numeric conversion can truncate fractions.
fn conversion_steps(table: &str, from: &FieldState, to: &FieldState) -> Option<(Step, Step)> {
    fn cast_type(ty: Type) -> Option<&'static str> {
        match ty {
            Type::SmallInt | Type::Integer | Type::BigInt => Some("long"),
            Type::Real | Type::Double => Some("double"),
            Type::Decimal => Some("decimal"),
            Type::Text => Some("string"),
            _ => None,
        }
    }

    let old_type = cast_type(from.sql_type)?;
    let new_type = cast_type(to.sql_type)?;
    if old_type == new_type {
        return None;
    }
    let old_name = field_name(from);
    let new_name = field_name(to);
    let old_value = format!("${old_name}");
    let new_value = format!("${new_name}");
    let convert = |value: Bson, target| {
        doc! { "$convert": {
            "input": value, "to": target,
            "onError": Bson::Null, "onNull": Bson::Null,
        } }
    };
    let candidate = convert(old_value.clone().into(), new_type);
    let mut tests = vec![doc! { "$ne": [
        convert(Bson::Document(candidate.clone()), old_type), &old_value,
    ] }];
    match to.sql_type {
        Type::SmallInt => tests.push(doc! { "$or": [
            { "$lt": [candidate.clone(), i32::from(i16::MIN)] },
            { "$gt": [candidate, i32::from(i16::MAX)] },
        ] }),
        Type::Integer => tests.push(doc! { "$or": [
            { "$lt": [candidate.clone(), i32::MIN] },
            { "$gt": [candidate, i32::MAX] },
        ] }),
        _ => {}
    }
    let probe = Step::Probe {
        collection: table.into(),
        filter: doc! {
            old_name: { "$ne": Bson::Null },
            "$expr": { "$or": tests },
        },
        reason: format!(
            "MongoDB cannot convert `{table}.{old_name}` without \
            losing data"
        ),
    };
    let command = update(
        table,
        doc! { new_name: { "$ne": Bson::Null } },
        vec![Bson::Document(
            doc! { "$set": { new_name: convert(new_value.into(), new_type) } },
        )]
        .into(),
    );
    Some((probe, command))
}

fn default_update(table: &str, field: &FieldState) -> Res<Option<Step>> {
    let Some(default) = &field.default else {
        return Ok(None);
    };
    let value: Bson = match default {
        DbDefault::Now if field.sql_type == Type::Timestamp => "$$NOW".into(),
        DbDefault::Now => {
            return Err(Error::state(
                "MongoDB Now defaults require a timestamp field",
            ));
        }
        DbDefault::Int(value) => doc! { "$literal": *value }.into(),
        DbDefault::Float(value) => doc! { "$literal": *value }.into(),
        DbDefault::Bool(value) => doc! { "$literal": *value }.into(),
        DbDefault::Text(value) => doc! { "$literal": value }.into(),
    };
    let name = field_name(field);
    Ok(Some(update(
        table,
        doc! { name: { "$exists": false } },
        vec![Bson::Document(doc! { "$set": { name: value } })].into(),
    )))
}

fn update(table: &str, query: Document, update: Bson) -> Step {
    doc! {
        "update": table,
        "updates": [{ "q": query, "u": update, "multi": true }],
        "bypassDocumentValidation": true,
    }
    .into()
}

fn copy_counter(from: &str, to: &str) -> Step {
    doc! { "aggregate": COUNTERS, "pipeline": [
        { "$match": { "_id": from } },
        { "$set": { "_id": { "$literal": to } } },
        { "$merge": {
            "into": COUNTERS, "on": "_id",
            "whenMatched": [{
                "$set": { "seq": { "$max": ["$seq", "$$new.seq"] } },
            }],
            "whenNotMatched": "insert",
        } },
    ], "cursor": {} }
    .into()
}

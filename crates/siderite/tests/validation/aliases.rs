//! Separate validation and serialization aliases on one field.

use serde_json::{Value, json};
use siderite::prelude::*;
use siderite::validation::dump::DumpSerialize;
use siderite::validation::{Dump, DumpOptions, FieldSet, SchemaRegistry};
use siderite::validation::{ValidationContext as Ctx, parse_value};

/// Reads `login` (or `userName`), writes `handle`.
#[derive(Debug, Serialize, Deserialize, Validate, Schema)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    #[field(
        min_length = 2,
        validation_alias = "login",
        serialization_alias = "handle"
    )]
    user_name: String,
    /// Shown in both directions under one name.
    #[field(serialization_alias = "age")]
    age: u8,
    #[field(serialization_alias = "secretOut")]
    #[serde(skip_serializing)]
    secret: Option<String>,
}

fn account() -> Account {
    let input = json!({"login": "ada", "age": 36});
    parse_value(input, Ctx::new()).unwrap()
}

#[test]
fn input_uses_the_validation_names() {
    assert_eq!(account().user_name, "ada");
    let input = json!({"handle": "ada", "age": 1});
    let err = parse_value::<Account>(input, Ctx::new()).unwrap_err();
    assert_eq!(err.errors[0].code, "missing");
}

#[test]
fn dump_writes_the_serialization_alias() {
    let opts = DumpOptions::new();
    let want = json!({"handle": "ada", "age": 36});
    assert_eq!(account().dump(&opts).unwrap(), want);
    // The streaming path agrees with the value path.
    let model = account();
    let streamed = serde_json::to_value(DumpSerialize(&model, &opts));
    let streamed = streamed.unwrap();
    assert_eq!(streamed, want);
    // Plain Serde keeps the serde key: aliases are a `Dump` concept.
    let plain = serde_json::to_value(account()).unwrap();
    assert_eq!(plain, json!({"userName": "ada", "age": 36}));
}

#[test]
fn field_sets_select_output_names() {
    let opts = DumpOptions::new().include(FieldSet::of(["handle"]));
    assert_eq!(account().dump(&opts).unwrap(), json!({"handle": "ada"}));
}

#[test]
fn schema_documents_each_direction() {
    let schema = Account::schema(&mut SchemaRegistry::new()).into_value();
    let props = &schema["properties"];
    assert_eq!(props["userName"]["writeOnly"], true);
    assert_eq!(props["userName"]["minLength"], 2);
    assert_eq!(props["handle"]["readOnly"], true);
    assert_eq!(props["handle"]["minLength"], 2);
    assert!(props["age"].get("readOnly").is_none());
    // Not written, so no output property.
    assert_eq!(props["secret"]["writeOnly"], true);
    assert!(props.get("secretOut").is_none());
    let required = schema["required"].as_array().unwrap();
    let required: Vec<&Value> = required.iter().collect();
    assert_eq!(
        required,
        [&json!("userName"), &json!("handle"), &json!("age")]
    );
}

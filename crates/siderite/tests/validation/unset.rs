//! `exclude_unset` with a `#[field(fields_set)]` tracker.

use serde_json::{Value, json};
use siderite::prelude::*;
use siderite::validation::dump::DumpSerialize;
use siderite::validation::{Dump, DumpOptions, SchemaRegistry};
use siderite::validation::{ValidationContext as Ctx, parse_value};

#[derive(Debug, Serialize, Deserialize, Validate, Schema)]
#[serde(rename_all = "camelCase")]
#[model_config(extra = "forbid")]
pub struct Settings {
    #[serde(default)]
    dark_mode: bool,
    #[field(validation_alias = "lang")]
    language: Option<String>,
    #[serde(default)]
    inner: Option<Inner>,
    #[serde(skip_deserializing)]
    revision: u32,
    #[field(fields_set)]
    #[serde(default, skip_serializing)]
    set: FieldsSet,
}

#[derive(Debug, Serialize, Deserialize, Validate, Schema)]
pub struct Inner {
    #[serde(default)]
    a: i32,
    #[serde(default)]
    b: i32,
    #[field(fields_set)]
    #[serde(default, skip_serializing)]
    set: FieldsSet,
}

fn parse(input: Value) -> Settings {
    parse_value(input, Ctx::new()).unwrap()
}

fn unset() -> DumpOptions {
    DumpOptions::new().exclude_unset()
}

#[test]
fn only_fields_from_the_input_are_dumped() {
    let settings = parse(json!({"lang": null, "inner": {"b": 2}}));
    let want = json!({"language": null, "inner": {"b": 2}});
    assert_eq!(settings.dump(&unset()).unwrap(), want);
    // The streaming adapter takes the same path.
    let opts = unset();
    let streamed = serde_json::to_value(DumpSerialize(&settings, &opts));
    assert_eq!(streamed.unwrap(), want);
    // Without the option every field is written.
    let full = settings.dump(&DumpOptions::new()).unwrap();
    assert_eq!(full["darkMode"], false);
    assert_eq!(full["revision"], 0);
    assert!(full.get("set").is_none());
}

#[test]
fn values_built_in_code_count_every_field_as_set() {
    let settings = Settings {
        dark_mode: true,
        language: None,
        inner: None,
        revision: 7,
        set: FieldsSet::default(),
    };
    let out = settings.dump(&unset()).unwrap();
    let keys: Vec<&String> = out.as_object().unwrap().keys().collect();
    assert_eq!(keys.len(), 4, "{out}");
}

#[test]
fn the_tracker_is_never_read_from_the_client() {
    let input = json!({"darkMode": true, "set": [0, 1, 2]});
    let err = parse_value::<Settings>(input, Ctx::new()).unwrap_err();
    assert_eq!(err.errors[0].code, "extra_forbidden");
    // `extra = "ignore"` drops it, then validation records the truth.
    let input = json!({"a": 1, "set": [1]});
    let inner: Inner = parse_value(input, Ctx::new()).unwrap();
    assert!(inner.set.contains(0) && !inner.set.contains(1));
}

#[test]
fn the_tracker_is_not_documented() {
    let schema = Settings::schema(&mut SchemaRegistry::new()).into_value();
    assert!(schema["properties"].get("set").is_none());
    assert!(schema["properties"].get("darkMode").is_some());
}

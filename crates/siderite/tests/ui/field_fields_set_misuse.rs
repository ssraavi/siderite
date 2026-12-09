use siderite::prelude::*;

#[derive(Deserialize, Validate, Schema)]
struct MissingSerde {
    name: String,
    #[field(fields_set)]
    set: FieldsSet,
}

#[derive(Deserialize, Validate, Schema)]
struct Twice {
    #[field(fields_set)]
    #[serde(default, skip_serializing)]
    a: FieldsSet,
    #[field(fields_set)]
    #[serde(default, skip_serializing)]
    b: FieldsSet,
}

fn main() {}

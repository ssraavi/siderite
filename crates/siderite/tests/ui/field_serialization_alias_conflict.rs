use siderite::prelude::*;

#[derive(Deserialize, Validate, Schema)]
struct Bad {
    #[field(serialization_alias = "b")]
    a: String,
    #[field(alias = "renamed")]
    b: String,
    #[field(serialization_alias = "d")]
    c: String,
    #[field(serialization_alias = "d")]
    e: String,
}

#[derive(Serialize, Schema)]
enum Variants {
    Named {
        #[field(serialization_alias = "out")]
        inner: String,
    },
}

fn main() {}

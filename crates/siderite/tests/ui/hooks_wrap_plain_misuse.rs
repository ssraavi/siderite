use siderite::prelude::*;
use siderite::validation::FieldError;

#[derive(Deserialize, Validate, Schema)]
struct Model {
    name: String,
}

#[model_hooks]
impl Model {
    #[field_validator("name", mode = "plain")]
    fn plain(_value: &mut Value) -> Result<(), FieldError> {
        Ok(())
    }

    #[field_validator("name", mode = "wrap")]
    fn wrap(_value: &mut Value) -> Result<(), FieldError> {
        Ok(())
    }

    #[model_validator(mode = "wrap")]
    fn whole(&self) -> Result<(), FieldError> {
        Ok(())
    }
}

use serde_json::Value;

fn main() {}

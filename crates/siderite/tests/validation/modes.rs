//! `wrap` and `plain` field validators.

use serde_json::{Value, json};
use siderite::prelude::*;
use siderite::validation::{FieldError, FieldHandler};
use siderite::validation::{ValidationContext as Ctx, parse_value};

/// What every validator returns.
type Outcome = Result<(), FieldError>;

#[derive(Debug, Serialize, Deserialize, Validate, Schema)]
pub struct Modes {
    /// Hex text or a number; constraints are the validator's job.
    #[field(ge = 10)]
    hex: i64,
    /// Falls back to zero when invalid.
    #[field(ge = 0)]
    count: i64,
    /// Standard checks first, then clamped.
    #[field(ge = 0)]
    percent: i64,
    /// Errors pass through, with a marker before them.
    #[field(min_length = 2)]
    tag: String,
}

fn hex_error() -> FieldError {
    FieldError::new("hex", "expected hex")
}

#[model_hooks]
impl Modes {
    #[field_validator("hex", mode = "plain")]
    fn parse_hex(value: &mut Value) -> Outcome {
        let Some(text) = value.as_str() else {
            return match value.is_i64() {
                true => Ok(()),
                false => Err(hex_error()),
            };
        };
        let digits = text.trim_start_matches("0x");
        let parsed = i64::from_str_radix(digits, 16).map_err(|_| hex_error())?;
        *value = json!(parsed);
        Ok(())
    }

    #[field_validator("count", mode = "wrap")]
    fn zero_if_bad(value: &mut Value, run: &mut FieldHandler<'_>) -> Outcome {
        if run.try_run(value).is_err() {
            *value = json!(0);
        }
        Ok(())
    }

    #[field_validator("percent", mode = "wrap")]
    fn clamp(value: &mut Value, run: &mut FieldHandler<'_>) -> Outcome {
        if run.run(value) {
            let n = value.as_i64().unwrap_or_default();
            *value = json!(n.min(100));
        }
        Ok(())
    }

    #[field_validator("tag", mode = "before")]
    fn trim(value: &mut Value) -> Outcome {
        if let Some(text) = value.as_str() {
            *value = json!(text.trim());
        }
        Ok(())
    }

    #[field_validator("tag", mode = "wrap")]
    fn marked(value: &mut Value, run: &mut FieldHandler<'_>) -> Outcome {
        let Err(errors) = run.try_run(value) else {
            return Ok(());
        };
        run.report(errors);
        Err(FieldError::new("tag_rejected", "tag was rejected"))
    }
}

fn parse(input: Value) -> Result<Modes, Vec<(String, String)>> {
    parse_value::<Modes>(input, Ctx::new().at_root("body")).map_err(|e| {
        e.errors
            .into_iter()
            .map(|e| {
                let loc = e.location.iter().map(ToString::to_string);
                let loc: Vec<String> = loc.collect();
                (loc.join("."), e.code.into_owned())
            })
            .collect()
    })
}

fn valid() -> Value {
    json!({"hex": "0x1F", "count": 3, "percent": 40, "tag": "ab"})
}

#[test]
fn plain_replaces_coercion_and_constraints() {
    let model = parse(valid()).unwrap();
    assert_eq!(model.hex, 31);
    // `ge = 10` belongs to the standard preparation, which is replaced.
    let mut input = valid();
    input["hex"] = json!(3);
    assert_eq!(parse(input).unwrap().hex, 3);
    input = valid();
    input["hex"] = json!("zz");
    let want = vec![("body.hex".to_owned(), "hex".to_owned())];
    assert_eq!(parse(input).unwrap_err(), want);
}

#[test]
fn wrap_can_recover_from_the_handler() {
    let mut input = valid();
    input["count"] = json!(-4);
    assert_eq!(parse(input.clone()).unwrap().count, 0);
    input["count"] = json!("not a number");
    assert_eq!(parse(input).unwrap().count, 0);
}

#[test]
fn wrap_sees_the_coerced_value_after_the_handler() {
    let mut input = valid();
    input["percent"] = json!("250");
    assert_eq!(parse(input.clone()).unwrap().percent, 100);
    input["percent"] = json!(-1);
    let code = "greater_than_equal".to_owned();
    let want = vec![("body.percent".to_owned(), code)];
    assert_eq!(parse(input).unwrap_err(), want);
}

#[test]
fn before_runs_first_and_wrap_can_report_handler_errors() {
    let mut input = valid();
    input["tag"] = json!("  ab  ");
    assert_eq!(parse(input.clone()).unwrap().tag, "ab");
    input["tag"] = json!(" a ");
    let at = |code: &str| ("body.tag".to_owned(), code.to_owned());
    let want = vec![at("too_short"), at("tag_rejected")];
    assert_eq!(parse(input).unwrap_err(), want);
}

/// Generic models with `#[model_config(hooks)]` call the hooks directly.
#[derive(Debug, Serialize, Deserialize, Validate, Schema)]
#[model_config(hooks)]
pub struct Boxed<T> {
    item: T,
    #[field(ge = 1)]
    size: i64,
}

#[model_hooks]
impl<T> Boxed<T> {
    #[field_validator("size", mode = "wrap")]
    fn one_if_bad(value: &mut Value, run: &mut FieldHandler<'_>) -> Outcome {
        if run.try_run(value).is_err() {
            *value = json!(1);
        }
        Ok(())
    }
}

#[test]
fn generic_models_run_wrap_validators() {
    let input = json!({"item": "x", "size": 0});
    let boxed: Boxed<String> = parse_value(input, Ctx::new()).unwrap();
    assert_eq!(boxed.size, 1);
}

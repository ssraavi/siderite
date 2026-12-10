//! `Validate` and `Schema` for the column types of the ORM: `chrono` dates
//! and times, [`uuid::Uuid`] and [`rust_decimal::Decimal`].
//!
//! Model and API types can therefore hold these directly. Each is a JSON
//! string on the wire; `prepare` parses it with the same `FromStr` the
//! Serde implementation uses, so input that passes `prepare` also
//! deserializes. A lax (non-strict) decimal also accepts a JSON number,
//! normalised to its string form. Constrained alternatives live in
//! [`crate::types`] (`Uuid`, `Decimal<MAX_DIGITS, DECIMAL_PLACES>`).
//! Their `Dump` implementations are in [`crate::dump`].

use std::str::FromStr;

use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use rust_decimal::Decimal;
use serde_json::Value;

use crate::context::ValidationContext;
use crate::schema::{Schema, SchemaObject, SchemaRegistry};
use crate::types::number_to_decimal;
use crate::validate::{Validate, json_type};

/// Error codes and wording for one string-encoded type.
struct Kind {
    /// Code when the input is not a string (`datetime_type`).
    type_code: &'static str,
    /// Code when the string does not parse (`datetime_parsing`).
    parse_code: &'static str,
    /// Human name used in messages (`datetime`).
    name: &'static str,
}

/// Check that `input` is a string that parses as `T`.
///
/// Args:
///     input: Raw value of the field.
///     ctx: Context collecting errors.
///     kind: Codes and wording for `T`.
fn prepare_parsed<T>(input: &Value, ctx: &mut ValidationContext, kind: &Kind)
where
    T: FromStr,
{
    let Value::String(text) = input else {
        let got = json_type(input);
        ctx.error(
            kind.type_code,
            format!("expected a {} string, got {got}", kind.name),
        );
        return;
    };
    if text.parse::<T>().is_err() {
        ctx.error(
            kind.parse_code,
            format!("input is not a valid {}", kind.name),
        );
    }
}

/// `Validate` and `Schema` for types parsed from a JSON string.
macro_rules! string_column {
    ($($ty:ty => $type_code:literal, $parse_code:literal,
        $name:literal, $format:literal;)*) => {$(
        impl Validate for $ty {
            fn prepare(input: &mut Value, ctx: &mut ValidationContext) {
                let kind = Kind {
                    type_code: $type_code,
                    parse_code: $parse_code,
                    name: $name,
                };
                prepare_parsed::<$ty>(input, ctx, &kind);
            }
        }

        impl Schema for $ty {
            fn schema(_: &mut SchemaRegistry) -> SchemaObject {
                SchemaObject::of_type("string").with("format", $format)
            }
        }
    )*};
}

string_column! {
    DateTime<Utc> =>
        "datetime_type", "datetime_parsing", "datetime", "date-time";
    DateTime<FixedOffset> =>
        "datetime_type", "datetime_parsing", "datetime", "date-time";
    NaiveDateTime =>
        "datetime_type", "datetime_parsing", "datetime", "date-time";
    NaiveDate => "date_type", "date_parsing", "date", "date";
    NaiveTime => "time_type", "time_parsing", "time", "time";
    uuid::Uuid => "uuid_type", "uuid_parsing", "UUID", "uuid";
}

impl Validate for Decimal {
    fn prepare(input: &mut Value, ctx: &mut ValidationContext) {
        if let Value::Number(number) = &*input
            && !ctx.is_strict()
        {
            match number_to_decimal(number) {
                Ok(parsed) => *input = Value::String(parsed.to_string()),
                Err(error) => ctx.push(error),
            }
            return;
        }
        let kind = Kind {
            type_code: "decimal_type",
            parse_code: "decimal_parsing",
            name: "decimal",
        };
        prepare_parsed::<Decimal>(input, ctx, &kind);
    }
}

impl Schema for Decimal {
    fn schema(_: &mut SchemaRegistry) -> SchemaObject {
        SchemaObject::of_type("string").with("format", "decimal")
    }
}

#[cfg(test)]
mod tests;

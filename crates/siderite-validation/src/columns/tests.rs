#![allow(clippy::unwrap_used)]

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use rust_decimal::Decimal;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::context::ValidationContext;
use crate::dump::{Dump, DumpOptions};
use crate::schema::{Schema, schema_for};
use crate::types::prepare_codes;
use crate::validate::Validate;

const UUID: &str = "550e8400-e29b-41d4-a716-446655440000";

/// Codes `prepare` reports for `input`, in lax mode.
fn codes<T: Validate>(input: Value) -> Vec<String> {
    prepare_codes::<T>(input, ValidationContext::new()).1
}

/// `prepare` accepts `input` and Serde then deserializes it.
fn accepts<T: Validate + DeserializeOwned>(input: Value) -> T {
    let (out, codes) = prepare_codes::<T>(input, ValidationContext::new());
    assert!(codes.is_empty(), "{codes:?}");
    serde_json::from_value(out).unwrap()
}

#[test]
fn dates_and_times_parse_like_serde() {
    let at: DateTime<Utc> = accepts(json!("2026-12-10T06:30:00+05:30"));
    assert_eq!(at.to_rfc3339(), "2026-12-10T01:00:00+00:00");
    let _: DateTime<Utc> = accepts(json!("2026-12-10T01:00:00Z"));
    let _: NaiveDateTime = accepts(json!("2026-12-10T01:00:00"));
    let day: NaiveDate = accepts(json!("2026-12-10"));
    assert_eq!(day, NaiveDate::from_ymd_opt(2026, 12, 10).unwrap());
    let _: NaiveTime = accepts(json!("23:59:58.5"));
}

#[test]
fn bad_dates_and_times_report_pydantic_codes() {
    assert_eq!(
        codes::<DateTime<Utc>>(json!("yesterday")),
        ["datetime_parsing"]
    );
    assert_eq!(
        codes::<DateTime<Utc>>(json!(1_700_000_000)),
        ["datetime_type"]
    );
    assert_eq!(codes::<NaiveDate>(json!("2026-02-30")), ["date_parsing"]);
    assert_eq!(codes::<NaiveDate>(json!(null)), ["date_type"]);
    assert_eq!(codes::<NaiveTime>(json!("25:00:00")), ["time_parsing"]);
}

#[test]
fn uuids_parse_like_serde() {
    let id: uuid::Uuid = accepts(json!(UUID));
    assert_eq!(id.to_string(), UUID);
    assert_eq!(codes::<uuid::Uuid>(json!("nope")), ["uuid_parsing"]);
    assert_eq!(codes::<uuid::Uuid>(json!(7)), ["uuid_type"]);
}

#[test]
fn decimals_accept_numbers_only_when_lax() {
    let price: Decimal = accepts(json!("12.50"));
    assert_eq!(price.to_string(), "12.50");
    let lax: Decimal = accepts(json!(3));
    assert_eq!(lax, Decimal::from(3));
    let strict = ValidationContext::new().with_strict(true);
    assert_eq!(
        prepare_codes::<Decimal>(json!(3), strict).1,
        ["decimal_type"]
    );
    assert_eq!(codes::<Decimal>(json!("twelve")), ["decimal_parsing"]);
    assert_eq!(codes::<Decimal>(json!(true)), ["decimal_type"]);
}

#[test]
fn schemas_are_formatted_strings() {
    fn format<T: Schema + 'static>() -> Value {
        let schema = serde_json::to_value(schema_for::<T>().0).unwrap();
        assert_eq!(schema["type"], "string", "{schema}");
        schema["format"].clone()
    }
    assert_eq!(format::<DateTime<Utc>>(), "date-time");
    assert_eq!(format::<NaiveDateTime>(), "date-time");
    assert_eq!(format::<NaiveDate>(), "date");
    assert_eq!(format::<NaiveTime>(), "time");
    assert_eq!(format::<uuid::Uuid>(), "uuid");
    assert_eq!(format::<Decimal>(), "decimal");
}

#[test]
fn dump_writes_the_serde_form() {
    let day = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
    let dumped = day.dump(&DumpOptions::new()).unwrap();
    assert_eq!(dumped, json!("2026-12-10"));
    let price = Decimal::new(1250, 2);
    assert_eq!(price.dump(&DumpOptions::new()).unwrap(), json!("12.50"));
}

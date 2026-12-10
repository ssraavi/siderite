//! ORM column types (`chrono`, `uuid`, `rust_decimal`) as validated,
//! documented fields, on one struct that is also a `Model`.

use serde_json::json;
use siderite::orm::rust_decimal::Decimal;
use siderite::orm::uuid::Uuid;
use siderite::prelude::*;
use siderite::validation::{Dump, DumpOptions, ValidationContext, parse_value};

#[derive(Model, Validate, Schema, Serialize, Deserialize, Debug, Clone)]
#[model(table = "invoices")]
struct Invoice {
    #[field(primary_key, auto)]
    id: i64,
    reference: Uuid,
    total: Decimal,
    issued_on: orm::chrono::NaiveDate,
    paid_at: Option<DateTime<Utc>>,
}

fn input() -> serde_json::Value {
    json!({
        "id": 1,
        "reference": "550e8400-e29b-41d4-a716-446655440000",
        "total": "99.90",
        "issued_on": "2026-12-10",
        "paid_at": "2026-12-10T06:30:00Z",
    })
}

#[test]
fn valid_input_round_trips_through_dump() {
    let ctx = ValidationContext::new();
    let invoice: Invoice = parse_value(input(), ctx).unwrap();
    assert_eq!(invoice.total.to_string(), "99.90");
    let dumped = invoice.dump(&DumpOptions::new()).unwrap();
    assert_eq!(dumped["issued_on"], "2026-12-10");
    assert_eq!(dumped["paid_at"], "2026-12-10T06:30:00Z");
    assert_eq!(dumped["total"], "99.90");
}

#[test]
fn every_bad_column_is_reported() {
    let mut bad = input();
    bad["reference"] = json!("nope");
    bad["total"] = json!("lots");
    bad["issued_on"] = json!("2026-13-01");
    bad["paid_at"] = json!(5);
    let errors = parse_value::<Invoice>(bad, ValidationContext::new())
        .unwrap_err()
        .errors;
    let codes: Vec<&str> = errors.iter().map(|e| e.code.as_ref()).collect();
    assert_eq!(
        codes,
        [
            "uuid_parsing",
            "decimal_parsing",
            "date_parsing",
            "datetime_type"
        ]
    );
}

#[test]
fn schema_documents_the_formats() {
    let (_, registry) = siderite::validation::schema_for::<Invoice>();
    let components = registry.into_components().unwrap();
    let doc = components["Invoice"].clone().into_value();
    let props = &doc["properties"];
    assert_eq!(props["reference"]["format"], "uuid");
    assert_eq!(props["total"]["format"], "decimal");
    assert_eq!(props["issued_on"]["format"], "date");
    let paid = props["paid_at"].to_string();
    assert!(paid.contains("date-time"), "{paid}");
}

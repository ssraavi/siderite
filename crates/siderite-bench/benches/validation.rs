//! Validation and serialization of derived models without HTTP: parsing
//! with field rules, the error path, and dumping through `Dump`.
//!
//! Every function here uses API that 0.1.0 already had, so the same file
//! measures both releases (see `scripts/bench_compare.py`).
#![allow(clippy::unwrap_used, missing_docs)]

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use serde_json::{Value, json};
use siderite::prelude::*;
use siderite::validation::dump::DumpSerialize;
use siderite::validation::{Dump, DumpOptions, ValidationContext as Ctx};
use siderite::validation::{parse_json, parse_value};
use std::hint::black_box;

/// `value` dumped with `opts` straight to JSON bytes.
fn json<T: Dump>(value: &T, opts: &DumpOptions) -> Vec<u8> {
    serde_json::to_vec(&DumpSerialize(value, opts)).unwrap()
}

/// Line item nested inside [`Order`].
#[derive(Debug, Clone, Serialize, Deserialize, Validate, Schema)]
#[serde(rename_all = "camelCase")]
struct Line {
    #[field(min_length = 1, max_length = 64)]
    sku: String,
    #[field(ge = 1, le = 1000)]
    quantity: i64,
    note: Option<String>,
}

/// An order with string, numeric, optional and nested list fields.
#[derive(Debug, Clone, Serialize, Deserialize, Validate, Schema)]
#[serde(rename_all = "camelCase")]
struct Order {
    #[field(min_length = 1, max_length = 100)]
    customer_name: String,
    #[field(ge = 0, le = 1_000_000)]
    total_cents: i64,
    coupon: Option<String>,
    tags: Vec<String>,
    lines: Vec<Line>,
}

/// Lines per order in every workload.
const LINES: usize = 20;

/// A valid order with [`LINES`] lines; every other line has no note.
fn order_json() -> Value {
    let lines: Vec<Value> = (0..LINES)
        .map(|i| {
            let note = (i % 2 == 0).then(|| format!("note-{i}"));
            json!({"sku": format!("sku-{i}"), "quantity": i + 1,
                   "note": note})
        })
        .collect();
    json!({
        "customerName": "Ada Lovelace",
        "totalCents": 12_345,
        "coupon": null,
        "tags": ["priority", "gift", "eu"],
        "lines": lines,
    })
}

/// [`order_json`] with one rule broken on every line.
fn invalid_json() -> Value {
    let mut value = order_json();
    for line in value["lines"].as_array_mut().unwrap() {
        line["quantity"] = json!(0);
    }
    value
}

fn bench_parse(c: &mut Criterion) {
    let valid = order_json();
    let text = serde_json::to_string(&valid).unwrap();
    let invalid = invalid_json();
    let parsed: Order = parse_value(valid.clone(), Ctx::new()).unwrap();
    assert_eq!(parsed.lines.len(), LINES);
    let errors = parse_value::<Order>(invalid.clone(), Ctx::new());
    assert!(errors.is_err());

    let mut group = c.benchmark_group("validation");
    group.bench_function("parse_value/valid", |b| {
        b.iter_batched(
            || valid.clone(),
            |v| parse_value::<Order>(v, Ctx::new()).unwrap(),
            BatchSize::SmallInput,
        );
    });
    group.bench_function("parse_json/valid", |b| {
        b.iter(|| parse_json::<Order>(black_box(&text), Ctx::new()).unwrap());
    });
    group.bench_function("parse_value/invalid_20_errors", |b| {
        b.iter_batched(
            || invalid.clone(),
            |v| parse_value::<Order>(v, Ctx::new()).unwrap_err(),
            BatchSize::SmallInput,
        );
    });
    group.bench_function("serde_json/from_str_floor", |b| {
        b.iter(|| serde_json::from_str::<Order>(black_box(&text)).unwrap());
    });
    group.finish();
}

fn bench_dump(c: &mut Criterion) {
    let order: Order = parse_value(order_json(), Ctx::new()).unwrap();
    let full = DumpOptions::new();
    let slim = DumpOptions::new().exclude_none();
    let dumped = order.dump(&slim).unwrap();
    assert!(dumped.get("coupon").is_none());

    let mut group = c.benchmark_group("serialization");
    group.bench_function("dump_value/default", |b| {
        b.iter(|| black_box(&order).dump(&full).unwrap());
    });
    group.bench_function("dump_value/exclude_none", |b| {
        b.iter(|| black_box(&order).dump(&slim).unwrap());
    });
    group.bench_function("json_bytes/default", |b| {
        b.iter(|| json(black_box(&order), &full));
    });
    group.bench_function("json_bytes/exclude_none", |b| {
        b.iter(|| json(black_box(&order), &slim));
    });
    group.bench_function("json_bytes/serde_floor", |b| {
        b.iter(|| serde_json::to_vec(black_box(&order)).unwrap());
    });
    group.finish();
}

criterion_group!(benches, bench_parse, bench_dump);
criterion_main!(benches);

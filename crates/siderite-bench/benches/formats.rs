//! Serialization features new in 0.2.0: MessagePack bodies and
//! `exclude_unset` dumps of models that track their set fields.
#![allow(clippy::unwrap_used, missing_docs)]

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use serde_json::{Value, json};
use siderite::msgpack::to_msgpack;
use siderite::prelude::*;
use siderite::validation::dump::DumpSerialize;
use siderite::validation::parse_value;
use siderite::validation::{Dump, DumpOptions, ValidationContext as Ctx};
use std::hint::black_box;

/// `value` dumped with `opts` straight to JSON bytes.
fn json<T: Dump>(value: &T, opts: &DumpOptions) -> Vec<u8> {
    serde_json::to_vec(&DumpSerialize(value, opts)).unwrap()
}

/// One row of [`Report`].
#[derive(Debug, Serialize, Deserialize, Validate, Schema)]
#[serde(rename_all = "camelCase")]
struct Entry {
    id: u32,
    label: String,
    score: f64,
    note: Option<String>,
}

/// A response body with a list of entries.
#[derive(Debug, Serialize, Deserialize, Validate, Schema)]
#[serde(rename_all = "camelCase")]
struct Report {
    title: String,
    entries: Vec<Entry>,
}

/// A PATCH body whose dump keeps only the fields the client sent.
#[derive(Debug, Serialize, Deserialize, Validate, Schema)]
#[serde(rename_all = "camelCase")]
struct Patch {
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    dark_mode: bool,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    timezone: Option<String>,
    #[serde(default)]
    newsletter: bool,
    #[field(fields_set)]
    #[serde(default, skip_serializing)]
    set: FieldsSet,
}

/// Entries per report.
const ENTRIES: u32 = 100;

fn report() -> Report {
    let entries = (0..ENTRIES)
        .map(|id| Entry {
            id,
            label: format!("entry-{id}"),
            score: f64::from(id) * 1.5,
            note: (id % 3 == 0).then(|| "checked".to_owned()),
        })
        .collect();
    Report {
        title: "weekly".to_owned(),
        entries,
    }
}

fn patch_input() -> Value {
    json!({"displayName": "Ada", "darkMode": true})
}

fn bench_formats(c: &mut Criterion) {
    let report = report();
    let full = DumpOptions::new();
    let json_len = serde_json::to_vec(&DumpSerialize(&report, &full))
        .unwrap()
        .len();
    let pack_len = to_msgpack(&report, &full).unwrap().len();
    assert!(pack_len < json_len, "{pack_len} >= {json_len}");

    let mut group = c.benchmark_group("formats");
    group.bench_function("report_100/json", |b| {
        b.iter(|| json(black_box(&report), &full));
    });
    group.bench_function("report_100/msgpack", |b| {
        b.iter(|| to_msgpack(black_box(&report), &full).unwrap());
    });

    let patch: Patch = parse_value(patch_input(), Ctx::new()).unwrap();
    let unset = DumpOptions::new().exclude_unset();
    let sent = serde_json::to_value(DumpSerialize(&patch, &unset)).unwrap();
    assert_eq!(sent, patch_input());
    group.bench_function("patch/parse_tracking_set", |b| {
        b.iter_batched(
            patch_input,
            |v| parse_value::<Patch>(v, Ctx::new()).unwrap(),
            BatchSize::SmallInput,
        );
    });
    group.bench_function("patch/json_default", |b| {
        b.iter(|| json(black_box(&patch), &full));
    });
    group.bench_function("patch/json_exclude_unset", |b| {
        b.iter(|| json(black_box(&patch), &unset));
    });
    group.bench_function("patch/msgpack_exclude_unset", |b| {
        b.iter(|| to_msgpack(black_box(&patch), &unset).unwrap());
    });
    group.finish();
}

criterion_group!(benches, bench_formats);
criterion_main!(benches);

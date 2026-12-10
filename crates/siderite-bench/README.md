# siderite-bench

Criterion benchmarks for siderite (spec section 54). Not published.

```bash
cargo bench -p siderite-bench -- --warm-up-time 1 --measurement-time 2
```

## Benchmarks

- `routing`: dispatch through siderite's `RouterService` versus a raw axum
  `Router` with the same routes (a static route and a `{id}` path parameter),
  driven in process with `tower::ServiceExt::oneshot`.
- `extract`: a JSON echo handler using siderite's validating `Json<T>`
  (`#[derive(Validate, Schema, Deserialize)]` model) versus raw `axum::Json`;
  plus response serialization (`Json<T>` into a response through `Dump`
  with streaming serialization versus value-tree construction, raw
  `axum::response::IntoResponse`, and `serde_json::to_vec`).
- `orm`: `QuerySet` builder to `QueryPlan`, SQL compilation of that plan for
  SQLite and PostgreSQL, and fetching 100 rows from in-memory SQLite on
  the native backend (`NativeSqliteBackend`). `orm/decode_100_rows` decodes already
  fetched rows into models with no driver involved, by cloning
  (`borrowed`, `Model::from_row`), by moving with a by-name lookup per
  row (`moved`, `Model::from_row_mut`, the `select_related` path) and by
  moving through one position plan for the shared header (`planned`,
  `Model::from_cells`, the path `QuerySet::all` takes over a backend's
  rows). On the native SQLite backend `QuerySet::all` skips the rows and
  decodes driver rows straight into models.
  `orm/get_by_pk` benchmarks primary-key lookups through the ORM and through
  in-memory `rusqlite` as the floor.
- `cache`: in-process route cache hits, refreshes, and write invalidation
  followed by a refill, all backed by `MemoryCache`.
- `drivers`: the same ORM workloads on native SQLite, and on PostgreSQL,
  MySQL and MongoDB when `DATABASE_URL`, `MYSQL_URL` and `MONGODB_URL`
  are set.
- `mongo`: MongoDB reads and inserts through the ORM, the raw driver and
  a hand-rolled `OP_MSG` floor (needs `MONGODB_URL`).
- `validation`: parsing a nested model with field rules (valid input and
  20 rule errors) and dumping it to a value tree or JSON bytes, with
  `serde_json` as the floor. Uses only 0.1-era API, so it runs on both
  releases.
- `formats`: MessagePack versus JSON bodies through `Dump`, and
  `exclude_unset` dumps of a model with a `fields_set` tracker.
- `migrations`: project state from ten models, the autodetector, DDL per
  backend, migration graph build and applying the initial migration to
  in-memory SQLite.
- `orm_features`: `prefetch_related` (reverse foreign key, many-to-many,
  multi-hop) next to the N+1 loop it replaces, `select_related`, `ROWS`
  and `RANGE` window frames and `ArrayAgg` on every backend whose URL is
  set (SQLite always), plus window compilation per dialect.

## Comparing releases

Run the benches in a worktree of the previous tag and on the candidate,
then compare the two `target/criterion` trees:

```bash
git worktree add ../base v0.1.0
# copy portable benches (validation, migrations, drivers) into ../base,
# swapping in that release's backend types, then in each tree:
cargo bench -p siderite-bench -- --warm-up-time 2 --measurement-time 4
python3 scripts/bench_compare.py ../base/target/criterion target/criterion
```

A change is flagged only when it exceeds `--threshold` percent (10 by
default) and the confidence intervals do not overlap; the script exits
non-zero when anything regressed. Re-run flagged ids with a longer
`--measurement-time` before trusting them.

## Results

Measured on 2026-12-07 on an Apple M2 (arm64, macOS 26.6.2) with
Rust 1.100.1 and Criterion 0.8.2. Values are median point estimates per
iteration. The workspace release profile uses fat LTO and one codegen unit.

```bash
cargo bench --locked -p siderite-bench \
  --bench routing --bench extract --bench orm --bench cache \
  -- --warm-up-time 1 --measurement-time 2 --sample-size 30
```

| Benchmark | Median |
|---|---|
| `routing/axum/path_param` | 759 ns |
| `routing/axum/static` | 569 ns |
| `routing/siderite/path_param` | 1.09 µs |
| `routing/siderite/static` | 909 ns |
| `extract/axum/json_respond` | 1.66 µs |
| `extract/siderite/json_validate_respond` | 2.97 µs |
| `response_serialization/axum/response` | 376 ns |
| `response_serialization/serde_json/to_vec` | 86 ns |
| `response_serialization/siderite/dump` | 338 ns |
| `response_serialization/siderite/value_tree_reference` | 914 ns |
| `orm/compile/postgres` | 458 ns |
| `orm/compile/sqlite` | 439 ns |
| `orm/decode_100_rows/borrowed` | 7.04 µs |
| `orm/decode_100_rows/moved` | 3.70 µs |
| `orm/decode_100_rows/planned` | 5.21 µs |
| `orm/get_by_pk/build_compile` | 859 ns |
| `orm/get_by_pk/rusqlite` | 256 ns |
| `orm/get_by_pk/siderite` | 1.85 µs |
| `orm/queryset_build` | 1.22 µs |
| `orm/sqlite_fetch_100_rows` | 14.09 µs |
| `route_cache/hit` | 2.77 µs |
| `route_cache/refresh_fill` | 4.08 µs |
| `route_cache/write_then_fill` | 3.56 µs |

Notes on what is measured:

- Routing and extract iterations include building the request and cloning the
  service, for both sides equally.
- `response_serialization/siderite/dump` streams response JSON directly without
  allocating an intermediate JSON tree and preserves custom dump hooks and
  field filtering.
- `response_serialization/siderite/value_tree_reference` preserves the previous
  value-tree serialization algorithm as an in-run control.
- `serde_json/to_vec` serializes the raw model to bytes without constructing an HTTP response.
- `orm/sqlite_fetch_100_rows` runs `Widget::objects(&db).all()` against an
  in-memory native SQLite database seeded with 100 rows, decoding driver
  rows directly into model fields.
- `orm/get_by_pk` measures primary-key point lookups through the ORM and
  in-memory `rusqlite`.
- Criterion HTML reports with plots are written to `target/criterion/report/index.html`.

## End-to-end HTTP benchmarks

Throughput against equivalent FastAPI apps, measured with ApacheBench on the
same machine (median of 3 runs, 0 failures), is documented in
[`docs/BENCHMARKS.md`](../../docs/BENCHMARKS.md) and on the website's
[benchmarks page](https://ssraavi.github.io/siderite/contributing/benchmarks/):
plain-HTTP routes from `examples/hello_world` plus a minimal Todo API on
SQLite, PostgreSQL, MySQL and MongoDB. Those automated harnesses live in
[`benchmarks/`](../../benchmarks/) and are driven via `python3 benchmarks/run_benchmarks.py`.

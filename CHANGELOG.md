# Changelog

## [Unreleased]

### Changed (breaking)
- **Framework features:** `siderite-web` compiles in only what an app
  enables. Defaults: `http2`, `openapi`, `orm`, `regex`, `url`. Opt-in:
  `ws`, `forms`, `multipart`, `compression` (`compression-gzip`,
  `compression-br`), `static-files`, `cache` and `json-logs` (was always
  on). `#[derive(Model)]`, `#[ws]`, `#[field(pattern)]` and
  `#[field(url)]` fail to compile with a message naming the missing
  feature. Without `openapi` no docs routes are served (`App::openapi`
  and `openapi export` still work); without `orm` there is no
  `siderite::orm`, `query!`, `App::database` or `Page::fetch`.
  `siderite-core`, `siderite-validation` and `siderite-config` carry the
  same features. The workspace's axum and tower-http dependencies are
  minimal (no `form`, `multipart`, `ws`, `fs`, compression). See
  "Upgrading to 0.3" and the new "Feature flags" reference.
- **CLI:** `migrate`, `rollback` and `showmigrations` moved from
  `runtime` to a new `siderite-cli` feature `migrate`, which every engine
  feature (`sqlite`, `postgres`, `mysql`, `mongodb`), `dev` and `ai`
  turn on. An app without a database leaves the migration runner out,
  and its `check` skips the migration graph. Hello world: 3.22 MiB ->
  2.33 MiB stripped.
- **CLI:** `AppCli` commands are split into `siderite-cli` features:
  `runtime` (run, check, routes),
  `dev` (makemigrations, squashmigrations, inspectmigrations, openapi
  export, dbshell, seed) and `ai`. The default keeps all three for 0.3;
  `siderite new` writes `default-features = false` with `runtime` plus a
  `dev` app feature that the `siderite` tool enables for every `cargo
  run`. A compiled-out command names the feature to enable.
  `siderite-migrations` gates the autodetector, squashing and
  `make_migrations` behind a new default `autodetect` feature. Hello
  world: 4.34 MiB -> 3.22 MiB stripped.
- **Backends:** SQLite is opt-in. `siderite-backends` has no default
  feature (was `sqlite-native`) and `siderite-cli` no longer forces it;
  enable `siderite-cli`'s new `sqlite` feature in apps that use SQLite.
  A `sqlite:` URL in a build without it is a clear error naming the
  feature. Hello world drops from 6.67 MiB to 4.34 MiB stripped. See
  "Upgrading to 0.3".
- **CLI:** `makemigrations` and `squashmigrations` run without a
  database handle (`siderite_migrations::cli::run_offline`);
  `connect::scratch_db` needs the `sqlite` feature. `cargo install
  siderite-cli` needs `--features sqlite` for SQLite (release binaries
  include it).
- **PostgreSQL:** Exhaustive `NativePgOptions` struct literals need the new
  `pooler` field. Use `..NativePgOptions::default()` for automatic detection.

### Added
- **PostgreSQL / Supabase:** transaction-mode poolers (Supabase's port
  6543, PgBouncer) work. Statements are sent unnamed, the time zone is
  set per transaction, and new connections learn user-defined types.
  A `*.pooler.supabase.com:6543` URL is detected; elsewhere add
  `pooler=transaction` or `pgbouncer=true`. New URL keys
  `statement_cache` and `session_port`, and `NativePgOptions::pooler`
  (`PoolerMode`). Migrations take their lock on the session endpoint
  (port 5432 on Supabase). `session_setup` is refused in transaction
  mode. `dbshell` drops these keys before calling `psql`.
- **PostgreSQL:** `postgres::scope::{Scope, scoped}` start every
  transaction with `set_config(..., true)` settings: a role,
  `request.jwt.claims` (`Scope::supabase`) for row-level security, or
  `search_path`. New `Backend::begin_with_script` (default: `begin`
  then the script; one round trip on native PostgreSQL) and
  `Db::backend`. See the new Supabase guide.
- **CLI:** `siderite new` writes `siderite-web` with
  `default-features = false` and the features the templates use
  (`http2`, `openapi`, and `orm` with a database); `--database none`
  disables the facade's `orm` feature and omits the engine, the migration
  runner, `migrations/` and the `[databases]` settings. Template version 4.
- **CLI:** `siderite check` (through the tool) and `siderite doctor` warn
  with `features.W001` when the code uses a `siderite-web` feature the
  manifest leaves off (`#[ws]`, `Form`, `Compression`, `#[derive(Model)]`,
  `log.json = true`, ...), naming the feature to add.
- **Docs:** "Binary size" guide: measured sizes per step, trimming
  features, static musl builds (`static-pie`, scratch images, allocator
  note) and `cargo bloat`.
- **Docs:** "Feature flags" reference: every `siderite-web`,
  `siderite-cli` and lower-level crate feature, its default and what it
  pulls in.
- **CLI:** `siderite new` writes a size-optimised `[profile.release]`
  (`lto = "fat"`, `codegen-units = 1`, `strip = "symbols"`); unwinding
  stays on. `siderite doctor` warns with `doctor.W007` when an existing
  app's root `Cargo.toml` lacks it, and prints the table to add.
- **Docs:** "Deploying and release builds" guide: the profile, opt-in
  `opt-level = "z"` and `panic = "abort"`, and their trade-offs.
- **CI:** `scripts/size-report.sh` measures the example apps' release
  binaries as a user's app builds them; a CI job fails when a stripped
  size grows more than 5% over `benchmarks/size-baseline.json`.

### Fixed
- **MongoDB:** Simple comparisons in join conditions can use indexes on the
  joined collection. Paginated joins ordered by the base collection's primary
  key can read in index order and stop once the page is filled.

## [0.2.1] - 2026-12-10

Documentation, tooling and one additive validation feature; no breaking
changes from 0.2.0.

### Added
- **Validation:** `DateTime<Utc>`, `DateTime<FixedOffset>`,
  `NaiveDateTime`, `NaiveDate`, `NaiveTime`, `uuid::Uuid` and
  `rust_decimal::Decimal` implement `Validate`, `Schema` and `Dump`, so a
  `Model` with timestamp, UUID or decimal columns can also derive
  `Validate` and `Schema`. Pydantic error codes (`datetime_parsing`,
  `date_type`, `uuid_parsing`, ...); OpenAPI formats `date-time`, `date`,
  `time`, `uuid`, `decimal`.
- **Docs:** every published crate has a README for its crates.io page:
  what the crate does, installation, examples, features and links (#73).
- **Benchmarks:** Criterion benches for validation and serialization,
  MessagePack and `exclude_unset`, migrations, and prefetch,
  `select_related`, window frames and `ArrayAgg` on SQLite, PostgreSQL,
  MySQL and MongoDB; MongoDB in the driver comparison;
  `scripts/bench_compare.py` to diff two Criterion runs; recorded 0.2.0
  versus 0.1.0 results (#71).
- **Docs:** the 0.2.0 benchmark results in the README, the benchmarks
  page and `docs/BENCHMARKS.md`, with every bench target and
  `scripts/bench_compare.py` documented (#75).
- **Docs:** docs.rs builds every crate with all features, so optional
  backends and integrations are documented.

### Changed
- **CLI:** `siderite new` depends on the crates.io release matching the
  CLI's version instead of the repository's `master` branch; `--path`
  still points at a local checkout.
- **Docs:** installation, README and CLI guide install from crates.io
  (`siderite-web = "0.2"`, `cargo install siderite-cli`) and explain that
  `siderite-backends` is a separate dependency; the API rustdoc page links
  each crate's docs.rs page.

### Fixed
- **Release:** the workflow can publish the crates of an existing tag
  (`publish_tag` input), and the crates.io ownership check accepts the
  project's former repository URL (#72).
- **CLI:** `siderite --help` lists each command group once, in order,
  instead of repeating group headings.

## [0.2.0] - 2026-12-09

Upgrading from 0.1: see
[Upgrading to 0.2](https://ssraavi.github.io/siderite/start/upgrading/)
(SQLx removal, bson 3, Rust 1.100.1).

### Added
- **ORM (MongoDB):** QuerySet parity: inner and left joins
  (`join`, `select_related`) through `$lookup`, `EXISTS`, `IN` and
  scalar subqueries, window functions through `$setWindowFields`,
  `DISTINCT ON`, `ArrayAgg` and set operations outside transactions.
  `MongoBackend::raw_cursor_command` streams BSON results. See the backend
  matrix for the remaining capability errors.
- **Migrations (MongoDB):** feature `mongodb` on `siderite-migrations` and
  `siderite-cli` runs the same JSON migrations against MongoDB:
  collections, validators, lossless field conversions, default backfills,
  named and unique (partial for nullable keys) indexes, history in
  `siderite_migrations`, a lock document, an operation journal that
  `inspectmigrations` reports after a crash, and Extended JSON output for
  `--dry-run`. Foreign keys, check expressions and `RunSQL` are rejected.
- **CLI:** `siderite generate model` accepts relations
  (`ForeignKey<Target>`, `OneToOne<Target>`), text-backed enums
  (`Enum<Draft,Published>`) and database defaults (`field:type=DEFAULT`),
  and `#[orm(db_default = ..)]` accepts finite float literals.
- **Background tasks:** durable `TaskQueue` adapters with at-least-once
  delivery, behind the `task-redis` and `task-rabbitmq` features of
  `siderite-web`. `RedisTaskQueue` (Redis 6.2+) hands out deliveries under
  fenced visibility leases, so a stale delivery cannot acknowledge work
  another worker has claimed, and drops entries whose payload is missing.
  `RabbitMqTaskQueue` uses durable queues, persistent messages and
  publisher confirms, and reconnects on the next operation after a
  connection failure. Workers `receive`, dispatch on `TaskPayload::name()`,
  `decode` the typed task and `ack` or `reject(requeue)`. Both accept TLS
  URLs (`rediss://`, `amqps://`).
- **CLI (Windows):** `siderite dev` and the other process-owning commands
  run each child in a Job Object that contains its whole process tree, ask
  it to stop with Ctrl+Break and kill what remains after the grace period.
  The HTTP server also shuts down gracefully on Windows console events
  (Ctrl+Break, close, logoff, shutdown). A `windows-process` CI job tests
  the shutdown path.
- **Validation:** `#[field(serialization_alias = "x")]` may now differ
  from the Serde key, like Pydantic's separate validation and
  serialization aliases. `Dump` output (and so `Json<T>` responses)
  writes the alias, input keeps the Serde key and `validation_alias`, and
  the schema documents the input key as `writeOnly` and the output key as
  `readOnly`. Enum variants reject it, as do output names that collide
  with another field's input or output name.
- **Validation:** `wrap` and `plain` field validator modes.
  `#[field_validator("f", mode = "plain")]` replaces the field type's
  coercion and the field's constraints; `mode = "wrap"` receives a
  `FieldHandler` whose `run` / `try_run` perform them, so the validator
  can adjust the value around them or recover from their errors.
  `ModelHooks` gains `prepare_field`, which defaults to the previous
  behaviour, so hand-written implementations keep compiling.
- **Validation:** `DumpOptions::exclude_unset`. A model opts in with a
  `#[field(fields_set)] #[serde(default, skip_serializing)]` field of the
  new `FieldsSet` type, which validation fills with the fields present in
  the input (Pydantic's `model_fields_set`); the client cannot set it.
  Untracked models and values built in code dump every field.
  `model::prepare_object` now returns the present fields as a
  `FieldsSet`, and `DumpOptions` gains the `exclude_unset` field.
- **Core:** MessagePack responses behind the `msgpack` feature (on
  `siderite-web` and `siderite-core`). `MsgPack<T>` and `MsgPackDump<T>`
  serialize through `Dump` like `Json` and `JsonDump` (computed fields,
  serializers and dump options apply; structs encode as named maps) with
  `Content-Type: application/vnd.msgpack`, and OpenAPI documents them
  under that media type. `msgpack::to_msgpack` encodes without a
  response.
- **MongoDB:** scalar subqueries no longer need `LIMIT 1`. No row yields
  `NULL` (an ungrouped aggregate subquery yields its empty value, so
  `COUNT` is 0), and several rows fail the query, as in SQL. Window
  functions now also run in grouped queries, over the groups after
  `HAVING`, including aggregates of aggregates (`SUM(COUNT(*)) OVER`).
- **ORM:** window frames. `Window::rows(start, end)` and
  `Window::range(start, end)` take `FrameBound`s and compile to
  `ROWS|RANGE BETWEEN ..` on PostgreSQL, SQLite and MySQL, and to
  `documents` / `range` windows on MongoDB, which also gains aggregates
  over windows (running and moving totals). Frames on ranking, `NTILE`,
  `LAG` and `LEAD` windows are an `InvalidPlan` error.
- **ORM:** related traversals (`join`, `select_related`, related
  filters) use `INNER JOIN` through non-null foreign keys and `LEFT JOIN`
  from the first nullable hop on. `RelHop` gains `nullable` and `FkSlot`
  gains `NULLABLE` (default `true`). Rows are unchanged under referential
  integrity; a dangling non-null key (MongoDB, or SQL without a
  constraint) now drops the row.
- **ORM:** `ArrayAgg` on MySQL, decoded as a JSON array like PostgreSQL
  and MongoDB. Plain aggregates use `JSON_ARRAYAGG`; `DISTINCT` and
  `FILTER` concatenate JSON-encoded elements with `GROUP_CONCAT`, so
  `NULL` values stay `null` elements and filtered rows are left out.
  `ArrayAgg` now requires the new `Feature::ArrayAggregates` instead of
  `Feature::Arrays`; inside a MySQL window only the plain form compiles.
- **ORM:** `prefetch_related` for reverse foreign keys
  (`Prefetch::reverse`), many-to-many relations from either side
  (`Prefetch::many_to_many`, `Prefetch::many_to_many_reverse`) and
  multi-hop forward keys (`a.then(b)`), plus `Prefetch::then` for nested
  prefetches. Children land in the new `RelatedSet<T>` field
  (`#[field(skip)]`). Each relation costs one query per bind-sized batch
  (two for many-to-many), never one per parent.
- **Backends:** `siderite_backends::any::{connect_with, connect_backend_with}`
  take `AnyOptions`. `rewrite_placeholders` (default `false`) rewrites raw
  SQL so the same `?` or `$n` text runs on SQLite, MySQL and PostgreSQL.
  `connect` is unchanged and does not rewrite. QuerySet plans, scripts and
  `sql!` are not scanned. On PostgreSQL a bare `?` is a placeholder in this
  mode unless the statement also contains `$n`, while `@?`, `?|` and `?&`
  stay operators. On SQLite and MySQL a `?` before `||` or `&` is still a
  placeholder. A `\` inside a standard string is literal on SQLite and
  PostgreSQL. `jsonb_exists` is the portable exists check.
- **ORM (MongoDB):** opt-in native read path, feature `mongodb-native` on
  `siderite-backends` (off by default). `MongoBackend::connect_native(url,
  database)` / `connect_native_with(.., NativeOptions)` connect the driver
  as before and, when the deployment qualifies, send reads outside
  transactions (`find`, `aggregate`, then `getMore` / `killCursors` on the
  same connection) as `OP_MSG` on a pool of the backend's own: a semaphore
  plus an idle stack checked out in the calling task, `maxPoolSize`
  connections (default 10) opened on demand with `TCP_NODELAY` and reused
  buffers, a bounded wait (`waitQueueTimeoutMS`, default 30 s). Eligibility
  is decided at connect. The pool supports verified TLS, SCRAM-SHA-256
  and load-balanced endpoints. It finds a writable MongoDB 5.0+ server
  with `hello` from the seed list and requires a router for non-primary
  read preferences. Ineligible connections use the driver (`data_path()`,
  `native_ineligibility()`). Transactions, `raw_command` and indexes
  always use the driver (writes: see the next entry). Server errors map to the same
  `BackendError` as on the driver path; network errors and "not primary" /
  shutdown replies retire the server's connections, rediscover the
  primary and retry the read once through the driver. A cancelled read
  never returns a half-read connection to the pool. Benchmark app:
  `--features mongodb-native` and `SIDERITE_MONGO_DRIVER=native` (runner:
  `--mongo-driver native`, labels `-siderite-native`); the `mongo` bench
  adds `orm_native` to `mongo_get_pk` and `mongo_list`. In the benchmark
  app (MongoDB 8.0 single-node replica set, pool 10, medians of 5
  interleaved rounds) `GET /todos/1` serves 1.79x / 1.85x the requests
  per second at 1 / 4 workers (server CPU per request 62 to 34 µs and 95
  to 38 µs), `GET /todos` (20 todos) 1.52x / 1.56x, and `POST /todos` is
  unchanged (0.97x, within noise). A primary-key `get` takes about 70 µs
  against 102 µs on the driver, 4 µs above a hand-rolled `OP_MSG` find.
- **ORM (MongoDB):** the native path (`mongodb-native`) also runs writes
  outside transactions: `insert` (documents as a kind-1 sequence, split in
  order at `maxWriteBatchSize` / `maxMessageSizeBytes` or the new
  `NativeOptions::max_write_batch_size`), `update` (`multi: true`),
  `delete` (`limit: 0`) and the key counter's `findAndModify`, with the
  database's write concern serialized as the driver does (`w=0` stays on
  the driver). `writeErrors` / `writeConcernError` become the driver's own
  error values, so they classify and read as on the driver path.
  Retryable writes follow the driver's rules: `insert` and `findAndModify`
  carry `lsid` (a native LIFO session pool; sessions near
  `logicalSessionTimeoutMinutes`, hit by a network error or cancelled
  mid-write are discarded) and a growing `txnNumber`, unless
  `retryWrites=false` or the server is a standalone; after a network error
  or a `RetryableWriteError` / not-primary / shutdown / `ExceededTimeLimit`
  error (also as `writeConcernError`) the primary is found again (up to
  `serverSelectionTimeoutMS`) and the command is resent once with the same
  `lsid` / `txnNumber` (fail-point tests check the server applies it once).
  A write that may have been sent never moves to the driver. In the
  benchmark app (same setup, 5 interleaved rounds of 10 s) `POST /todos`
  serves 1.17x / 1.09x the requests per second of the driver at 1 / 4
  workers (server CPU per request 80 to 49 µs and 128 to 83 µs); reads are
  unchanged against the read-only native path (0.97x-1.00x). A `w=1`
  `create` takes about 120 µs against 151 µs on the driver. On a
  three-member replica set stepped down under 16 concurrent inserters,
  neither path failed a write or applied one twice.
- **SQL macros:** `siderite::query!`, `query_as!` and `query_scalar!`
  (with `query_file*!`, `#[siderite::sql_query]` item structs,
  arity-checked `*_unchecked!`, and compile-time `:name` dialect
  translation `siderite::sql!`, crate `siderite-sql-macros`): checked
  macros describe raw SQL against the database at build time and decode rows
  by column index with the reported types: `Option<T>` unless the database
  proves a column `NOT NULL`, argument types checked where the database
  reports them, `ModelMeta` validation when `query_as!` targets a `Model`,
  and overrides in column aliases (`"id!"`, `"note?"`, `"at: Timestamp"`).
  `db = "alias"` selects `SIDERITE_DATABASE_URL_<ALIAS>` and `dbs = [...]`
  checks compatibility across multiple databases; `*_unchecked!` skips
  database introspection and validates placeholder arity, and `sql!`
  expands dialect SQL at compile time without database introspection.
  Without a database the checked macros read the offline cache in
  `.siderite/`, invalidated on schema changes via `schema.fingerprint`
  (`siderite migrate` / `rollback`) and refreshed or verified by
  `siderite sql prepare [--check]` (CI checks it). Live checks need the
  `sql-sqlite`, `sql-postgres` or `sql-mysql` feature of `siderite`.
- **ORM:** `typed::{Introspect, Describe, DialectQuery}` report statement
  types and catalog `schema_fingerprint` without running queries, and run
  compile-time `:name` dialect queries; the native SQLite, PostgreSQL and
  MySQL backends implement `Introspect` (`any::introspector` picks one by
  URL). `Executor::fetch_raw_each` and `Db::raw_sql_each` stream raw-SQL
  rows to a `RowSink`, straight from the driver on the native backends.
- **PostgreSQL:** `postgres::native::NativePgBackend` (feature
  `postgres-native`) on tokio-postgres: a bounded pool, a per-connection
  LRU cache of prepared statements keyed by SQL and parameter types (stale
  plans prepared again once), `BEGIN ISOLATION LEVEL` in one statement,
  models decoded straight from driver rows, `PG*` environment variables and
  `.pgpass` password fallback, and rustls TLS with libpq `sslmode`
  semantics. A connection is retired when a call is cancelled
  mid-flight or fails for any reason other than a server error, and
  connection task failures are logged. Every `Value` variant has a native
  type; arrays decode to JSON arrays, `NULL` elements as `null`. It
  binds, decodes and classifies errors as the SQLx-based `PgBackend` of
  0.1.0 did and is faster on every `drivers` workload (a primary-key
  lookup 106 µs vs 146 µs, a 100-row fetch 152 µs vs 235 µs).
- **Backends:** `siderite_backends::any::{connect, connect_backend}` pick
  the SQL backend a URL scheme (in any letter case) names at runtime;
  `url_scheme` and `backend_kind` classify URLs. The CLI connects through
  it. Errors name the scheme only.
- **Migrations:** `embed_migrations!("migrations")` embeds JSON migration
  files in the binary at compile time, and `load_embedded` loads them as
  `load_dir` loads a directory. Invalid JSON, missing or duplicate ids and
  unresolved dependencies fail the build.
- **SQLite:** `sqlite::native::NativeSqliteBackend` (feature
  `sqlite-native`, on by default) calls SQLite in process through
  rusqlite 0.43 (bundled SQLite 3.54.1). A primary-key `get` drops from
  about 100 µs to 2–2.3 µs and a 100-row fetch from about 490 µs to 30 µs
  against the 0.1.0 SQLx backend (`orm/get_by_pk/siderite_native`,
  `orm/sqlite_native_fetch_100_rows`). Reads run on a set of reader
  connections, writes queue for one writer connection behind the write
  gate, and `Dispatch` picks per side whether statements run on the
  calling task (reads, by default) or on Tokio's blocking pool (writes, by
  default); inline statements block their runtime thread while they run.
  Binding, decoding, error classification, URL forms (the scheme in any
  letter case), multi-statement SQL and schema transactions match the
  0.1.0 `SqliteBackend`. `group_commit` batches concurrent autocommit
  writes on the writer connection.
- **SQLite:** `NativeSqliteOptions::single_process` (off by default) opens
  the database through SQLite's `unix-excl` VFS: one exclusive lock for the
  whole process and the WAL index in heap memory, so a read transaction no
  longer locks the `-shm` file with `fcntl` under a process-wide mutex.
  Readers still see each commit at once and still run beside an open write
  transaction; durability is unchanged and a crashed process's committed
  data is recovered on the next open. The trade-off: no other process (a
  second server, a CLI migration, a `sqlite3` shell) can use the database
  while the app has it open; it gets "database is locked" after its busy
  timeout, and connecting fails that way if another process is already
  using the file. Unix, read-write file databases only: `mode=ro` and
  `immutable=true` (which turns locking off) are refused. On the todo
  benchmark (`SIDERITE_SQLITE_SINGLE_PROCESS=1`) server CPU per
  `GET /todos/1` drops about 7–8% (24.4 to 22.5 µs), the WAL begin/end
  path falls from about 15% to 7.5% of samples, and `POST /todos` runs
  about 5–6% faster.
- **Benchmarks:** the todo app runs on the native SQLite backend
  (`SIDERITE_SQLITE_DRIVER=native`, the only driver), with the same
  journal/synchronous profiles and `--pool-size` reader connections.

### Changed
- **Breaking:** The minimum supported Rust version is now 1.100.1.
- **Breaking (MongoDB):** `bson` is now 3.x and the `mongodb` driver uses
  its `bson-3` feature. `Db::mongo_command` and `Db::mongo_query` (and the
  matching `Executor` methods), `MongoBackend::raw_command` and
  `raw_cursor_command` take and return `bson` 3 documents, and
  `MongoBackend::database` hands out a driver built on `bson` 3. To
  upgrade, use the driver's `mongodb::bson` re-export, or depend on
  `bson = { version = "3", features = ["serde"] }` (serde support is
  optional in 3.x). Application code that calls `bson` directly meets its
  3.0 renames: `to_document` / `from_document` are now
  `serialize_to_document` / `deserialize_from_document` (likewise
  `to_vec` / `from_slice`), the `ser` / `de` error types merged into
  `bson::error::Error`, which `Document::get_*` accessors now return, and
  `Regex` takes `CString` fields (`"a".try_into()?`). An application that
  also depends on `mongodb` with default features builds both `bson` 2
  and 3; `default-features = false` with `compat-3-3-0` and `bson-3`
  builds only 3.
- **JSON key order.** `serde_json` now always enables `preserve_order`, so
  `serde_json::Value` objects keep declaration order. bson 2 used to turn
  this on only when the `mongodb` feature was built; without it, a value
  dump sorted keys while a streamed dump kept declaration order.
- **Validation:** Decimal, IP address, URL and UUID types support string
  parsing through `FromStr` and retain their `TryFrom<&str>` conversions.
- **ORM codecs.** Native PostgreSQL reads `INET`, `CIDR` and enum
  labels as text, intervals and one-dimensional arrays of these types as
  JSON, domains through their base types, and unmapped types as wire
  bytes. Reading a network result as `IpAddr` returns the address alone.
  Native MySQL returns negative and multi-day `TIME` results as signed
  text. Typed SQL can select `CAST(column AS CHAR)` for duration columns.
- **ORM (MongoDB):** reads decode each result document straight from the
  raw BSON of the server's reply: `MongoBackend` and its transactions
  implement `Executor::fetch_each`, so `QuerySet::all`/`get` hand every
  document to the model decoder in place, without building a `Document`, a
  `Row` or a `QueryResult`, and each projected cell is decoded only when the
  model takes it. Every row of a result shares one column header (so the
  model's column plan is resolved once per result, not once per row), and
  `fetch` returns `Row`s over that shared header. Values, errors, `_id`
  renaming, missing fields (`NULL`) and the empty-aggregate row are
  unchanged. `GET /todos` (20 todos) in the benchmark app serves about 1.27x
  the requests per second at one worker, at about 22% less server CPU per
  request; a primary-key `get` is unchanged. Inserts with `RETURNING` no
  longer copy the inserted documents. `compile::FindQuery::into_command`
  moves the filter and options out of a compiled `find`.
- **ORM (MongoDB):** simple reads run as `find` commands instead of
  aggregation pipelines: a collection source without grouping, aggregates
  or `DISTINCT`, a projection of plain columns under their own names (or
  whole documents), ordering by plain columns, any filter, limit and
  offset. A filter that is exactly one `_id` equality is sent as
  `{_id: v}` and any ordering next to it is dropped, so a primary-key `get`
  takes the server's `_id` fast path (about 170 to 125 µs per `get` in the
  `mongo` bench). A limited `find` returns its whole result in the first
  reply (limits above 101 also set `batchSize`), so no `getMore` or
  `killCursors` follows. Everything else still compiles to a
  pipeline, with the same rows. `compile::CompiledQuery` now carries
  `read: Read` (`Read::Find(Box<FindQuery>)` or `Read::Pipeline(..)`) instead of
  `pipeline`.
- **ORM (MongoDB):** generated keys are reserved in blocks, like a SQL
  sequence with `CACHE 64`: one `$inc` on `siderite_counters` reserves 64
  keys that later inserts take from memory, so an insert without a key is
  usually one round trip instead of two. Clones of a `MongoBackend` and its
  transactions share the blocks; a bulk insert still gets consecutive keys
  in input order (a new block of at least the batch size when the current
  one is too small). Unused keys of a block are gaps when the process
  stops, and keys from different processes interleave. The counter document
  keeps its format (`seq` is now the last *reserved* key).
  `MongoBackend::with_key_block_size(1)` restores one `$inc` per insert.
- **Benchmarks:** the FastAPI MongoDB baseline reserves todo keys in
  blocks of 64 like Siderite (`benchmarks/fastapi/mongo_keys.py`) instead
  of one `$inc` per insert, so the insert comparison uses one key strategy.
- **Benchmarks:** a MongoDB reseed no longer resets the key counter to 100;
  it only raises it to 100 (the counter is reset when the fixture is
  recreated). The runner reseeds between warm-up and timed run inside one
  app process, and both apps keep the unused rest of a reserved key block
  in memory, so a reset counter handed those keys out again: every insert
  trial failed with duplicate-key responses (11 per trial after the
  501-request warm-up).
- **Benchmarks:** the run manifest also records the `uvloop` and
  `httptools` versions (`null` when missing): without these
  `uvicorn[standard]` extras Uvicorn falls back to asyncio and h11, a
  slower FastAPI baseline.
- **MySQL:** `mysql::native::NativeMySqlBackend` (feature
  `mysql-native`) on mysql_async replaces the SQLx-based backend. It
  decodes a result set with one shared column header, is faster on every
  `drivers` workload, and passes the live MySQL, TLS and migration
  crash/lock/recovery suites. Completed ORM statements and plain raw reads
  (a lone `SELECT`/`WITH`/`TABLE`/`VALUES` without `INTO`, assignments,
  writes or named locks) keep their connection; other raw SQL retires it
  and clears the table metadata cache. Without SQLx's RSA key exchange,
  `sha256_password` and a first `caching_sha2_password` login need TLS.
- **SQLite:** bundled SQLite 3.54.1 (from 3.46.0) fixes RUSTSEC-2026-0459
  (uninitialized page-cache memory with a `-wal` file of another page
  size); its cargo-deny exception is removed, as is the `rsa`
  (RUSTSEC-2023-0071) one, now that no SQLx crate is in the graph.
- **Backends:** a read-only statement run through `execute_raw` reports
  zero affected rows on SQLite, instead of repeating the previous write's
  count.
- **ORM:** multi-row fetches no longer look every column up by name in
  every row. `QuerySet::all` (and `first`, `get`, `paginate`, `in_bulk`
  and prefetches) without `select_related` decodes through the new
  `Executor::fetch_each`: the model's column positions are resolved once
  per result header (`ColumnPlan`) and each row is decoded with the new
  `Model::from_cells` (`take_planned`, `Cells`, `RowSink`). The native
  SQLite backend hands its driver rows over directly when reads run
  inline, so no `Row` or per-row `Vec<Value>` is built: a 100-row fetch
  is about 17% faster. Other backends keep `fetch_each`'s default, which
  passes their `Row`s on. Decode errors name the same column and reason;
  on the native inline path, a column no model field reads is no longer
  decoded. Hand-written `Model` impls keep working: `from_cells` defaults
  to `from_row_mut`.
- **ORM:** `QuerySet::get` (and the lookups of `get_or_create` /
  `update_or_create`) drops the default and explicit ordering, as Django
  does, so a point lookup no longer sends `ORDER BY`. The ordering is kept
  when it picks the rows: after `limit` / `offset`, or with `distinct_on`.
- **HTTP:** less per-request framework overhead. Registered state, the DI
  scope and global dependencies are applied inside each endpoint instead of
  through one engine router layer each, which boxed and cloned the whole
  route stack on every request. Server-wide values and the peer address are
  inserted once per request rather than through extra router levels.
  Allocations per request drop from 45 to 20 on a static route (axum: 14),
  routing benches run about 1.5–1.9x faster, and `GET /todos/1` on native
  SQLite serves about 5–7% more requests per second. Behaviour is
  unchanged: the first registered state still wins, 405 answers still run
  global dependencies, mounts still share one request scope. Code that read
  `Readiness` straight from request extensions (not through the extractor)
  must use the `Readiness` extractor.

### Removed
- **Backends:** SQLx and the SQLx-based `SqliteBackend`, `PgBackend` and
  `MySqlBackend`, with `connection_init::ConnectionInit`, the `from_pool`
  constructors and `connect_with(url, sqlx::PoolOptions)`. The native
  backends replace them: `SqliteBackend`, `PgBackend` and `MySqlBackend`
  remain as deprecated aliases of `NativeSqliteBackend`, `NativePgBackend`
  and `NativeMySqlBackend` (so `connect(url)` keeps compiling), and the
  `sqlite`, `postgres` and `mysql` features are aliases of
  `sqlite-native`, `postgres-native` and `mysql-native`. Custom session
  statements move to `NativePgOptions::session_setup`; native MySQL takes
  `connect_options`. `tls` now only concerns Redis (the native PostgreSQL
  and MySQL drivers always build Rustls). `Cargo.lock` holds no SQLx crate.
- **Benchmarks:** the SQLx baselines of `siderite-bench`, the `sqlx`
  choices of `--sqlite-driver` / `--mysql-driver` in
  `benchmarks/run_benchmarks.py`, and the `mysql_driver_probe` crate.

### Fixed
- **CLI.** Stopping `siderite dev` during a build now stops cargo and
  its compiler processes and waits for them, instead of leaving the
  build running.
- **Backends.** With `AnyOptions::rewrite_placeholders`, the typed SQL
  macros (`sql!`, `query!`, `query_as!`, `query_scalar!`) are no longer
  scanned, so compiled SQL such as a PostgreSQL JSON `?` with no binds
  runs as on `connect`. `Executor` gains `fetch_native`,
  `fetch_native_each` and `execute_native`, which default to the raw
  methods, and `Db` gains `native_sql`, `native_sql_each` and
  `native_execute` for SQL already written for the connected dialect.
- **Migrations.** The migrator's bookkeeping, lock, catalog and probe
  SQL, and the readiness `sql_check`, use the native path, so a
  placeholder-rewriting `Db` never scans them.
- **Backends.** A rewritten statement whose `$n` placeholders skip a
  bound parameter (`SELECT $2` with two binds) now fails on SQLite and
  MySQL, as it does on PostgreSQL, instead of dropping the bind.
- **CLI.** On macOS, delayed filesystem notifications for unchanged
  startup files no longer trigger extra `siderite dev` rebuilds.
- **Typed SQL.** Compile-time `query_as!` model mismatches point directly
  to the query invocation.
- **Dependencies:** cookie 0.18.3 (RUSTSEC-2026-0594) and url 2.5.9
  (RUSTSEC-2026-0592). chrono is unmaintained (RUSTSEC-2026-0543) but
  remains in the public ORM API; see
  docs/DEPENDENCY_EXCEPTIONS.md.

## [0.1.0] - 2026-11-13

- Own HTTP/HTTP2 and WebSocket work through shutdown, with bounded transport
  admission and readiness phases; overdue cooperative workers are aborted
  and joined before resource teardown.

### Changed
- **Breaking:** the facade package is published as `siderite-web`; the
  crates.io name `siderite` belongs to an unrelated project. The library
  is still `siderite`, so code keeps `use siderite::...`; manifests
  change `siderite = ...` to `siderite-web = ...`. `siderite new`
  writes the new name, and the CLI detects apps by it.
- **ORM:** rows of one result set share a single column-name header
  instead of copying every name into every row (`Row::with_columns`;
  SQLite, PostgreSQL and MySQL through SQLx). Generated decoders try a
  field's declared column position before searching by name
  (`read_column_at`, `Row::position`), and `QuerySet::all`, `first`,
  `get`, `paginate` and `in_bulk` move text, bytes and JSON out of the row
  through the new `Model::from_row_mut` (`take_column`, `Row::take_at`)
  instead of cloning them. Hand-written `Model` impls keep working: the
  new method defaults to `from_row`.
- **Build:** the workspace release profile uses fat LTO and one codegen
  unit for the benchmark apps, examples and CLI. Unwinding stays enabled,
  so a panicking handler still fails one request, not the server.
- **Benchmarks:** `orm/sqlx_fetch_100_rows` fetches the same rows through
  raw SQLx as a driver-only control for `orm/sqlite_fetch_100_rows`, and
  `orm/decode_100_rows` measures model decoding without a driver, both
  borrowing and moving.

- **Docs site:** retouched theme. The landing page gets feature cards and
  next-step links, the sidebar marks the current page with a quiet accent
  rule instead of a filled block in dark mode, tables and inline code are
  easier to scan, and buttons, cards and code blocks share one corner
  radius.

- **Status:** the project is now described as alpha instead of pre-alpha
  in the README, the docs site and the architecture notes: every roadmap
  milestone is implemented and tested, and public APIs may still change
  before 1.0. The first tagged release and crates.io publishing are still
  pending.

### Fixed
- **Dependencies:** rmcp 3.10 (RUSTSEC-2026-0457, -0461 and -0462 in
  the MCP SDK) and rustix 1.1.6 (RUSTSEC-2026-0486). Bundled SQLite
  RUSTSEC-2026-0459 has no SQLx release with the fix yet; see
  docs/DEPENDENCY_EXCEPTIONS.md.
- **Docs site:** the landing page status note rendered as an empty bar
  with its text outside, and still said MSRV 1.92; it now reads 1.99.
- **Docs:** the `Speedup` column of the FastAPI comparison did not match
  the throughput columns beside it (MySQL insert read 1.02x for 3,371
  against 3,433 req/s). Every value is now the ratio of its own row.
- **Config:** a connection-string password that itself contains `://`
  (for example `https://...`) is fully redacted. The marker used to be
  treated as the next URL, so the password prefix stayed in errors and
  CLI reports.
- **Sessions:** idle and absolute lifetimes, and the idle write interval,
  must be at least one whole second. A sub-second lifetime used to pass
  configuration and then expire every session immediately, because expiry
  is enforced on a one-second clock. The default write interval is at
  least one second, so an idle timeout under four seconds no longer turns
  every read into a store write.


### Added
- **ORM:** related traversals (`join`, `select_related`, related
  filters) use `INNER JOIN` through non-null foreign keys and `LEFT JOIN`
  from the first nullable hop on. `RelHop` gains `nullable` and `FkSlot`
  gains `NULLABLE` (default `true`). Rows are unchanged under referential
  integrity; a dangling non-null key (MongoDB, or SQL without a
  constraint) now drops the row.
- **ORM:** `ArrayAgg` on MySQL, decoded as a JSON array like PostgreSQL
  and MongoDB. Plain aggregates use `JSON_ARRAYAGG`; `DISTINCT` and
  `FILTER` concatenate JSON-encoded elements with `GROUP_CONCAT`, so
  `NULL` values stay `null` elements and filtered rows are left out.
  `ArrayAgg` now requires the new `Feature::ArrayAggregates` instead of
  `Feature::Arrays`; inside a MySQL window only the plain form compiles.
- **ORM:** `prefetch_related` for reverse foreign keys
  (`Prefetch::reverse`), many-to-many relations from either side
  (`Prefetch::many_to_many`, `Prefetch::many_to_many_reverse`) and
  multi-hop forward keys (`a.then(b)`), plus `Prefetch::then` for nested
  prefetches. Children land in the new `RelatedSet<T>` field
  (`#[field(skip)]`). Each relation costs one query per bind-sized batch
  (two for many-to-many), never one per parent.
- **Release:** prebuilt `siderite` archives for Linux (static musl,
  x86-64 and ARM64) and macOS on Intel, next to Apple silicon, each with
  signed build provenance (`gh attestation verify`). Release notes come
  from this changelog, and crates publish to crates.io through trusted
  publishing (docs/RELEASING.md).
- **CLI:** release tags publish a prebuilt `siderite` for macOS on Apple
  silicon (`aarch64-apple-darwin`, with the `mcp`, `postgres` and `mysql`
  features) as a `.tar.gz` with a SHA-256 checksum; the `journey` CI job
  also runs on macOS; `siderite --version` (`-V`) prints the version.
- **CLI:** the journey acceptance test measures first run,
  edit-to-restart latency, `ai context` size and `verify` duration,
  writes them to `SIDERITE_JOURNEY_REPORT`, and CI uploads them as the
  `journey-baseline` artifact. First baselines are in `docs/JOURNEY.md`.
- **ORM:** cursor (keyset) pagination. `QuerySet::after(token)` /
  `before(token)` and `cursor_page(limit)` return a `CursorPage` (`items`,
  `next`, `previous`) in one statement without a count; the primary key is
  appended to the ordering, nulls sort last ascending and first descending
  on every backend, and a token is bound to the table, filters and ordering
  that issued it. Bad tokens are `OrmError::Cursor(CursorError)` with
  stable codes `cursor.E001` to `cursor.E004`. New capabilities
  `Feature::KeysetPagination` and `Feature::NullableKeyset`: Redis is
  rejected, MongoDB pages non-null columns only.
- **HTTP:** `CursorParams` (`?after=` or `?before=`, `?limit=`, 422 for a bad
  limit or both cursors) and `CursorPage<T>` (no `total`) in
  `siderite-core`; a rejected cursor answers `400` with the problem `code`
  extension member, which `ApiError::with_code` and `ApiError::code` expose.
- **CLI:** an end-to-end acceptance test runs the whole developer journey
  (setup, new, dev, a resource and its migration, generated tests, AI
  context, verify, package) with `siderite` commands only; remaining gaps
  are recorded in `docs/JOURNEY.md`. Model registration instructions now
  print an expression that compiles as pasted into `src/main.rs`.
- **CLI:** the MCP server offers `search_docs`, `explain_diagnostic` and
  `list_commands`, returning exactly the versioned `docs search`,
  `explain` and `commands` JSON reports, bounded in size and time like
  every tool; running commands such as `verify` stays outside MCP.
- **CLI:** `siderite mcp --app` offers `project_check` (the framework
  checks, presented as such rather than as lint), and
  `--live --database ALIAS` adds read-only `migration_status` for the
  named aliases only. A cancelled or timed-out call kills cargo's whole
  process group, rustc and the app included; migrations are never
  applied and code is never generated over MCP.
- **CLI:** `siderite mcp --app` adds read-only project tools (summary,
  documented routes, models, OpenAPI) answered by the selected
  application's own `ai dump-context`, built only on first use, cached
  against the project's files and labelled `cached`, `rebuilt` or
  `stale`; the app's output never reaches the protocol stream.
- **CLI:** `siderite mcp` (behind the optional `mcp` feature) serves
  read-only Model Context Protocol tools on stdio through the official
  Rust SDK: protocol-only stdout, no listener or command tools, bounded
  message size, call time and result size, cancellation, and clean
  shutdown on end of input.
- **CLI:** `siderite ai init --link FILE` keeps a small managed block in
  an instruction file you name (such as `AGENTS.md`) pointing at
  `.siderite/context.md`. Only named files are touched, text outside the
  block is kept byte for byte, reruns are idempotent, and broken or
  repeated blocks stop with `ai.E002`.
- **CLI:** `siderite upgrade --to VERSION --dry-run` previews a framework
  upgrade without writing files: per-dependency changes for registry, git,
  path and workspace-inherited sources, semver compatibility, the
  target's release notes when this CLI has them (unknown otherwise), and
  the verification commands. `docs search` now also covers the changelog.
- **CLI:** `siderite generate ci` writes a GitHub Actions workflow running
  `siderite verify` with the report kept as an artifact, plus an explicit
  live job with database service containers (no secrets). The toolchain
  and the CLI version are pinned from the project; existing workflows are
  never overwritten, and `--update` only replaces a generated one.
- **CLI:** `siderite package --release` builds a release directory for
  the host target with `--locked`: the binary, declared assets and
  migrations, a manifest with versions and SHA-256 checksums,
  `SHA256SUMS`, and the shared libraries the binary needs. Credentials,
  databases and build caches are never included; the binary is run once
  without Cargo on `PATH`. Nothing is deployed or migrated.
- **CLI:** `siderite openapi diff BASE CURRENT [--json]` compares two
  local OpenAPI documents for existing clients: breaking, unknown
  (treated as incompatible) and additive changes, each with JSON pointers.
  Only local `#/` references are followed; nothing is fetched. Exits `1`
  for breaking or unknown changes.
- **CLI:** `siderite generate test route|resource NAME ...` writes an
  integration test through `siderite-testkit`: status, content type,
  documentation, a create-then-fetch round trip and failure cases
  (`405`, `422`, `404`). Resource tests use a throwaway in-memory SQLite
  database built from the model.
- **CLI:** seed datasets: `AppCli::seed(name, summary, callback)`
  registers one, `siderite seed --dataset NAME` loads it into the selected
  database in one transaction (a failure, `seed.E001`, keeps nothing), and
  `seed --list` lists them. Seeds run only when named, never reset data
  and are not migrations.
- **CLI:** `siderite services up|down|status|env|destroy` runs a
  PostgreSQL development database in Docker or Podman: one container and
  data volume per project, published on 127.0.0.1 only, with generated
  credentials kept in the git-ignored `.siderite/local/`. `up` waits until
  the database accepts connections; `down` keeps the data, and only
  `destroy postgres --yes` deletes it.
- **CLI:** `siderite config show [--redacted] [--json]` prints every
  configuration value with the source that set it (default, file,
  environment variable or override), always redacted;
  `siderite config validate` loads the settings and checks database URLs
  (`config.E004` for values the settings cannot take).
  `ConfigBuilder::explain()` exposes the same explanation, and
  configuration load errors now pass through the shared redaction.
- **HTTP:** `App::spa(prefix, dir)` serves a single-page application:
  files, and `index.html` for HTML navigations (GET/HEAD, `text/html`,
  no extension) below the prefix. Explicit routes win; missing assets,
  API requests and a missing index stay 404, other methods 405; paths
  cannot leave the directory, through `..` or symbolic links.
- **HTTP:** event stream lifecycle: `Sse::keep_alive(interval)` sends
  idle heartbeats, `Sse::until(future)` ends a stream cleanly, and
  `Readiness::stopping()` resolves when shutdown begins. Slow readers
  stall the stream instead of growing buffers, disconnects drop it, and
  `Timeout` and `Compression` leave event streams intact (tested through
  the server).
- **HTTP:** server-sent events: `Sse::new(stream)` streams
  `siderite::sse::Event`s as `text/event-stream` with
  `Cache-Control: no-store`. Multiline data is split into `data:` lines,
  event names and ids that would break framing are rejected, and a
  stream error ends the body without sending its message.
- **HTTP:** opt-in readiness with checks:
  `readiness("/readyz", ReadinessChecks::new().check(..))` answers 200
  only while the server is Ready and every check passes. Checks are
  bounded (per-check timeout, concurrency cap, a cached evaluation shared
  by concurrent probes), reuse existing pools (`sql_check(db)` for SQL),
  and failures are 503 with only check names and outcomes public.
- **HTTP:** opt-in liveness: `siderite::health::liveness("/livez")` is a
  route answering `200 {"status":"alive"}` with `Cache-Control: no-store`
  in every phase, with no database, readiness or version details; it is
  never registered implicitly and a colliding path fails the build.
- **HTTP:** `PageParams<MAX = 100, DEFAULT = 20>` (a `Query` type
  with validated, documented bounds) and `Page<T>` (a response body with
  `total` and `total_pages`, built from the ORM's `Page` by
  `params.fetch(queryset)`, `map` and `try_map`). Page schemas are
  inlined, so item types never collide; `QuerySet::paginate` is
  unchanged.
- **Validation:** `Change<T>` (in the prelude) for partial updates:
  an absent field is `Unchanged`, a present one `Set(value)`, so `null`
  clears a `Change<Option<T>>` and is rejected for other types;
  validation and schema are `T`'s.
- **CLI:** `siderite new --template api` writes a tested, documented
  API project (a validated endpoint, liveness, integration tests, a
  commented configuration, a development README). Every template records
  `.siderite/template.toml` (name, version, siderite version) and each
  passes `siderite verify` in the slow test suite.
- **CLI:** `siderite generate resource NAME [FIELD:TYPE[?]]...` writes
  a model and a paged list (`PageParams`/`Page`, ordered by `id`, a
  fixed two-statement budget), create, get, replace (`PUT`), partial
  update (`PATCH`, with
  `Change<T>`) and delete handlers: validated bodies that reject unknown
  fields (so the `id` never changes), 404 for missing rows and
  `State<Databases>` access; tested against SQLite. Unauthenticated
  examples; no migration is run.
- **CLI:** `siderite generate model NAME [FIELD:TYPE[?]]... [--table T]`
  writes a `Model` with an `id` primary key and scalar fields (`i32`,
  `i64`, `f64`, `bool`, `String`, nullable with `?`); reserved and
  unsupported names and types are refused. It is tested through
  `makemigrations` and a SQLite round trip.
- **CLI:** `siderite generate route NAME [--path /URL] [--dry-run]`
  writes `src/routes/NAME.rs` with a documented handler, an explicit
  operation ID and a `routes()` function, and prints the registration
  lines instead of editing the app. The output is compiled in the test
  suite against the current API.
- **CLI:** `siderite add` / `siderite remove` run `cargo add` /
  `cargo remove` for the selected app package, so Cargo owns manifest
  edits (workspace inheritance and sources are kept). `add --preset
  postgres|mysql` enables a backend by adding the feature to the existing
  `siderite-cli` dependency (`--dry-run` previews it); `remove --preset`
  describes the manual edit instead of guessing.
- **CLI:** `siderite ai validate [--json] [--live]` reports the
  `verify` run as bounded findings with locations, `explain` fixes,
  documentation links and reproduce commands; it applies no fixes and
  states that passing is not proof of correctness. `verify`'s `check`
  step now carries the framework diagnostics (`framework_diagnostics`).
- **CLI:** `siderite ai context --task TEXT [--budget BYTES]
  [--include PATH]...` selects the matching models, routes, docs sections
  and compiled examples, plus explicitly included project files (inside
  the package, git ignore rules honored, secret-looking files refused),
  within a byte budget with deterministic truncation. Each part names its
  source and version; omissions and missing information are listed.
- **CLI:** `siderite explain CODE [--json]` and `explain --list`: the
  cause, minimal fix and verification command of every siderite
  diagnostic code, for this version. Compiler codes and Clippy lints point
  to their official pages; unknown codes exit `1` (`explain.E001`).
- **CLI:** `siderite docs search QUERY [--json] [--limit N]` searches
  a documentation index packaged with the CLI (website guides, reference,
  tutorials and the compiled examples) offline. Results carry the docs
  version, source file and line, a link at the release tag and the Cargo
  features a section names; a project locking another siderite version
  gets a `docs.W001` warning.
- **CLI:** `siderite verify [--json] [--live]` runs `fmt --check`,
  Clippy, the build, the tests and the framework checks with one
  aggregate report (per-step status, duration and redacted failure
  output). A failed build skips the steps that need it; `--live` adds the
  ignored tests. Files are never reformatted and no migration is applied.
  Compiler diagnostics keep their codes, spans and rendered explanations
  (`diagnostic_format` 1, bounded and deduplicated); test outcomes are
  reported per step (`test_results: "aggregate"`) on stable Rust.
- **CLI:** `siderite completions bash|zsh|fish` prints completion scripts
  derived from the command contract (commands, subcommands and flags);
  shell profiles are never edited.
- **CLI:** `siderite setup [--json] [--install]` checks rustup, `rustc`
  against siderite's `rust-version`, `cargo`, `rustfmt`, `clippy` and a C
  linker, with the exact fix per operating system. `--install` runs only
  the needed `rustup` commands; shell profiles and system packages are
  never changed.
- **CLI:** a command contract (`siderite_cli::commands`): each command
  declares where it runs, what it needs, what it may change, live access
  and output formats. Help texts and dispatch are derived from it, and
  `siderite commands [--json]` lists it (versioned) for AI clients.
- **CLI:** `ai init [--check] [--dry-run] [--force]` writes
  `.siderite/context.md`: a generated block (commands, conventions, the
  project's models and routes, and examples compiled in the test suite
  for this release) between markers that record the format, framework
  version and a hash. Reruns report up to date, stale (with a diff) or
  hand-edited (left alone without `--force`); text outside the markers is
  always kept, and a file without markers is never touched.
- **CLI:** `new --dry-run` prints the exact files without writing them.
  File-writing commands share one write plan that rejects absolute and
  `..` paths, writes through symbolic links and in-plan collisions, never
  overwrites existing files (identical ones are left alone, others stop
  the plan before any write) and writes each file atomically. Package
  names that are Rust keywords are rejected.
- **CLI:** `ai dump-context [--format markdown|json] [--live]
  [--max-bytes N]`: the application snapshot as Markdown or a JSON
  envelope for AI tools, offline by default with migration status
  labelled `unknown`; `--live` reads it read-only and bounded, and a
  failure is a redacted `ai.E001`. The context names its binary and build
  time, and stays the only stdout output when run through `siderite`.
- **CLI:** `siderite_cli::report::snapshot`: a bounded, versioned
  application snapshot (framework version, compiled features, database
  aliases with backend kinds only, models, documented routes and the
  redacted OpenAPI document) with per-section completeness markers and
  deterministic truncation under configurable limits.
- **CLI:** `siderite dev` watches the app's inputs: the source files in
  the binary's dep-info (path dependencies included), manifests,
  `Cargo.lock`, `siderite.toml` and `migrations/`, never the target or
  VCS directories. Bursts are debounced, watcher overflows count as
  changes, and migrations are never applied automatically. Uses `notify`
  8.2 (CC0-1.0).
- **CLI:** `siderite dev [--grace-ms N] [-- ARGS]` supervises the app: it
  builds with structured cargo output, runs the built binary, keeps the
  last healthy process on a failed build, and replaces it on success after
  a graceful stop (SIGTERM to the process group, SIGKILL after the grace
  period, waiting until the group is gone). Rebuild requests during a
  build coalesce; `r` + Enter rebuilds; Ctrl-C cancels the build and stops
  the app without leaving processes behind.
- **CLI:** `fmt`, `lint` and `clean` passthroughs: `cargo fmt`, `cargo
  clippy` and `cargo clean` in the app package with arguments forwarded
  unchanged and the exit status preserved. `lint` is Clippy, distinct from
  the framework `check`; a missing `rustfmt`/`clippy` component exits 1
  with the `rustup component add` command.
- **CLI:** `doctor --live [--database ALIAS]... [--timeout-ms N]`:
  read-only probes of the configured databases (connect plus migration
  status), at most four at a time and each within a timeout (default
  5 s). Only requested aliases can fail, errors are redacted, SQLite is
  opened read-only and never created, and Redis/MongoDB are not probed.
- **CLI:** `siderite doctor [--json]`: offline checks of `rustc`/`cargo`
  against siderite's and the project's `rust-version`, `rustfmt` and
  `clippy`, configuration loading, database URL schemes against the
  backends compiled into the binary, and (advisory) the listen address.
  Missing native database clients are informational. Each problem has a
  code and a fix hint; nothing connects, builds or writes.
- **CLI:** `showmigrations --json`, in the app binary and the standalone
  binary: the selected alias, the URL source (never the URL), and every
  migration's `id` / `applied` flag in text order, from the same
  `Migrator::show()` rows as the text. The read is read-only and bounded
  to 30 seconds; failures are envelopes, never an empty success.
  `siderite_migrations::cli::render_status` renders the text form.
- **CLI:** `openapi export [--output PATH] [--force]` writes the app's
  OpenAPI 3.1 document (the same `App::openapi()` that serves
  `/openapi.json`, pretty-printed) from the app factory alone: no database
  connection, server or migration, and it works with HTTP docs disabled.
  File output is atomic and never replaces an existing file without
  `--force`; stdout output stays clean of factory prints.
- **CLI:** `check --json` and `routes --json` (the flag may come before or
  after the command) write one versioned JSON envelope to stdout with the
  usual exit codes. Failures, usage errors included, are envelopes with
  `data: null` and a `cli.E001`-`cli.E003` diagnostic. `siderite` runs the
  app with a private report file (`SIDERITE_REPORT_PATH`) and sends the
  app's stdout to stderr, so factory prints cannot corrupt the JSON.
- **CLI:** typed reports and an output contract (`siderite_cli::report`):
  a versioned JSON envelope (`schema_version`, `command`, `ok`, `data`,
  `diagnostics`) with a JSON Schema in `docs/schemas/cli-report-v1.json`,
  pure builders for `check`, routes and registered models, text and JSON
  renderers, and a shared redaction helper. `check` and `routes` now render
  through them with unchanged text output and exit codes. No `--json` flag
  yet. `siderite_config::is_secret_key` is now public and also treats
  `pwd`, `sig` and `signature` keys as secret. Redaction covers passwords
  with unencoded `/ ? # @`, spaces or quotes, comma-separated URL lists and
  `key=value` secrets outside URLs (libpq DSNs, `;Pwd=`, `sig=`).
  `Diagnostic` fields are private (use its accessors) and are redacted
  again when serialized or rendered.

### Changed
- **Migrations:** `Migrator::lock_holder()` and `LockHolder` name the
  session holding the migration lock (PostgreSQL `pg_locks` with
  `pg_stat_activity`, MySQL `IS_USED_LOCK` and the process list).
  `migrate` / `rollback` print it after `LockTimeout`; the error variant is
  unchanged and successful runs do not query it. `LockReleaseUncertain`
  now says the release could not be confirmed and that the ids were
  applied or unapplied by the run. Documented when each engine frees the
  lock of a dead holder.
- **Migrations:** `RecoveryEntry` gains `total_operations` (the migration's
  operation count in the supplied graph) and `all_operations_recorded()`,
  so `inspectmigrations` shows when only the history write is outstanding.
  The history-write recovery procedure now requires that check and an
  empty `uncertain_steps` before a re-run, and says that a hand-edited
  history must also drop the migration's progress row.
- **CLI:** explicit project selection. `siderite` discovers the app with
  `cargo metadata --no-deps` and accepts `--manifest-path`, `--package` /
  `-p` and `--bin` before the command (arguments after the command are
  forwarded unchanged). Nested packages, virtual workspaces and several
  binaries resolve deterministically; ambiguity exits 2 with the
  candidates, and a missing `cargo` exits 1 with an install hint. Plain
  single-binary packages skip `cargo metadata`; standalone commands still
  work under a broken or virtual `Cargo.toml`.
- **Migrations:** live-tested the migration lock on PostgreSQL and MySQL:
  bounded wait, cancelled waiters and holders, server-side kill of the lock
  holder, and roles without CREATE or bookkeeping-table write access. A run
  that finishes but cannot confirm lock release (for example the session
  was lost) now fails with the new `MigrationError::LockReleaseUncertain`,
  listing the migrations that did run, instead of a bare driver error. The
  change is on the error path only; successful runs are unchanged.
- **Migrations:** documented and live-tested the crash boundaries between
  DDL execution and progress recording on PostgreSQL and MySQL (kill before
  a script, after DDL, after progress, after intent clear); no runtime change.
- **Migrations:** live-tested kills immediately before and after the history
  row insert and delete (apply and rollback) on PostgreSQL atomic and
  non-atomic and MySQL; documented how `inspectmigrations` distinguishes
  recorded success, rollback and uncertainty, with operator procedures;
  no runtime change.
- **Cache:** the route-cache metadata bound is enforced. Each namespace
  admits at most `RouteCache::max_new_targets` (default
  `DEFAULT_MAX_NEW_TARGETS`, 10,000) new target markers per
  `generation_ttl` window, counted exactly. Markers are created lazily when
  a response is first stored, so uncacheable responses never use budget;
  once the window budget is spent, new targets bypass with
  `x-cache: miss` and the layer remembers the spent window, so such
  requests make one backend read. Admission is one backend call through the
  new provided method `Cache::admit_marker` (Redis: one `EVALSHA` script
  whose window comes from the server `TIME`, so client clock skew cannot
  loosen the bound; `MemoryCache`: one lock), and a write is one call
  through the new provided method `Cache::invalidate_marker` (Redis
  `MULTI`/`EXEC`). `Cache::increment_with_expiry` is the new atomic
  counter primitive behind the generic fallback. Fills that begin without
  a marker are guarded by 64 striped epoch keys per namespace: a missing
  or changed epoch refuses the fill (a write refuses only first fills in
  its stripe), and the epoch is created by the first request that needs it.
  The epoch key format (`route-v2-epoch:<namespace>` plus a stripe
  number) is new in this release, so no compatibility handling exists.
  The admission script calls `redis.replicate_commands()` when present
  (Redis 3.2 to 6 without effects replication).
  Documented bound: at most `2 x max_new_targets` markers and
  `3 x max_new_targets x variants` representations per namespace.
  Generation tokens are now a per-layer random seed (64 fully random
  bits) plus a counter (unique, not secret), so a write draws no random
  bytes. Build the layer after forking in prefork servers, since forked
  copies share the seed and counter. Third-party `Cache`
  adapters need no change: both new methods have defaults built from
  `get`, `set`, `delete`, `set_if_absent_with_ttl` and
  `increment_with_expiry`. An adapter lacking either of the last two
  makes route caching stop storing (one warning) before any budget is
  spent and without leaving a marker. The generic sequence is not atomic
  and takes its window from each process's clock; override
  `admit_marker`/`invalidate_marker` for the store's atomic path.
  Wrappers that count calls see an extra epoch read per first request.
  `MemoryCache::stored_bytes` is new. Redis scripts now run through
  `redis::Script` (`EVALSHA`), which enables the `redis` crate's `script`
  feature (adds `sha1_smol`). The hit path is unchanged. Redis eviction
  settings are never modified.
- **Cache:** route-cache generation markers are now finite. They are
  created with `set_if_absent_with_ttl` and the new
  `RouteCache::generation_ttl` (default one hour,
  `DEFAULT_GENERATION_TTL`); representation TTLs are clamped to
  `min(response ttl, generation_ttl)`; invalidation deletes the marker
  instead of writing a non-expiring one. Custom `Cache` adapters that
  return `CacheError::Unsupported` for `set_if_absent_with_ttl` now bypass
  route caching (`x-cache: miss`) instead of getting non-expiring markers
  (one warning is logged and the state lasts for the life of the layer).
  `generation_ttl(Duration::ZERO)` disables route caching without backend
  calls. A `max-age` or `default_ttl` above `generation_ttl` is effectively
  capped to it. Upgrading with a persistent Redis keeps old non-expiring
  markers until a write to that target deletes them (or the namespace
  changes).
- **Cache:** `Cache::set_if_absent_with_ttl` adds atomic expiring
  insertion (zero TTL rejected, sub-millisecond TTL rounded up) with an
  explicit `CacheError::Unsupported` default for external adapters;
  implemented for `MemoryCache`, `Arc` and `RedisCache` (a single
  `SET NX PX`; TTLs above `i64::MAX / 2` ms are rejected, not clamped).
  Generation expiry, metadata bound and bypass contract documented in
  `docs/CACHE.md`.
- **SQLite:** writers of one `SqliteBackend` (statements, raw writes,
  scripts, transactions and transactional schema changes) queue in FIFO
  order for one write slot instead of racing for the file lock and sleeping
  in SQLite's busy handler; reads keep the whole pool. A write that cannot
  get the slot within `with_write_timeout` (five seconds by default) fails
  with "database is locked", including one issued outside a transaction the
  same task holds open.
- **SQLite:** opt-in `SqliteBackend::group_commit` lets concurrent
  autocommit writes share one transaction and commit sync, each in its own
  savepoint and acknowledged only after the commit.
- **Benchmarks:** SQLite comparisons use the same pool size in both apps.
  FastAPI's new default `pooled` strategy keeps `--pool-size` sqlite3
  connections used from worker threads; single-connection strategies
  require `--pool-size 1`. `--siderite-group-commit` is reported as a
  separately labelled workload.
- JSON responses stream ordinary derived models and containers directly,
  avoiding an intermediate JSON tree while preserving dump hooks, custom
  implementations, field exclusions, and numeric conversion semantics.
- **Breaking:** MSRV is Rust 1.99 (released October 2026), the stable compiler CI already uses.
- **Breaking (Migrations):** bounded PostgreSQL/MySQL advisory acquisition and read-only
  recovery inspection. Pending-step intents reject automatic replay of
  uncertain non-transactional scripts/callbacks. Callback replay requires
  an explicit idempotence declaration; execution requires a pool handle.
- **Benchmarks:** validate actual scheduler counts, paired confidence bounds,
  per-pair tail budgets with rounding uncertainty, and retained percentile
  CSV. SQLite FastAPI now has a retained autocommit connection baseline.
- **Security docs:** recommend authorization code with PKCE and trusted
  access-token verification; label password-flow examples as legacy.
- **ORM:** prefetch hash-deduplicates canonical keys and batches against
  the target database's remaining compiled bind budget. SQL extensions
  report counts with `Backend::read_parameter_count`; unknown/exhausted
  budgets and sliced queries spanning batches fail before target I/O.
- **Breaking (Core):** ConcurrencyLimit now defaults to a bounded queue
  with a five-second admission deadline. Overload returns 503/Retry-After.
  Configure `queue`, opt into body-lifetime permits with `hold_body`, close
  admission explicitly and observe counters with `stats`.
- **Cache:** enforce request refresh/no-store, conditional/range bypass,
  origin freshness and successful target-write invalidation. Namespaced
  random generations prevent delayed fills and eviction from reviving old
  entries. Failed invalidation disables the layer. MemoryCache adds hard
  byte admission and size-aware eviction; route encoding is bounded and
  versioned. Shared proxy policy resolves cache scheme.
- **Breaking (Middleware):** HTTPS redirects ignore forwarded scheme by
  default. Shared `TrustedProxies` enables exact-peer trust for scheme and
  rate-limit identity; malformed trusted headers are rejected. Redirects
  preserve IPv6 brackets and support canonical authority/host validation.
- **Middleware:** rate limits now enforce a hard client-state bound with
  typed normalized IP keys and bounded expiry. Saturation denies new
  identities without evicting depleted clients. Invalid numeric settings
  fail app validation; `try_new` supports immediate validation.
- **Breaking (Core):** dropping `BackgroundTasks` no longer launches work.
  Extracted tasks require a successful endpoint response; cancellation,
  extraction failure, errors and panic discard queued work. Admission is
  bounded, accepted batches retain tracing context and lifespan shutdown
  drains them before resource teardown. `try_add` reports overload; configure
  limits with `App::background_tasks`. Standalone defaults reject admission.
- **MySQL:** share metadata and RETURNING reconstruction through a private
  driver interface; compile emulated writes without cloning the whole plan.
  Existing SQLx constructors and stored-row behavior are preserved.
- **Breaking (ORM):** overlapping statements and sibling savepoint scopes on
  one transaction now return `TransactionBusy`. Use the active child handle
  and await each scope before starting another. Cancelling scope work returns
  `TransactionAborted` from later operations and prevents outer commit.
- Site mark is a rhombohedral crystal (header logos and favicon), replacing the old triangle.
- GitHub Actions use Node 24-capable versions (`actions/checkout@v5`, `upload-pages-artifact@v5`, `deploy-pages@v5`).
- Renamed the project from `axumapi` to `siderite` (crates, rust paths, CLI binary, config file `siderite.toml`, env prefix `SIDERITE_`, migration history table `siderite_migrations`, docs site). Axum remains the HTTP engine.
- CLI serve command is `run` (was `runserver`). The `siderite` binary wraps `cargo run` in an application package and adds `siderite new`.

### Added
- **ORM:** related traversals (`join`, `select_related`, related
  filters) use `INNER JOIN` through non-null foreign keys and `LEFT JOIN`
  from the first nullable hop on. `RelHop` gains `nullable` and `FkSlot`
  gains `NULLABLE` (default `true`). Rows are unchanged under referential
  integrity; a dangling non-null key (MongoDB, or SQL without a
  constraint) now drops the row.
- **ORM:** `ArrayAgg` on MySQL, decoded as a JSON array like PostgreSQL
  and MongoDB. Plain aggregates use `JSON_ARRAYAGG`; `DISTINCT` and
  `FILTER` concatenate JSON-encoded elements with `GROUP_CONCAT`, so
  `NULL` values stay `null` elements and filtered rows are left out.
  `ArrayAgg` now requires the new `Feature::ArrayAggregates` instead of
  `Feature::Arrays`; inside a MySQL window only the plain form compiles.
- **ORM:** `prefetch_related` for reverse foreign keys
  (`Prefetch::reverse`), many-to-many relations from either side
  (`Prefetch::many_to_many`, `Prefetch::many_to_many_reverse`) and
  multi-hop forward keys (`a.then(b)`), plus `Prefetch::then` for nested
  prefetches. Children land in the new `RelatedSet<T>` field
  (`#[field(skip)]`). Each relation costs one query per bind-sized batch
  (two for many-to-many), never one per parent.
- **Core:** `CsrfOrigin` middleware (`App::csrf_origin`) rejects unsafe
  methods unless `Sec-Fetch-Site` is `same-origin` or `Origin` (else the
  `Referer` origin) equals a configured origin. Failures are one generic
  403 problem; origins are never derived from `Host` or `X-Forwarded-*`.
  `exempt(prefix)` skips webhooks; `only_with_cookie()` skips requests with
  no `Cookie` header and no `Authorization: Basic`.
- **Sessions:** new `siderite-sessions` crate: `SessionLayer`, the `Session`
  extractor (`get`, `insert`, `remove`, `user`, `login`, `logout`, `rotate`,
  `csrf_token`, `verify_csrf`) and `SessionConfig`. `__Host-` `HttpOnly`
  `Secure` `SameSite=Lax` cookie holding a 256-bit CSPRNG id; stores see only
  its SHA-256. Login and rotation delete the old id at once; idle and
  absolute lifetimes are enforced on the server with throttled idle writes;
  store read failures answer 503, failed writes set no cookie, and every
  store call has a timeout. HMAC-SHA256 CSRF tokens, required by the layer
  for `SameSite=None`. `MemoryStore` is bounded and sweepable; `CacheStore`
  (feature `cache`) stores sessions in any `siderite_cache::Cache` and
  revokes a user with one epoch increment. Live Redis tests are ignored.
- **Backends/Cache:** explicit `tls` feature enables SQLx and Redis Rustls
  transport. Deployments still configure certificate/identity verification.
- **Backends:** PostgreSQL/MySQL `connect_with_init` composes an explicit
  SQLx callback before mandatory session initialization on every fresh
  connection. `connect_with` now documents stored callback replacement.
- **Benchmarks:** concurrent insert correctness batches verify exact HTTP
  201, unique returned IDs and committed values after each timed trial.
  One independent batch query checks sample rows; failures reject the trial
  and retain evidence. Samples remain outside performance measurements.
- **MySQL:** experimental `mysql-native` feature exposes
  `mysql::native::NativeMySqlBackend` and `NativeMySqlOptions`. Clean ORM
  sessions retain prepared statements; cancelled exchanges, raw SQL and
  unfinished transactions retire their connections. Admission is bounded,
  checkout has a deadline, and connection startup warms every pool slot.
  SQLx remains the default; TLS/recovery/migration acceptance remains open.
- **Benchmarks:** a pinned native MySQL driver probe compares SQLx against
  reset/retained mysql_async pools and held connections, with independent
  complete ID/row validation and live cancellation/reuse prerequisites.
- **Core:** `ManagedLifespan`, `App::run_until` and `shutdown_timeout` provide
  supervised resource cleanup and a shared shutdown deadline (30 seconds by
  default). Unix SIGTERM requests shutdown alongside Ctrl-C.
- `siderite build` runs `cargo build` in the app package and forwards its arguments, e.g. `siderite build --release`.
- GitHub Pages documentation site (`website/`, Astro Starlight) covering getting started, tutorials, HTTP/data/production guides, reference, internals, and contributing. Deployed from `.github/workflows/pages.yml` with rustdoc at `/api/`.

### Fixed
- **Lifespan:** startup/bind failures unwind initialized resources; caller
  cancellation and last test-client drop retain cleanup ownership. Hook
  panics and timeouts do not skip remaining cleanup attempts. Original
  startup/bind errors take priority over cleanup errors.
- **ORM:** cancelled nested savepoints and interrupted statements now abort
  the transaction instead of allowing their writes to commit. Failed
  savepoints are rolled back and released; cleanup failure preserves the
  original error and invalidates the transaction. Escaped handles are closed.
- **Backends:** compile shared pool helpers only for backends that use them;
  strict lint passes for each backend feature independently. CI checks the
  seven minimal feature combinations across all test targets, avoiding
  all-features unification. SQLite-only integration tests are feature-gated.
- **Benchmarks:** reject failed or incomplete load-generator trials and verify
  committed insert counts. Trials use isolated application lifecycles,
  schema-preserving resets, alternating pairs and duration calibration;
  retain raw evidence and manifests. Smoke runs are explicitly labelled.
- **Benchmarks:** require actual keep-alive negotiation when requested;
  reject mismatched transports instead of comparing their throughput.
  MySQL fixtures and FastAPI decode URL credentials consistently and share
  session setup and matched-row update semantics with the Rust adapters.
- **Migrations:** SQLite table rebuilds no longer CASCADE-delete child rows. The migrator turns `PRAGMA foreign_keys` off on the dedicated connection before `BEGIN` (SQLite ignores that pragma inside a transaction), runs `PRAGMA foreign_key_check` before commit, and restores the previous value afterwards.
- **Migrations:** `migrate` and `rollback` take a backend lock (PostgreSQL `pg_advisory_lock`, MySQL `GET_LOCK`, SQLite `BEGIN IMMEDIATE`) and re-read history under it so concurrent replicas cannot double-apply.
- **Migrations:** a MySQL migration that fails after earlier DDL has committed reports `MigrationError::MysqlPartial` with the 1-based statement index, because MySQL cannot roll the earlier statements back.
- **Migrations:** `RenameHints::rename_model` emits `RenameModel` (and `ALTER TABLE … RENAME TO` when the table name changes). An unhinted delete+create of a same-shaped table, or remove+add of a same-shaped column, is refused so data is not dropped. **Breaking:** `diff` / `diff_with` return `Result`.
- **Migrations:** `RunRust` operations run in the declared order among SQL operations, including on reverse.
- **Migrations:** lock-held PostgreSQL/MySQL migration connections are closed instead of returned to the pool, so a session lock that was not released can never be handed to another caller.
- **Migrations:** the SQLite pre-commit `foreign_key_check` fails only on *new* violations and is skipped when foreign keys were already off, so pre-existing violations in unrelated tables no longer block every migration. The baseline is diffed row by row (child table, rowid, parent), so a migration that repairs one violation while adding another fails instead of passing on an unchanged count.
- **Migrations:** documented that SQLite `RunRust` data code runs with foreign keys off and must stay FK-clean by hand; the commit error names the offending table and row.
- **Migrations:** documented that a SQLite `migrate`/`rollback` run is a single all-or-nothing transaction and removed the now-dead per-migration SQLite branches in the executor.
- **Migrations:** MySQL `GET_LOCK` now waits indefinitely for the migration lock, matching PostgreSQL `pg_advisory_lock`, so a slow migration no longer makes other replicas time out and crash-loop.
- **Migrations:** MySQL records per-statement progress (`siderite_migration_progress`) and resumes a failed migration at the first statement that did not commit, including inside one operation (a `CreateModel` with indexes), instead of replaying committed statements; a `RunRust` failure after committed statements or after another `RunRust` wrote data reports `MigrationError::MysqlOpPartial` naming the operation.
- **Migrations:** `MysqlPartial` is raised only when earlier DDL actually committed (first-keyword check), so a failure after non-DDL statements reports the plain error instead of a misleading partial.
- **Migrations:** a PostgreSQL migration with `"atomic": false` (the setting `CREATE INDEX CONCURRENTLY` needs) runs outside a transaction, so a mid-way failure left its earlier statements committed and a re-run replayed them (`already exists`). It now records per-statement progress in `siderite_migration_progress` and resumes at the first statement that did not commit, like MySQL, in both directions; a failure after committed statements reports `MigrationError::PostgresPartial` with the statement index, or `MigrationError::PostgresOpPartial` for a `RunRust`. Atomic PostgreSQL migrations and SQLite still record no progress.
- **Migrations:** `RenameHints::allow_drop_model` / `allow_drop_field` approve an intentional drop that collides with a same-shaped create, so the refusal no longer forces a two-migration split. The shape predicate stays conservative on purpose: weakening it would silently drop data on genuine renames.
- **Migrations:** `RenameModel` retargets other models' foreign keys that pointed at the old table, so hand-written renames leave project state consistent.
- **Migrations:** `RenameModel` also retargets the renamed model's own self-referencing foreign keys (a `parent_id` tree), which previously kept pointing at the old table name.
- **Migrations:** the MySQL progress row stores the migration checksum, and a resume refuses when the file changed after the partial run instead of skipping statements by stale indices. The crash window between a committed statement and its progress write is documented with manual recovery steps.
- **ORM:** the default `Backend::begin_schema` returns an error for `transactional = false` instead of silently returning a transaction. A SQLite non-transactional schema change that fails `foreign_key_check` now says the changes are already committed.

### Changed
- **Breaking (migrations):** SQLite `migrate` / `rollback` run as one transaction and refuse to run on a `Db` that is already in a transaction; the per-migration `atomic` flag is ignored there, so `VACUUM` and similar statements cannot appear in SQLite migrations.
- **Migrations:** `Report.sql` is rendered under the migration lock from the re-read plan, so a concurrent replica applying migrations in between no longer desyncs it from `Report.planned`.
- **Migrations:** PostgreSQL `migrate` / `rollback` no longer fail with `unsupported PostgreSQL type VOID`. `SELECT pg_advisory_lock($1)` returns `void`, which SQLx cannot decode, so acquiring the migration lock always errored; it is now wrapped in a subquery returning a decodable column. Releasing checks the returned `bool` and reports a lock that was not held.
- **RouteCache is opt-in.** It stores only responses marked `Cache-Control: public` (new `Cached::public(ttl, response)` helper), or every response of a route whose layer sets `RouteCache::default_ttl`. Entry lifetime follows `s-maxage`/`max-age`, and `no-cache` responses are no longer stored. New `MethodRouter::layer` applies middleware to a single route. `Cached` is in the prelude, and the `todo_sqlite` example caches `GET /todos`. **Breaking:** `RouteCache::new` takes only the cache; use `.default_ttl(ttl)` for the old store-everything behaviour.
- **Extractors:** `Option<T>` is `None` only when the input is absent (a missing header, query string or credential). Present but invalid input now fails with `T`'s error instead of becoming `None`. `ApiError::absent()` / `is_absent()` mark and detect such errors. **Breaking:** `Option<Security<..>>` with an invalid token returns `401` instead of treating the request as anonymous, and custom extractors must mark their missing-input error with `.absent()` to keep returning `None`.
- Security review fixes:
  - **Body:** `Body::into_bytes` stops at `DEFAULT_BODY_LIMIT` (2 MiB) instead of buffering without limit; `Body::into_bytes_limited` sets another cap. `BodyError::is_too_large` reports the overflow and `?` into `ApiError` returns a `413` problem response. **Breaking:** callers reading larger bodies must use `into_bytes_limited`.
  - **Config:** secret detection in error messages matches key substrings and suffixes (`database_url`, `access_token`, `private-key`, `smtp_pass`, `*_dsn`, ...), and out-of-range integer errors are redacted too.
  - **Validation:** `#[field(url)]` now rejects values that are not absolute URLs (`url_parsing`). **Breaking:** `Constraint` has a new `Url` variant.
  - **RouteCache:** the key includes scheme and `Host` and is length-prefixed, so virtual hosts sharing a cache stay isolated and split header values cannot collide. Headers whose names look like credentials (`X-Auth-Token`, `X-Session-Id`, ...) bypass the cache by default; other credential headers still need `bypass_header`.
  - **Observability:** the docs routes (`/openapi.json`, `/docs`, `/redoc`) record their matched route in `http.request` spans instead of `<unmatched>`.
- Phase 6 review fixes:
  - **RouteCache:** requests carrying `X-API-Key`, `Proxy-Authorization` or a header registered with `bypass_header` skip the cache. Keys include `Accept` and `Accept-Encoding`, and responses that `Vary` on other headers are not cached. Streaming bodies and bodies above `max_body_bytes` are never buffered. Cached `HEAD` responses keep the original `Content-Length`.
  - **Security:** the schemes of one handler form a single requirement object (all are required); `Option<Scheme>` adds an anonymous alternative.
  - **ORM:** subquery plans remember their database, and `Db` rejects queries and bulk writes containing a subquery from another database.
  - **dbshell:** a `?password=` URL parameter is moved out of `psql`'s arguments, and `sslpassword` is refused.
  - **CLI:** `AppCli::configure_db` and `AppCli::database_router` hooks; `blog_postgres` attaches its receivers there instead of on every request.
  - **Config:** `set()` overrides win regardless of call order.

### Added
- **ORM:** related traversals (`join`, `select_related`, related
  filters) use `INNER JOIN` through non-null foreign keys and `LEFT JOIN`
  from the first nullable hop on. `RelHop` gains `nullable` and `FkSlot`
  gains `NULLABLE` (default `true`). Rows are unchanged under referential
  integrity; a dangling non-null key (MongoDB, or SQL without a
  constraint) now drops the row.
- **ORM:** `ArrayAgg` on MySQL, decoded as a JSON array like PostgreSQL
  and MongoDB. Plain aggregates use `JSON_ARRAYAGG`; `DISTINCT` and
  `FILTER` concatenate JSON-encoded elements with `GROUP_CONCAT`, so
  `NULL` values stay `null` elements and filtered rows are left out.
  `ArrayAgg` now requires the new `Feature::ArrayAggregates` instead of
  `Feature::Arrays`; inside a MySQL window only the plain form compiles.
- **ORM:** `prefetch_related` for reverse foreign keys
  (`Prefetch::reverse`), many-to-many relations from either side
  (`Prefetch::many_to_many`, `Prefetch::many_to_many_reverse`) and
  multi-hop forward keys (`a.then(b)`), plus `Prefetch::then` for nested
  prefetches. Children land in the new `RelatedSet<T>` field
  (`#[field(skip)]`). Each relation costs one query per bind-sized batch
  (two for many-to-many), never one per parent.
- Examples `blog_postgres`, `todo_mongo` and `polyglot`, and the configuration and cache guides (`docs/CONFIG.md`, `docs/CACHE.md`).
- Phase 6 production tooling:
  - **Configuration:** `siderite-config` layers defaults, TOML, environment and overrides with figment. It supports per-alias database URLs and redacts `Secret` values. `init_tracing` installs a subscriber.
  - **Observability:** `http.request` spans record request id, method, matched route, status and latency. `orm.query` spans record query durations. Neither records bind parameters, headers or query strings.
  - **Security:** HTTP Bearer, HTTP Basic, API key (header, query or cookie) and OAuth2 password flow extractors document themselves in OpenAPI `securitySchemes`. `Security<T, S>` handles authentication and scopes, and `ApiError` can carry response headers.
  - **Signals:** `pre_save`, `post_save`, `pre_delete`, `post_delete` and `m2m_changed`, with explicit registration and `#[receiver]`.
  - **Database routing:** the `DatabaseRouter` trait, `Databases::{for_read, for_write, objects, using}` and `App::database`. Querysets bound to different databases cannot be combined.
  - **Cache:** the `siderite-cache` crate with an in-memory LRU cache (with TTL), a Redis cache and `RouteCache` middleware.
  - **CLI:** `AppCli` provides `run`, `routes`, `check`, `dbshell` and the migration commands. `CliSettings` can be built from `Settings`. The standalone binary connects to PostgreSQL and MySQL, and there is a MySQL schema editor.
  - **Testkit:** `TestDatabase` provides in-memory SQLite with models or migrations and rolled-back isolation. `TestClient::builder` adds DI overrides.
  - **Benchmarks:** Criterion benchmarks, with measured medians in `crates/siderite-bench/README.md`.
  - **Release tooling:** a CI workflow (lint, test, live databases, MSRV 1.92, cargo-deny), `docker-compose.yml` and the release guide.
- Phase 5 backends: MySQL 8 adapter (emulated `RETURNING`, dialect-aware compiler), MongoDB executor compiling the supported QuerySet subset to filters and aggregation pipelines (unsupported relational features return capability errors), and a typed Redis key/hash/set client. Live tests run when `MYSQL_URL`, `MONGODB_URL` or `REDIS_URL` is set.
- Phase 4 ORM: `#[derive(Model)]` with typed field constants, `QuerySet` (filter/order/annotate/aggregate/windows/set operations), `ForeignKey` / `OneToOne` / many-to-many, `select_related` / `prefetch_related`, instance `save` / `delete` / `refresh`, transactions and savepoints. `ForeignKey` implements `Validate`, `Schema` and `Dump` by delegating to the related primary key. PostgreSQL executor (`PgBackend`) and Django-style JSON migrations (autodetector, schema editor, CLI `migrate` / `rollback` / `showmigrations` / `squashmigrations`). Example: `todo_sqlite`.
- Phase 3 validation and serialization: type-driven `prepare` → Serde → `validate` pipeline reporting every error with its location; `#[derive(Validate)]`, `#[model_config]`, shared `#[field]` constraints; `#[model_hooks]` with field/model validators (before/after), computed fields and serializers; `Dump`/`DumpOptions`/`JsonDump`; extractors validate automatically (422); constrained URL, IP, UUID, decimal, float, integer and list types; validation guide and Pydantic equivalence table.
- Phase 2 HTTP framework: siderite-owned `Handler`/extractor/response traits with OpenAPI `describe` hooks; OpenAPI 3.1 generation (components/$ref reuse, validated against the official schema) with Swagger UI and ReDoc; route attribute macros, `routes![]` and `#[derive(Schema)]`; dependency injection (`Depends`, request-scoped caching, overrides, cycle detection, teardown); middleware (CORS, compression, trusted hosts, HTTPS redirect, request id, logging, timeout, concurrency, body and rate limits) with documented ordering; lifespan hooks and resources; forms, multipart, typed headers, cookies, redirects, streaming and file responses, WebSockets, background tasks, static files.
- Phase 1 foundation: workspace, QueryPlan IR, typed expressions, backend capabilities, SQL compiler (PostgreSQL/SQLite), SQLite executor, core HTTP app, validation primitives, testkit.

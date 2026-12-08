# Native drivers, compile-time SQL and sqlx removal

Updated: 2026-11-29. Status: implemented (phases P0-P9 and follow-ups).
Trigger: dependabot PR ssraavi/siderite#17 (sqlx 0.8.6 -> 0.9.1).

## Outcome

- P0: SQLx 0.9.1 upgrade (later removed in P9).
- P1: `drivers` bench (`docs/BENCHMARKS.md`).
- P2/P3: native SQLite without SQLx, group commit, default; rusqlite 0.43
  (SQLite 3.54.1, RUSTSEC-2026-0459 fixed).
- P3a: `any::connect`, `embed_migrations!` (named so instead of
  `migrations!`).
- P4: native MySQL without SQLx; shared result headers; all gates passed.
- P5: `NativePgBackend` on tokio-postgres with an own rustls connector.
- P6-P8: `typed::Introspect` (including `schema_fingerprint`),
  `siderite-sql-macros` (`query*`, `query_file*`, `*_unchecked`,
  `#[siderite::sql_query]`, `dbs = [..]`, `ModelMeta` checks on `query_as!`,
  and compile-time `sql!` dialect translation), `.siderite/` cache with
  schema-fingerprint invalidation, and `siderite sql prepare [--check]`.
  `PG*` environment variables and `.pgpass` fallback are wired into
  `NativePgBackend`.
- P9: SQLx removed; deprecated aliases keep the old type and feature names.

## 1. Goals

1. Remove sqlx from every runtime path. Performance is the priority.
2. Keep or improve every capability the project relies on:
   - ORM execution on SQLite, MySQL and PostgreSQL;
   - siderite's own migrations (`siderite-migrations`);
   - runtime backend selection by URL (sqlx's `AnyPool` equivalent);
   - compile-time checked SQL (`query!` family);
   - offline mode for those macros.
3. Never ship a regression: each sqlx path is deleted only after its native
   replacement passes the live suites and the paired benchmark gates.

Non-goals: writing our own wire protocols; changing the ORM's public
`QueryPlan` API; MongoDB and Redis (already native).

## 2. Current state

| Area | Today | sqlx involvement |
|---|---|---|
| SQLite | `SqliteBackend` (default), `NativeSqliteBackend` (rusqlite, opt-in) | Default path; native still parses URLs with sqlx |
| MySQL | `MySqlBackend` (default), `NativeMySqlBackend` (mysql_async, experimental) | Default path; `mysql-native` implies `mysql` |
| PostgreSQL | `PgBackend` only | Entire path |
| Migrations | `siderite-migrations`, JSON files via `load_dir` at runtime | None in `src`; tests use sqlx fixtures |
| Any | `Db::from_arc(Arc<dyn Backend>)` + CLI `connect_url` | Picks sqlx backends |
| Row decoding | `Executor::fetch_each` + `RowSink`/`Cells` (by index) | sqlx rows in sqlx backends |
| `query!`, offline | Not present | n/a |

Measured evidence in the repo (`docs/OPTIMIZATION_PROGRESS.md`,
`sqlite/native.rs` docs): SQLite point read ~100 us on sqlx vs a few us
native; MySQL native 1.012x vs sqlx 0.923x (unpaired experiments).

## 3. Source policy: library, copy or own

- **Library** for wire protocols: rusqlite, mysql_async, tokio-postgres.
  Protocols are not where sqlx loses time; reimplementing them costs months.
- **Copy** small, self-contained, tested sqlx pieces. sqlx is MIT OR
  Apache-2.0, same as siderite. Every copied file keeps the upstream
  copyright header and a `Derived from sqlx <path> @ <commit>` line, and is
  listed in `docs/DEPENDENCY_EXCEPTIONS.md`.
- **Own** everything on the hot path (pool, binding, decoding, transactions,
  error mapping) and the macro front end.

## 4. Gap analysis

| sqlx feature in use | Replacement | Source |
|---|---|---|
| SQLite driver | rusqlite | Library (done) |
| MySQL protocol | mysql_async | Library (done) |
| PostgreSQL protocol | tokio-postgres; `postgres-protocol` if profiling demands | Library |
| Pool | SQLite own pool (done); mysql_async pool (done); PostgreSQL: extract the SQLite lease pool into a generic `siderite_backends::pool` | Own |
| Statement cache | rusqlite `prepare_cached`, mysql_async cache; PostgreSQL LRU per connection + stale-plan retry | Copy `StatementCache`, `check_stale_plan` |
| Parameter binding | `ToSql for Value`, `prepare_typed` with types from each `Value`, OID 0 for NULL | Own |
| Row decoding | `Cells` over driver rows, match on `Type` | Own (port `decode_value`) |
| Transactions, savepoints | Explicit statements + depth flag; dirty connection rolled back or retired on return | Own |
| SQLite group commit | Port `sqlite/group.rs` to the native writer | Own (port) |
| URL parsing | SQLite: copy sqlx-sqlite parser (parity tests exist); PG: `tokio_postgres::Config` + copied `pgpass.rs` and PG* env handling; MySQL: mysql_async syntax (documented) | Copy + own |
| TLS | rustls connector for tokio-postgres (verify-ca, verify-full); mysql_async rustls | Library + own |
| Error mapping | `SqlState`, MySQL codes 1062/1451/1452/3819, rusqlite constraint codes -> `BackendError` | Own |
| `ConnectionInit` | Native init hook type per backend | Own |
| `from_pool(sqlx pool)` | Removed; native options types | Breaking |
| Statement logging | `tracing` spans: statement, duration, rows; slow-query threshold | Own |
| `query!` family | `siderite-sql-macros` (section 8) | Own + copy |
| Offline mode | `.siderite/` cache + `siderite sql prepare` (section 9) | Own + copy layout |
| Migrations | Keep `siderite-migrations`; add embedded mode (section 7) | Own |
| Any | `siderite_backends::any` (section 6) | Own |

## 5. Native backends

### 5.1 Shared pieces (`siderite-backends`)

- `pool`: generic lease pool extracted from `sqlite/native/pool.rs`.
  - Semaphore permit + lock-free free list; FIFO waiters; acquire deadline.
  - Health: test-before-acquire optional (off by default for speed), idle
    timeout, max lifetime, retire-on-error, retire-on-cancel.
  - Hooks: `on_connect` (init), `on_release` (dirty-state check).
  - Metrics: in-use, idle, waiters, acquire latency histogram via `tracing`.
- `shared_native`: sqlx-free parts of `shared.rs` (`affected_result`,
  `returning_result`, column header sharing).
- `error`: one mapping table per driver into `BackendError`.
- `tx`: transaction depth, savepoint naming, drop policy.

### 5.2 SQLite (rusqlite)

1. URL parser copied from sqlx-sqlite; keep `accepts_the_sqlx_url_forms`
   and `rejects_what_sqlx_rejects` as frozen expectation tables.
2. Move `gate`, `schema`, `param` out of the sqlx-gated module.
3. `sqlite-native` no longer implies `sqlite`; `cargo tree -e features`
   shows no sqlx with `--no-default-features --features sqlite-native`.
4. Group commit on the writer connection (savepoints, lone-write fast path,
   commit-failure semantics identical to `group.rs`).
5. Upgrade rusqlite (libsqlite3-sys no longer pinned by sqlx).
6. Make native the default `sqlite` feature; `SqliteBackend` becomes a type
   alias for one release, then is removed.

### 5.3 MySQL (mysql_async)

1. `mysql-native` no longer implies `mysql`; `connection_init` native hook.
2. Close documented release gates: TLS, server restart, complete migration
   recovery, matched performance evidence.
3. Make native the default; remove `sqlx_io.rs`.

### 5.4 PostgreSQL (tokio-postgres)

1. Connection: `Config` from URL, PG* env, `.pgpass`, `sslmode`
   (disable/prefer/require/verify-ca/verify-full), rustls connector.
2. Session init: user hook, then `SET TIME ZONE 'UTC'`.
3. Binding: `Value -> (Type, ToSql)`; `prepare_typed` per SQL + type list;
   NULL as `Type::UNKNOWN` (OID 0) to match `UntypedNull`.
4. Statement cache: LRU (capacity configurable, default 100) keyed by SQL;
   on SQLSTATE 0A000 "cached plan must not change result type" evict and
   retry once (copied logic).
5. Decoding: `Cells` over `tokio_postgres::Row`, types as in today's
   `decode_value`, including one-dimensional arrays as JSON.
6. Transactions: `BEGIN` / `SET TRANSACTION ISOLATION LEVEL ...` as static
   strings; savepoints; cancel or drop marks the connection dirty.
7. Pipelining: concurrent statements on one leased connection are allowed
   by tokio-postgres; used for `fetch` + count prefetch where applicable.
8. Advisory locks for migrations on a pinned session (`ConnSlot`).

## 6. Any (runtime selection)

- `siderite_backends::any::connect(url, AnyOptions) -> Result<Db, _>`.
- Scheme table moves from `siderite-cli/src/connect.rs` into the library;
  CLI calls it. Unknown or disabled schemes return a message naming the
  scheme only (never the URL).
- `AnyOptions`: max connections, acquire timeout, idle timeout, TLS
  settings, init hook; per-backend options override.
- Raw SQL stays dialect-native unless the caller opts in.
  `AnyOptions { rewrite_placeholders: true, .. }` rewrites raw `?` and
  `$n` on `fetch_raw` / `execute_raw` only (including inside a
  transaction opened from that handle). The flag is off by default,
  and `connect(url)` does not set it. Reasons it is not always on:
  - `?` is a PostgreSQL JSONB operator (`?`, `?|`, `?&`, `@?`); rewriting a
    bare `?` would change queries that use it as an operator;
  - rewriting needs a lexer pass per raw call (strings, comments,
    dollar quotes).
  Compiled plans are never rewritten. On PostgreSQL, `@?`, `?|` and
  `?&` are not placeholders. A statement that already contains `$n` is left
  unchanged on PostgreSQL, so a JSON `?` next to a native placeholder
  still works.
- Portable raw SQL is provided at compile time instead: `sql!` emits one
  string per enabled dialect from a neutral `:name` placeholder form and
  picks by `BackendKind` at runtime (no parsing at runtime).

## 7. Migrations

### 7.1 Directory mode (today)

`load_dir` reads JSON files at runtime; the deployed binary needs the
`migrations/` directory beside it. Rust callbacks (`RunRust`) are already
compiled in through the registry.

### 7.2 Embedded mode (new)

- `siderite::migrations!("migrations")` reads the directory at compile time,
  validates JSON, dependency graph and checksums, and embeds the files with
  `include_str!` (so editing a file triggers a rebuild).
- Result: one self-contained binary; malformed or conflicting migrations
  fail the build instead of the deploy; no filesystem access at startup.
- Same `Migrator` API: `Migrator::from_embedded(EMBEDDED)`.
- Directory mode stays for development and the CLI.

### 7.3 Native backend work

Per backend: `begin_schema`, pinned-session advisory locks, the crash,
lock-deadline and recovery suites (`lock_live.rs`), fixtures moved off sqlx.

## 8. Compile-time checked SQL (`siderite-sql-macros`)

### 8.1 Where we improve on sqlx

| sqlx limitation | siderite design |
|---|---|
| Schema change does not trigger recompilation; checks go stale silently | `siderite migrate` writes `.siderite/schema.fingerprint`; macros `include_bytes!` it, so a schema change recompiles affected crates |
| Nullability inference can be wrong in both directions (runtime "unexpected null") | Not-null only when proven; otherwise `Option<T>`; diagnostics explain why a column is nullable |
| Macro crate always builds driver stacks, even offline | `offline-only` feature: no drivers, no runtime in the macro crate; fast CI builds |
| Anonymous `query!` record cannot be named or returned | Item form `#[siderite::query("...")] pub struct Row;` generates fields and `fetch_*` functions |
| One database per crate (0.9 adds sqlx.toml) | `db = "alias"` maps to `Databases` aliases and per-alias URLs |
| `Any` queries are not checked | `dbs = ["default", "sqlite_test"]` checks against several databases and requires compatible types |
| Decoding through generic `Row` | Generated `RowSink` decoding by index; typed `Cells` accessors skip `Value` |
| Orphan cache files | `prepare` prunes unused files; deterministic JSON; `--check` prints a diff |
| No link to models | `query_as!(Model, ...)` checks columns against `ModelMeta` at compile time |

### 8.2 Public API

Compatible with sqlx where possible, so existing code moves with a rename:

- `query!(sql, args..)`, `query_as!(T, sql, args..)`,
  `query_scalar!(sql, args..)`, `query_file!`, `query_file_as!`,
  `_unchecked` variants (no describe, only arity check).
- Options: `query!(db = "analytics", sql, ..)`, `query!(dbs = [..], ..)`.
- Overrides in column aliases (sqlx syntax): `"col!"` not null,
  `"col?"` nullable, `"col: Type"` Rust type, `"col!: Type"` both.
- Parameter override: `$1 as "Type"` style via `arg as _`.
- Execution: `.fetch_one(&db)`, `.fetch_optional(&db)`, `.fetch_all(&db)`,
  `.fetch_each(&db, f)`, `.execute(&db)`; `db` is `&Db` (pool or tx).

### 8.3 Pipeline

1. Parse macro input (syn), resolve SQL text and target database(s).
2. Get `Describe`:
   - offline file when `SIDERITE_OFFLINE=true` or no URL is set;
   - otherwise live: per-process cached connection (`OnceLock`), describe,
     and write the cache when `SIDERITE_PREPARE=1`.
3. Map database types to Rust types (copied per-driver tables, adapted to
   `DbType`), apply overrides, compute nullability.
4. Emit:
   - parameter checks: one `const` assertion per argument that its type
     implements `Encode<Db>` for the described type, spanned on the arg;
   - a `Vec<Value>` with exact capacity;
   - the record struct (or reuse `T`) and a `RowSink` decoding by index;
   - `include_bytes!` of the cache file and schema fingerprint.
5. Errors use `proc_macro::Diagnostic`-style spans: argument count,
   argument type, unknown column, override conflicts.

### 8.4 Introspection (`Introspect` trait in `siderite-orm`)

```rust
pub enum Nullability { NotNull, Nullable }
pub struct ColumnInfo {
    pub name: String,
    pub db_type: String,
    pub nullable: Nullability,
    pub origin: Option<(String, String)>, // table, column
}
pub struct Describe {
    pub params: Vec<Option<String>>, // None when the server gives no type
    pub columns: Vec<ColumnInfo>,
}
#[async_trait]
pub trait Introspect {
    async fn describe(&self, sql: &str) -> Result<Describe, OrmError>;
    async fn schema_fingerprint(&self) -> Result<String, OrmError>;
}
```

- PostgreSQL: Parse + Describe for parameter and column OIDs and
  table/attnum origins; `pg_attribute.attnotnull` for base columns; outer
  join and expression nullability from `EXPLAIN (VERBOSE, FORMAT JSON)`
  (copied from sqlx-postgres `describe.rs`); default `Nullable`.
- MySQL: `COM_STMT_PREPARE` column definitions (type, `NOT_NULL` flag,
  origin table); no parameter types from the server (unchecked, as sqlx).
- SQLite: own implementation on stable public APIs (section 8.5).
- Fingerprint: hash of the normalized catalog (tables, columns, types,
  nullability, constraints), computed identically by the migrations state
  so offline and live agree.

### 8.5 SQLite introspection: own, not the sqlx EXPLAIN interpreter

- Uses `sqlite3_column_decltype`, `sqlite3_column_table_name`,
  `sqlite3_column_origin_name` (rusqlite `column_metadata`), and
  `PRAGMA table_xinfo` for NOT NULL and generated columns.
- `column_metadata` is enabled only in the macro crate. Proc-macro
  dependencies resolve features separately (resolver 3), so the runtime
  SQLite build is unchanged.
- Join nullability: a light SQL scan marks columns from the optional side
  of `LEFT`/`RIGHT`/`FULL` joins as `Nullable`.
- Small expression typer: `COUNT(*)` and `COUNT(x)` -> `i64` not null;
  literals; `CAST(x AS T)`; `COALESCE(.., literal)` -> not null; other
  expressions -> declared type unknown, `Nullable`, override available.
- SQLite is dynamically typed: a declared type is an affinity, not a
  guarantee (except `STRICT` tables). Runtime decode still checks storage
  class and returns an error, never undefined behavior.

### 8.6 Tests

- trybuild compile-fail tests for every diagnostic.
- Online vs offline parity: same expansion from cache and live database.
- Per-database type matrix: every `DbType` in, out, NULL.
- Nullability matrix: base columns, joins, aggregates, CTEs, subqueries.

## 9. Offline mode

- Cache: `.siderite/query-<sha256(alias + "\0" + SQL)>.json`, plus
  `.siderite/schema.fingerprint` (or `schema-<alias>.fingerprint`):

```json
{
  "version": 1,
  "alias": "default",
  "db": "postgres",
  "sql": "SELECT id, title FROM todos WHERE id = $1",
  "schema_fingerprint": "sha256:...",
  "describe": {
    "params": ["int"],
    "columns": [
      {"name": "id", "kind": "int", "nullable": false},
      {"name": "title", "kind": "text", "nullable": false}
    ]
  }
}
```

- Environment: `SIDERITE_OFFLINE=true` forces the cache;
  `SIDERITE_OFFLINE_DIR` shares one cache across a workspace;
  per-alias URLs `SIDERITE_DATABASE_URL[_<ALIAS>]`.
- CLI:
  - `siderite sql prepare` runs `cargo check` with `SIDERITE_PREPARE=1`,
    writes files, prunes orphans, writes deterministic JSON;
  - `siderite sql prepare --check` fails with a diff when anything is
    missing, stale (fingerprint mismatch) or orphaned.
- CI job: start databases, migrate, `siderite sql prepare --check`, then
  build with `SIDERITE_OFFLINE=true` and the `offline-only` feature.

## 10. Phases

| Phase | Scope | Exit gate | Estimate |
|---|---|---|---|
| P0 | Minimal sqlx 0.9 fix on PR #17; drop unused sqlx `macros` feature | CI green | 1 day |
| P1 | Paired benchmark harness (point read, 100 rows, insert, bulk insert, transaction; p50/p99, throughput, allocations/query) | Baselines committed | 1 week |
| P2 | Native SQLite free of sqlx (5.2 steps 1-3) | No sqlx in native feature tree | 2-4 days |
| P3 | SQLite group commit, default switch, rusqlite upgrade | SQLite suites pass; P1 no worse | 3-5 days |
| P3a | Any (section 6) + embedded migrations (7.2) | CLI on `any::connect`; migration suites on SQLite native | 4-6 days |
| P4 | MySQL native gates and default switch | MySQL 8.4 + migration suites; P1 native >= sqlx | 1-2 weeks |
| P5 | PostgreSQL native (5.4) | PostgreSQL 17 + advisory lock suites; P1 native >= sqlx | 2-4 weeks |
| P6 | `Introspect` for SQLite and MySQL, then PostgreSQL | Describe matrices pass | 2-2.5 weeks |
| P7 | `siderite-sql-macros` (section 8) | trybuild + parity suites | 2-3 weeks |
| P8 | Offline mode + CLI + CI job (section 9) | `prepare --check` in CI | 1 week |
| P9 | Remove sqlx (fixtures, bench baseline, CI matrix, `deny.toml`, docs, changelog) | sqlx absent from `Cargo.lock` (or dev-only) | 2-4 days |

Total: about 11-15 weeks for one engineer. P6-P8 can ship for SQLite and
MySQL before P5 finishes.

## 11. Benchmark and correctness gates

- Paired runs: same machine, same workload, alternating order, at least
  five pairs, 95% intervals (existing methodology in `benchmarks/`).
- Gate: native p50 and p99 not worse than sqlx; throughput not lower;
  allocations per query reported.
- Live suites per backend plus migrations crash/lock/recovery suites.
- Fuzz: URL parsers and `Value` binding round trips.

## 12. Risks

| Risk | Mitigation |
|---|---|
| PostgreSQL strict type checks | Explicit parameter types; full `Value` x column type matrix |
| Unknown sqlx behavior we rely on (health checks, reconnects, cancel) | Each sqlx pool option becomes an explicit native test |
| PG env / `.pgpass` / `sslmode` parity | Copied parsers + parity tests; documented differences |
| Breaking API (`from_pool`, `ConnectionInit<DB>`) | One-release aliases, changelog, migration guide |
| Introspection gaps (expressions) | Safe `Nullable` default + overrides + clear diagnostics |
| Macro build time | `offline-only` feature; per-database features |

## 13. Decisions

| # | Question | Decision |
|---|---|---|
| D1 | SQLite introspection | Own, on public SQLite APIs (8.5) |
| D2 | Macro API | sqlx-compatible syntax plus siderite extensions (8.1) |
| D3 | Raw SQL in Any | No runtime rewriting; compile-time `sql!` (6) |
| D4 | Embedded migrations | Add, keep directory mode (7.2) |

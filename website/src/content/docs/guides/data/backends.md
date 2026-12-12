---
title: Backends
description: SQLite, PostgreSQL, MySQL, MongoDB, and Redis — capabilities, dialects, and how unsupported features fail.
---

Every QuerySet compiles to a backend-neutral `QueryPlan`. The backend
checks `required_features()` against `BackendCapabilities` **before any
I/O** and returns a typed `BackendCapabilityError` for anything it cannot
run. Nothing is silently ignored.

The compact matrix is in [Backend matrix](/siderite/reference/backend-matrix/). This
page covers how to connect, dialect notes, and Redis.

## Status

| Backend | Feature | Execution | Notes |
|---|---|---|---|
| SQLite | `sqlite-native` | `NativeSqliteBackend` | rusqlite. Row locking, regex, `DISTINCT ON`, arrays, `STDDEV` / `VARIANCE` are capability errors |
| PostgreSQL | `postgres-native` | `NativePgBackend` | tokio-postgres; live suite against `postgres:17` |
| MySQL 8 | `mysql-native` | `NativeMySqlBackend` | mysql_async; 8.0.31+; live suite against `mysql:8.4` |
| MongoDB | `mongodb` | `MongoBackend` | 5.0+; replica set for transactions; supported QuerySet subset |
| MongoDB (native) | `mongodb-native` | `MongoBackend::connect_native` | Opt-in `OP_MSG` reads and retryable writes outside transactions; verified TLS, SCRAM-SHA-256, and load-balanced endpoints |
| Redis | `redis` | `RedisStore` | Key/hash/set client. **Not** a QuerySet backend |

DynamoDB is a design note only; it is not planned for v1.

```rust
use siderite_backends::sqlite::native::NativeSqliteBackend;
use siderite::orm::Db;

let db = Db::new(NativeSqliteBackend::connect("sqlite::memory:").await?);
```

### Picking a backend by URL

`siderite_backends::any::connect(url)` returns a `Db` for the SQL backend
the URL scheme names (`sqlite:`, `postgres://`, `mysql://`), served by the
fastest driver the build has: native SQLite when `sqlite-native` is on.
The CLI uses it. Errors name the scheme only, never the URL. Raw SQL is
passed through as written, so its placeholders must suit the backend
(`?` on SQLite and MySQL, `$1` on PostgreSQL).

```rust
let db = siderite_backends::any::connect(&std::env::var("DATABASE_URL")?).await?;
```

`connect_with` can rewrite those raw placeholders, so the same text runs
on whichever engine the URL names. It is off by default: a bare `?` is
also PostgreSQL's JSON exists operator. With the flag on, bare `?` and
`$n` are both accepted. Strings, comments, identifiers and dollar
quotes are left alone. On PostgreSQL, `@?`, `?|` and `?&` stay
operators. A statement that already mixes `$n` with
a bare `?` is left unchanged on PostgreSQL and rejected on the other
two. Use `jsonb_exists(json, text)` when the exists check itself has to
be portable. Every bound parameter must be referenced by some `$n`.
QuerySet plans, `sql!` and `query!` already compile per dialect and are
never rewritten.

```rust
use siderite_backends::any::{AnyOptions, connect_with};

let db = connect_with(
    &std::env::var("DATABASE_URL")?,
    AnyOptions { rewrite_placeholders: true },
).await?;
let rows = db.raw_sql("SELECT * FROM todos WHERE id = ?", params![id]).await?;
```

### Native SQLite

`sqlite-native` (off by default since 0.3) is the only SQLite
backend. The features `sqlite`, `postgres` and `mysql`,
which once selected SQLx-based backends, are aliases of the native ones,
and `SqliteBackend`, `PgBackend` and `MySqlBackend` are deprecated aliases
of the native types. The native backend calls SQLite in process
through rusqlite: reads run on the calling
task over a set of reader connections (`readers`, default 10), writes queue
for one writer connection on Tokio's blocking pool. It accepts the same
URLs, binds and decodes values identically and runs the same SQLite test
suites and migrations. `group_commit(GroupCommit::default())` batches
concurrent autocommit writes on the writer connection.

```rust
use siderite_backends::sqlite::native::{
    JournalMode, NativeSqliteBackend, NativeSqliteOptions,
};
use siderite::orm::Db;

let backend = NativeSqliteBackend::connect_with(
    "sqlite://app.db?mode=rwc",
    NativeSqliteOptions {
        journal_mode: Some(JournalMode::Wal),
        ..NativeSqliteOptions::default()
    },
)
.await?;
let db = Db::new(backend);
```

`Dispatch` picks per side whether statements run inline (reads, by default)
or on the blocking pool (writes, by default). An inline statement occupies
its runtime worker until SQLite returns, so switch reads to
`Dispatch::Blocking` for long analytical queries.

`single_process: true` (off by default) opens the file through SQLite's
`unix-excl` VFS: one exclusive lock for the whole process and the WAL index
in memory, so read transactions make no `fcntl` locking calls. Durability
and the backend's own concurrency are unchanged, but **no other process can
use the database while the app has it open**: a second server, a CLI
migration or a `sqlite3` shell fails with "database is locked" after its
busy timeout, and connecting fails the same way if another process already
has the file open. Unix and read-write file databases only.

Live tests skip themselves when the matching URL variable is unset. Start
the four servers from the root `docker-compose.yml`. See
[Testing](/siderite/guides/production/testing/).

## Canonical storage

PostgreSQL stores every `Value` natively. SQLite has fewer storage classes,
so the adapter binds and expects the canonical forms from
`siderite_orm::types`. Decoding accepts both the native and the canonical
form.

| Rust type | PostgreSQL | SQLite | MySQL | MongoDB |
|---|---|---|---|---|
| `bool` | `boolean` | integer 0 / 1 | `TINYINT(1)` | boolean |
| `i16` / `i32` / `i64` | `smallint` / `integer` / `bigint` | integer | `SMALLINT` / `INT` / `BIGINT` | int64 |
| `f32` / `f64` | `real` / `double precision` | real | `FLOAT` / `DOUBLE` | double |
| `Decimal` | `numeric` | `NUMERIC` column; bound as text | `DECIMAL(p,s)` | Decimal128 |
| `Uuid` | `uuid` | text (hyphenated) | `CHAR(36)` | Binary subtype 4 |
| `NaiveDate` | `date` | text `YYYY-MM-DD` | `DATE` | text `YYYY-MM-DD` |
| `NaiveTime` | `time` | text `HH:MM:SS.ffffff` | `TIME(6)` | text `HH:MM:SS.ffffff` |
| `DateTime<Utc>` | `timestamptz` | text RFC3339 (fixed width) | `DATETIME(6)`, UTC session | BSON datetime (ms; µs truncated) |
| `serde_json::Value` | `jsonb` | text | `JSON` | embedded document |
| `Vec<u8>` | `bytea` | blob | `BLOB` | Binary |

Decimals on SQLite: a `TEXT` column would compare `"9.99"` after `"15.00"`.
With `NUMERIC` affinity SQLite stores numbers. Very long decimals lose
precision beyond a double.

Numeric results on PostgreSQL: `SUM` and `AVG` return `numeric`; integer
and float types decode a `Decimal`, so `row.get_as::<i64>("total")` works
on both backends.

Bulk operations chunk rows to `max_params` (SQLite 32766, PostgreSQL/MySQL
65535, MongoDB 50000 rows per `insert_many`).

## SQL dialect notes

- Placeholders are `$n` in PostgreSQL and `?` in SQLite and MySQL. The same
  in raw SQL. Parameters are numbered across the whole query, subqueries
  included.
- Identifiers are double-quoted on PostgreSQL/SQLite and backtick-quoted on
  MySQL.
- `LIKE` patterns escape `%`, `_`, and `\` and add `ESCAPE '\'`.
- SQLite `LIKE` is ASCII case-insensitive, so case-sensitive `contains` /
  `startswith` / `endswith` compile to `instr` and `substr`.
- An empty `IN` list compiles to `(1=0)`. An empty needle matches
  everything.
- SQLite needs a `LIMIT` before `OFFSET`, so it emits `LIMIT -1 OFFSET n`.
  MySQL emits `LIMIT 18446744073709551615` for a bare `OFFSET`.
- `concat` treats `NULL` as empty text.
- A `NULL` value is written as the keyword `NULL`, not bound, so statement
  text stays distinct for prepared-statement caches. In `raw_sql` a
  `Value::Null` is sent untyped; keep `NULL` and non-`NULL` variants of a
  raw statement textually different (`WHERE x IS NULL`) or cast the
  parameter.

## MySQL

- **`RETURNING` emulation.** Generated keys come from `LAST_INSERT_ID()`
  stepped by `@@auto_increment_increment`, then rows are re-read by key.
  Other updates and deletes read the affected keys `FOR UPDATE` inside a
  transaction. Tables need a primary key; an update with `RETURNING` may
  not change it.
- `connect` pins `time_zone '+00:00'`, removes `NO_BACKSLASH_ESCAPES`, and
  raises `group_concat_max_len`. A pool given to `from_pool` must do the
  same.
- Default collation is case-insensitive. `contains` / `startswith` /
  `endswith` / regex are forced case-sensitive. Use `utf8mb4_bin` for
  case-sensitive equality.
- `UPDATE .. SET` assignments are reordered so every right-hand side sees
  the old values. A cycle (`SET a = b, b = a`) is `InvalidPlan`.
- Subqueries with `LIMIT`, and subqueries over the target of an
  `UPDATE`/`DELETE`, are wrapped in derived tables. A correlated `EXISTS`
  over the target table still fails with MySQL 1093.
- DDL commits implicitly. `TEXT` cannot be a primary key: use
  `VARCHAR(191)`. See [Migrations](/siderite/guides/data/migrations/).

### Native MySQL

Enable the `mysql-native` feature on `siderite-backends` and use
`mysql::native::NativeMySqlBackend` on mysql_async.
The adapter shares its canonical values and trigger-aware RETURNING engine.

```rust
use siderite_backends::mysql::native::NativeMySqlBackend;
use siderite::orm::Db;

let backend = NativeMySqlBackend::connect(&database_url).await?;
let db = Db::new(backend.clone());
// Release transaction handles before disconnecting the pool.
backend.close().await?;
```

`connect_with` accepts `NativeMySqlOptions`: defaults are 10 connections,
100 waiting callers and a 10-second checkout deadline. Startup initializes
all pool slots; `warm` repeats this after schema setup, before traffic starts.
Clean ORM sessions retain prepared statements. Raw SQL clears table metadata
and retires its session after use; transaction and schema scopes retain that
session until completion. Cancellation and unfinished transactions retire
their sockets, and interrupted handles cannot commit. Writes are never
automatically retried after a transport error or ambiguous commit.

Native URL settings use the pinned driver's syntax. The adapter passes the
live MySQL, TLS and migration crash/lock/recovery suites, survives a server
restart (the call in flight fails; later calls reconnect), and was faster
than the former SQLx adapter on every `drivers` benchmark.

### Native PostgreSQL

Enable `postgres-native` on `siderite-backends` for
`postgres::native::{NativePgBackend, NativePgOptions}`, on tokio-postgres.
It binds, decodes and classifies errors as the former SQLx backend did and
passes the live
PostgreSQL, transaction-scope, TLS and migration crash/lock/recovery
suites. Statements are prepared once per connection and cached
(`statement_cache`, default 100); a transaction starts with one
`BEGIN ISOLATION LEVEL ...`; models decode straight from driver rows. A
call cancelled mid-flight retires its connection, and nothing is retried
after a transport error: after a server restart the call in flight fails
and later calls reconnect. TLS is always built in: `sslmode` follows libpq
(`prefer` and `require` encrypt without checking the certificate,
`verify-ca` checks the chain, `verify-full` also the host name), with
`sslrootcert` or the bundled Mozilla roots. Omitted connection settings fall
back to standard libpq `PG*` environment variables (`PGHOST`, `PGHOSTADDR`,
`PGPORT`, `PGUSER`, `PGPASSWORD`, `PGPASSFILE`, `PGDATABASE`, `PGAPPNAME`,
`PGCONNECT_TIMEOUT`, `PGSSLMODE`, `PGSSLROOTCERT`, `PGTARGETSESSIONATTRS`)
and `.pgpass` password lookup (URL parameters take precedence).

```rust
use siderite_backends::postgres::native::{NativePgBackend, NativePgOptions};
use siderite::orm::Db;

let backend = NativePgBackend::connect_with(
    "postgres://app:secret@db/app?sslmode=verify-full",
    NativePgOptions { max_connections: 20, ..NativePgOptions::default() },
)
.await?;
let db = Db::new(backend);
```

Behind a transaction-mode pooler (PgBouncer, Supabase's port 6543) the
backend sends statements unnamed and sets the time zone per
transaction; per-request settings and row-level security go through
`postgres::scope`. See [Supabase](/siderite/guides/data/supabase/).

## MongoDB

- Requires MongoDB 5.0+. Transactions need a replica set (a single-node one
  is enough). No savepoints, so `bulk_create` inside a transaction is a
  capability error.
- A table is a collection. The primary key column (default `id`) is stored
  as `_id`. Missing keys are generated as `i64` values from
  `siderite_counters`, **outside** the transaction, in blocks of 64 keys
  per counter round trip (`MongoBackend::with_key_block_size`). A bulk
  insert gets consecutive keys; rollbacks and restarts leave gaps, and keys
  from different processes interleave rather than follow insertion order.
- Reads compile to aggregation pipelines. Plans are checked and compiled
  entirely before any I/O.
- Predicates follow SQL three-valued logic: `= NULL` means `IS NULL`.
- `update()` / `delete()` on a queryset with a limit, `distinct`, or joins
  becomes `pk IN (subquery)` and is therefore a `Subqueries` capability
  error.
- No foreign keys or cascades. Only `_id` is unique, plus indexes made with
  `MongoBackend::create_unique_index`.
- Inner and left joins, `DISTINCT ON`, `ArrayAgg`, and read `EXISTS` and
  `IN` subqueries compile to aggregation pipelines. A scalar subquery
  yields `NULL` for no row (an ungrouped aggregate yields its empty
  value, `COUNT` 0) and fails the query for several rows, as SQL does.
  Set operations run outside transactions. Windows, grouped or not
  (evaluated over the groups after `HAVING`), support row number, single-key
  rank and dense rank, lag and lead with literal defaults, first and last
  value, and non-distinct aggregates. `ROWS` frames map to `documents`
  windows; `RANGE` frames, and the default frame of an ordered window,
  need one numeric ordering term. Windows in transactions require
  MongoDB 5.3+.
- Row locking, subqueries in writes, and subqueries outside the filter
  of a grouped query return capability errors.

### Native MongoDB path

Enable the `mongodb-native` feature on `siderite-backends` and connect with
`MongoBackend::connect_native`. Reads and writes outside transactions then use
a small `OP_MSG` connection pool of the backend's own; the driver still runs
transactions, `raw_command` and index creation.

```rust
use siderite_backends::mongodb::{DataPath, MongoBackend};
use siderite::orm::Db;

let backend = MongoBackend::connect_native(&mongodb_url, "app").await?;
assert_eq!(backend.data_path(), DataPath::Native);
let db = Db::new(backend);
```

The native pool accepts standard and SRV URLs, verified TLS with optional
client certificates, SCRAM-SHA-256, and load-balanced endpoints. Use
`connect_native_with_client_options` to declare a Stable API. MongoDB
routers apply non-primary read preferences. Other topologies with a
non-primary preference, other auth mechanisms, and TLS verification
overrides use the driver path. `native_ineligibility()` gives the reason.
The pool has `maxPoolSize` connections (default 10, besides the driver's) and waits at
most `waitQueueTimeoutMS` (default 30 s) for one. After a network error or a
"not primary" reply it looks for the primary again and retries the read once
through the driver. Writes send the URL's write concern as the driver does and
are retryable like the driver's: inserts and key-counter updates carry a
session id and transaction number and are retried once, natively and with the
same pair, after a network or "not primary" error, so the server applies them
at most once (`retryWrites=false` turns this off; multi-document updates and
deletes are never retried). Duplicate keys are `BackendError::Constraint` with
the driver's message.

## Redis

`RedisStore` wraps a `ConnectionManager` with an optional key prefix: keys
(`get`, `set` with TTL, `set_nx`, `set_nx_px`, `del`, `exists`, `expire`, `ttl`,
`incr_by`), hashes, sets, `get_json` / `set_json`, and atomic `MULTI` /
`EXEC` pipelines. It does not implement QuerySet traits;
`BackendCapabilities::redis()` rejects every relational feature.

- Values are UTF-8; TTLs are milliseconds (`PX` / `PEXPIRE`), rejected
  below 1 ms. `set_nx` sets no TTL (`set_nx_px` creates with one in a single
  `SET NX PX`); `set` without a TTL clears an existing
  one.
- A command Redis rejects while queueing aborts the whole batch; a command
  failing during `EXEC` does not undo earlier ones.
- `pipeline` does not prefix keys: pass `store.key(..)`. `delete_namespace`
  matches `prefix*`, so end prefixes with a separator.
- Single server only: no cluster, pub/sub, lists, sorted sets, streams, or
  Lua.

`RedisCache` (feature `redis`) sits on this store. See
[Cache](/siderite/guides/production/cache/).

## Raw queries

`Db::raw_sql` returns a `QueryResult`. Decode with
`result.decode::<Model>()` (columns by name),
`result.decode_values::<(A, B)>()` (columns by position), or
`result.scalar()`. `Row::get_as::<T>(column)` decodes one value.
`Db::raw_execute` returns the affected row count. Values are always bound;
never format untrusted input into the SQL text.

MongoDB accepts BSON commands through `MongoBackend::raw_command` and
cursor queries through `MongoBackend::raw_cursor_command`; on a `Db`, use
`Db::mongo_command` and `Db::mongo_query`. These take `bson` 3 documents:
build them with the driver's `mongodb::bson` re-export, or depend on
`bson = { version = "3", features = ["serde"] }` yourself. A `bson` 2
`Document` does not type-check here.

## See also

- [Backend matrix](/siderite/reference/backend-matrix/)
- [QueryPlan IR](/siderite/internals/query-plan/)
- [Transactions](/siderite/guides/data/transactions/)

## Prefetch parameter admission

Prefetch constructs each source key's canonical identity once and uses a
hash set to deduplicate keys. Repeated references share loaded objects;
target queries are batched, without one query per source object. An explicit
prefetch queryset uses its own database's capabilities. SQL adapters count
its full compiled bind parameters before allocating the remaining IN-list
budget; NULL literals do not consume placeholders. Exhausted budgets fail
before target I/O. Empty target querysets skip parameter counting and I/O.

`Backend::read_parameter_count` returns an exact compiled read bind count;
SQL extension backends must implement it to support bounded prefetch.
`Db::read_parameter_count` exposes the same no-I/O diagnostic. Unknown SQL
counts fail explicitly. MongoDB batching uses its document batch capacity.
Sliced target querysets spanning multiple bind batches are rejected because
repeating a limit/offset per batch would change the queryset's meaning.

## Session setup

The native backends configure every new connection themselves: UTC on
PostgreSQL and MySQL, plus MySQL's SQL mode and `GROUP_CONCAT` length.
Native PostgreSQL runs extra statements first with
`NativePgOptions::session_setup`:

```rust
use siderite_backends::postgres::native::{NativePgBackend, NativePgOptions};

let backend = NativePgBackend::connect_with(
    &database_url,
    NativePgOptions {
        session_setup: vec!["SET application_name = 'my-app'".into()],
        ..NativePgOptions::default()
    },
)
.await?;
```

A setup statement must leave no transaction or lock open; its failure fails
the connection. Behind a transaction-mode pooler `session_setup` is
refused: use a [scope](/siderite/guides/data/supabase/#per-request-settings-and-row-level-security)
instead. Native MySQL takes its options through
`connect_options(Opts, limits)` (see the TLS guide).

## Verified network transports

Native PostgreSQL and MySQL always build Rustls; `siderite-backends/tls`
adds it for Redis. PostgreSQL uses `sslmode=verify-full` and a trusted
`sslrootcert` (or the bundled Mozilla roots); `prefer` and `require`
encrypt without verifying the peer, and `prefer` can fall back to
plaintext. Native MySQL's `connect_options` accepts `SslOpts` with private
roots while preserving mandatory adapter/pool settings. Redis uses `rediss`
and a configured Client plus `RedisStore::connect_with` for custom roots.
MongoDB already enables Rustls; keep certificate/hostname verification on.
SQLite has no network transport. Keep credentials and URLs out of logs.

The repository's `docs/BACKEND_TLS.md` documents deployment options and
`scripts/test_tls.py` owns the local positive/negative verification fixture.

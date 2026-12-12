# Backends

> Generated from the website pages ([guides/data/backends](https://ssraavi.github.io/siderite/guides/data/backends/), [reference/backend-matrix](https://ssraavi.github.io/siderite/reference/backend-matrix/)),
> followed by reference detail that is only kept here.

## Backends

Every QuerySet compiles to a backend-neutral `QueryPlan`. The backend
checks `required_features()` against `BackendCapabilities` **before any
I/O** and returns a typed `BackendCapabilityError` for anything it cannot
run. Nothing is silently ignored.

The compact matrix is in [Backend matrix](https://ssraavi.github.io/siderite/reference/backend-matrix/). This
page covers how to connect, dialect notes, and Redis.

### Status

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

#### Picking a backend by URL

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

#### Native SQLite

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
[Testing](https://ssraavi.github.io/siderite/guides/production/testing/).

### Canonical storage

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

### SQL dialect notes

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

### MySQL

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
  `VARCHAR(191)`. See [Migrations](https://ssraavi.github.io/siderite/guides/data/migrations/).

#### Native MySQL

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

#### Native PostgreSQL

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
`postgres::scope`. See [SUPABASE.md](SUPABASE.md).

### MongoDB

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

#### Native MongoDB path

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

### Redis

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
[Cache](https://ssraavi.github.io/siderite/guides/production/cache/).

### Raw queries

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

### See also

- [Backend matrix](https://ssraavi.github.io/siderite/reference/backend-matrix/)
- [QueryPlan IR](https://ssraavi.github.io/siderite/internals/query-plan/)
- [Transactions](https://ssraavi.github.io/siderite/guides/data/transactions/)

### Prefetch parameter admission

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

### Session setup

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
refused: use a [scope](SUPABASE.md#per-request-settings-and-row-level-security)
instead. Native MySQL takes its options through
`connect_options(Opts, limits)` (see the TLS guide).

### Verified network transports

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

## Backend matrix

Unsupported features fail with a `BackendCapabilityError` before any I/O.
Narrative notes: [Backends](https://ssraavi.github.io/siderite/guides/data/backends/). Redis is a key/hash/set
client and is not in this table.

| Feature | PostgreSQL | SQLite | MySQL | MongoDB |
|---|---|---|---|---|
| Filtering, ordering, limit, offset, distinct | yes | yes | yes | yes |
| `DISTINCT ON` | yes | capability error | capability error | yes |
| Joins (`join`, `select_related`) | yes | yes | yes | inner and left joins via `$lookup` |
| Subqueries (`Exists`, `Subquery`, `in` subquery) | yes | yes | yes | read `EXISTS`, `IN` and scalar subqueries (several rows are an error, as in SQL) |
| Transactions, savepoints | yes | yes | yes | flat transactions only |
| Isolation levels | read committed, repeatable read, serializable | serializable only | all three | none requestable |
| Row locking (`select_for_update`) | yes, plus `nowait`, `skip_locked` | capability error | yes, plus `nowait`, `skip_locked` | capability error |
| Window functions | yes | yes (3.25+) | yes | subset via `$setWindowFields`, grouped or not |
| Aggregates: count, sum, avg, min, max | yes | yes | yes | yes (`$group`) |
| `StdDev`, `Variance` | yes | capability error (`StatisticalAggregates`) | yes | yes |
| `StringAgg` | `STRING_AGG` | `group_concat` (no `DISTINCT`) | `GROUP_CONCAT(.. SEPARATOR ..)` | `$push` + `$reduce` (order unspecified) |
| `ArrayAgg` | yes (decoded as a JSON array) | capability error (`ArrayAggregates`) | `JSON_ARRAYAGG`; `DISTINCT` / `FILTER` via `GROUP_CONCAT` (decoded as a JSON array) | yes (decoded as a JSON array) |
| Regex lookup | `~` | capability error | `REGEXP_LIKE(x, ?, 'c')` | `$regex` |
| Case-insensitive lookups | `ILIKE` | `LOWER(x) LIKE LOWER(?)` | `LOWER(x) LIKE LOWER(?)` | `$regex` with `i` |
| Set operations | yes | yes | yes (`INTERSECT`/`EXCEPT` need 8.0.31) | yes, outside transactions |
| Cursor pagination (`cursor_page`) | yes | yes | yes | non-null ordering columns only (`NullableKeyset`); Redis: capability error (`KeysetPagination`) |
| `RETURNING` | yes | yes (3.35+) | emulated by the adapter | emulated by the adapter |
| Raw SQL | yes | yes | yes | capability error (`RawSql`); BSON via `raw_command` or `raw_cursor_command` |
| Bind parameter limit (`max_params`) | 65535 | 32766 | 65535 | 50000 rows per `insert_many` |
| Schema migrations | yes | yes | yes | yes (feature `mongodb`, BSON schema commands) |

### See also

- [Backends](https://ssraavi.github.io/siderite/guides/data/backends/)
- [Migrations](https://ssraavi.github.io/siderite/guides/data/migrations/)
- [Transactions](https://ssraavi.github.io/siderite/guides/data/transactions/)

## Further detail

### Status

| Backend | SQL compile | Execution | Notes |
|---|---|---|---|
| SQLite | yes | yes (`NativeSqliteBackend`, rusqlite, feature `sqlite-native`) | Row locking, regex, `DISTINCT ON`, arrays and `STDDEV` / `VARIANCE` are rejected with a capability error |
| PostgreSQL | yes | yes (`NativePgBackend`, tokio-postgres, feature `postgres-native`), live suite passed against `postgres:17` on 2026-09-29 | `tests/postgres.rs` runs when `DATABASE_URL` starts with `postgres` and is skipped otherwise. Example: `docker run -d -e POSTGRES_PASSWORD=postgres -p 5432:5432 postgres:17` then `DATABASE_URL=postgres://postgres:postgres@localhost/postgres cargo test -p siderite-backends --all-features --test postgres` |
| MySQL | yes | yes (`NativeMySqlBackend`, mysql_async, feature `mysql-native`), MySQL 8.0.31+, live suite passed against `mysql:8.4` on 2026-09-29 | `tests/mysql.rs` runs when `MYSQL_URL` (or `DATABASE_URL`) starts with `mysql`. Example: `MYSQL_URL=mysql://root@127.0.0.1:3306/siderite_test cargo test -p siderite-backends --all-features --test mysql` |
| MongoDB | subset, to `find` commands and aggregation pipelines | yes (`MongoBackend`, feature `mongodb`), MongoDB 5.0+, replica set for transactions, live suite passed against `mongo:8` as a single-node replica set on 2026-09-29 | `tests/mongodb/` runs when `MONGODB_URL` starts with `mongodb` |
| Redis | not applicable | yes (`RedisStore`, feature `redis`) | A key/hash/set API; **not** a QuerySet backend. Live suite passed against `redis:7` on 2026-09-29. `tests/redis.rs` runs when `REDIS_URL` starts with `redis` (use db 15) |
| DynamoDB | not applicable | not applicable | Design note only; not planned for v1 |

#### Running the live suites

The PostgreSQL, MySQL, MongoDB and Redis suites were run and passed against docker containers (`postgres:17`, `mysql:8.4`, `mongo:8` as a replica set, `redis:7`) on 2026-09-29. Reproduce with the root `docker-compose.yml`; the variables, the MySQL root requirement and the MongoDB replica set are described in [TESTING.md](TESTING.md#live-database-tests). SQLite suites need no setup.

### Canonical storage forms

PostgreSQL stores every `Value` natively. SQLite has fewer storage classes, so the adapter binds and expects the canonical forms from `siderite_orm::types`. Decoding accepts both the native and the canonical form.

| Rust type | PostgreSQL | SQLite | MySQL | MongoDB |
|---|---|---|---|---|
| `bool` | `boolean` | integer 0 / 1 | `TINYINT(1)` | boolean |
| `i16` / `i32` / `i64` | `smallint` / `integer` / `bigint` | integer | `SMALLINT` / `INT` / `BIGINT` | int64 |
| `f32` / `f64` | `real` / `double precision` | real | `FLOAT` / `DOUBLE` | double |
| `Decimal` | `numeric` | declare the column `NUMERIC`; bound as text, which SQLite converts to a number for comparison and `SUM` | `DECIMAL(p,s)` | Decimal128 |
| `Uuid` | `uuid` | text (hyphenated) | `CHAR(36)`, hyphenated | Binary subtype 4 |
| `NaiveDate` | `date` | text `YYYY-MM-DD` | `DATE` | text `YYYY-MM-DD` |
| `NaiveTime` | `time` | text `HH:MM:SS.ffffff` | `TIME(6)` | text `HH:MM:SS.ffffff` |
| `DateTime<Utc>` | `timestamptz` | text `YYYY-MM-DDTHH:MM:SS.ffffffZ` (fixed width, so text order is time order) | `DATETIME(6)`, UTC session | BSON datetime (milliseconds; microseconds truncated) |
| `serde_json::Value` | `jsonb` | text | `JSON` | embedded document (scalars as JSON text) |
| `Vec<u8>` | `bytea` | blob | `BLOB` | Binary |

* **Decimals on SQLite.** A `TEXT` column would compare and aggregate `"9.99"` after `"15.00"`. With `NUMERIC` affinity SQLite stores numbers, and the ORM reads them back through `Decimal::from_value`, which accepts integers and floats. Very long decimals lose precision beyond a double.
* **Numeric results on PostgreSQL.** `SUM` and `AVG` return `numeric`; integer and float types decode a `Decimal` (integral, respectively any), so `row.get_as::<i64>("total")` works on both backends.
* **Network results on PostgreSQL.** Read `INET` and `CIDR` as `String` to
  keep the prefix, or as `IpAddr` to get the address alone.
* **Durations on MySQL.** `TIME` columns keep their inferred `NaiveTime`
  type in typed SQL. If a column can hold negative or multi-day values,
  select `CAST(column AS CHAR)` for a `String` in typed SQL. Raw SQL
  returns a signed text value for durations and a typed value for clocks.

### Dialect notes

* Placeholders are `$n` in PostgreSQL and `?` in SQLite and MySQL, and the same in raw SQL: `db.raw_sql("SELECT .. WHERE id = ?", params![id])` on SQLite and MySQL, `... WHERE id = $1` on PostgreSQL. Parameters are numbered across the whole query, subqueries included. `siderite_backends::any::connect` passes that text through. `connect_with(url, AnyOptions { rewrite_placeholders: true })` accepts either form and rewrites raw `?` / `$n` to the connected dialect (strings, comments and dollar quotes stay as written; on PostgreSQL `@?`, `?|` and `?&` stay operators, while a bare JSON `?` is a placeholder unless the statement also contains `$n`, so portable code uses `jsonb_exists`; every bound parameter must be referenced by some `$n`). QuerySet plans, `sql!` and `query!` already pick a dialect and are never rewritten.
* Identifiers are always double-quoted, and any embedded `"` is doubled.
* `LIKE` patterns escape `%`, `_` and `\` and add `ESCAPE '\'`.
* SQLite `LIKE` is ASCII case-insensitive, so case-sensitive `contains`, `startswith` and `endswith` compile to `instr` and `substr` there.
* An empty `IN` list compiles to `(1=0)`. An empty needle matches everything.
* SQLite needs a `LIMIT` before `OFFSET`, so it emits `LIMIT -1 OFFSET n`.
* Date parts: PostgreSQL uses `CAST(EXTRACT(.. FROM x) AS BIGINT)` (the adapter pins each connection to UTC); SQLite uses `CAST(strftime(..) AS INTEGER)` on the canonical text forms. `week` is the ISO 8601 week on both, computed on SQLite from the Thursday of the week. `quarter` is derived from the month there.
* `concat` treats `NULL` as empty text on both: PostgreSQL `CONCAT`, SQLite `COALESCE(CAST(x AS TEXT), '') || ..`.
* Integer literals are bound as 64-bit integers. PostgreSQL functions that take `integer` (`SUBSTR`, `NTILE`, `LAG`) get a `CAST` or a literal from the compiler. `LAG(x, n, default)` needs `default` to have the column's exact type; cast it when the column is not `bigint`.
* A `NULL` value is written as the keyword `NULL`, not bound, so the server infers its type from context and a statement cache keyed by SQL text never reuses a statement that was prepared with an inferred parameter type for a later value. In `raw_sql` a `Value::Null` parameter is sent untyped (OID 0); keep `NULL` and non-`NULL` variants of a raw statement textually different (`WHERE x IS NULL`) or cast the parameter (`$1::text`).

### SQLite notes

* **Write serialization (`WriteGate`):** SQLite allows only one writer per database file. In a pooled backend, concurrent writes on separate connections contend for the file lock, causing losing connections to sleep in SQLite's busy handler (1, 2, 5 … 100 ms backoff) and driving up tail latency. `NativeSqliteBackend` serializes all writes across its clones through an in-process FIFO `WriteGate`. Uncontended writes proceed immediately; queued writers hand over the write slot without sleeping in the busy handler. Configure the maximum wait time with `with_write_timeout` (default: 5 seconds, matching the busy timeout).
* **Group commit (`group_commit`):** Autocommit writes each normally pay a commit sync (multiple `fsync` calls in rollback-journal mode). With `NativeSqliteBackend::group_commit(GroupCommit::default())`, concurrent writes queued during a flush share a single transaction and commit `fsync`. Each write runs within its own savepoint so individual errors fail only their caller, and responses are sent only after the shared commit completes, preserving durability.
* **Connections and WAL:** `NativeSqliteBackend` opens `readers` reader connections (default 10) and one writer for a file database, one connection for `:memory:`. Set `journal_mode: Some(JournalMode::Wal)` in `NativeSqliteOptions` for concurrent non-blocking reads and writes.

### MySQL notes

* Identifiers use backticks (embedded backticks doubled); placeholders are `?`. A bare `OFFSET` gets `LIMIT 18446744073709551615`.
* **`RETURNING` emulation.** Generated keys come from `LAST_INSERT_ID()` stepped by `@@auto_increment_increment` (keys of one multi-row insert are consecutive), then rows are re-read by key. Other updates and deletes read the affected keys `FOR UPDATE` inside a transaction. Tables need a primary key; an update with `RETURNING` may not change it. Primary keys are looked up in `information_schema` and cached; the cache is cleared by `execute_script`.
* `connect` pins `time_zone '+00:00'`, removes `NO_BACKSLASH_ESCAPES` and raises `group_concat_max_len` on every connection.
* The default collation is case-insensitive, so plain equality, `DISTINCT`, ordering and unique constraints are too. `contains`, `startswith`, `endswith` and regex are forced case-sensitive (`LIKE CAST(? AS BINARY)`, `REGEXP_LIKE(.., 'c')`). Use a `utf8mb4_bin` column for case-sensitive equality.
* MySQL evaluates `UPDATE .. SET` assignments left to right; the compiler reorders them so every right-hand side sees the old values, as on PostgreSQL and SQLite. A cycle (`SET a = b, b = a`) is `InvalidPlan`.
* `FILTER (WHERE ..)` compiles to `AGG(CASE WHEN .. END)`; `CONCAT` wraps arguments in `COALESCE(x, '')`; `length` is `CHAR_LENGTH`; ISO week is `WEEK(x, 3)`; decimal casts are `DECIMAL(38,10)`.
* Subqueries with `LIMIT`, and subqueries over the target of an `UPDATE`/`DELETE`, are wrapped in derived tables (errors 1235 and 1093). A correlated `EXISTS` over the target table still fails with 1093.
* Integer `SUM`, `AVG` and `/` return `DECIMAL`; typed decodes to integers work. DDL commits implicitly. `TEXT` cannot be a primary key: use `VARCHAR(191)`.

### MongoDB notes

* Requires MongoDB 5.0+; transactions need a replica set (a single-node one is enough). No savepoints, so `bulk_create` inside a transaction is a capability error.
* A table is a collection. The primary key column (default `id`; register others with `MongoBackend::with_keys(Keys::default().with(collection, column))`) is stored as `_id` and renamed back on read. Missing keys are generated as `i64` values from the `siderite_counters` collection, outside the transaction, in blocks of 64 (`MongoBackend::with_key_block_size`; one `$inc` reserves a block that later inserts take from memory, shared by clones and transactions). A bulk insert gets consecutive keys in input order. Rollbacks and process restarts leave gaps, and keys from different processes interleave rather than follow insertion order; explicit keys do not advance the counter.
* Simple reads (a collection, no grouping, aggregates or `DISTINCT`, a projection of plain columns under their own names, ordering by plain columns) compile to a `find` command; a limited `find` asks for the whole result in its first batch. Every other read compiles to an aggregation pipeline (`$match`, `$group`, `$sort`, `$skip`, `$limit`, `$project`). Plans are checked and compiled entirely before any I/O; see the module docs of `siderite_backends::mongodb` for the full mapping of plan nodes.
* Predicates follow SQL three-valued logic: negations carry explicit non-`NULL` guards, and `= NULL` means `IS NULL`.
* `update()`/`delete()` on a queryset with a limit, `distinct` or joins becomes `pk IN (subquery)` and is therefore a `Subqueries` capability error.
* No foreign keys or cascades; only `_id` is unique, plus indexes made with `MongoBackend::create_unique_index`. Duplicate-key and validation failures map to `BackendError::Constraint`.
* `Update`/`Delete` with `RETURNING` pin the matching ids first; outside a transaction a concurrent writer can interleave.
* BSON escape hatches (`Db::mongo_command`, `Db::mongo_query`, `MongoBackend::raw_command`, `raw_cursor_command`) take `bson` 3 documents. Build them with `mongodb::bson`, or depend on `bson = { version = "3", features = ["serde"] }`; a `bson` 2 `Document` does not type-check.

#### Native MongoDB path

Feature `mongodb-native` (off by default) adds `MongoBackend::connect_native(url, database)` (and `connect_native_with(url, database, NativeOptions)`). Reads (`find` and `aggregate`, with `getMore` / `killCursors`) and writes (`insert`, `update`, `delete`, the key counter's `findAndModify`) outside transactions then go out as `OP_MSG` on a pool of the backend's own; the driver client is still connected and runs every transaction, `raw_command` and index creation, and whatever the native pool cannot start.

* The native pool accepts standard and SRV URLs, verified TLS with optional client certificates, SCRAM-SHA-256, and load-balanced endpoints. Use `connect_native_with_client_options` to declare a Stable API. A router applies non-primary read preferences. Other topologies with a non-primary preference, other auth mechanisms and TLS verification overrides use the driver path. `data_path()` and `native_ineligibility()` report the selected path and fallback reason.
* The pool holds `maxPoolSize` connections (default 10) besides the driver's, opened on demand with `connectTimeoutMS`; a read waits at most `waitQueueTimeoutMS` (default 30 s) for one, then fails with `BackendError::Connection`. Checkout needs no cross-task hop. A read cancelled while its reply is due hands the connection to a task that finishes reading it (and kills a cursor it opened); one cancelled mid-write closes it.
* Commands carry no `lsid` / `$clusterTime` (a read outside a session needs neither; causal consistency is not offered outside sessions on either path). Rows decode through the same raw-BSON decoder as the driver path.
* `ok: 0` maps to the same `BackendError` as on the driver path. Network errors and "not primary" / shutdown / interrupted replies retire the server's connections, send the pool looking for the primary again, and retry the read once through the driver (only when no row was delivered yet).
* Writes are the driver's commands (`ordered: true`; `insert` documents in a kind-1 sequence split at `maxWriteBatchSize` / `maxMessageSizeBytes` or `NativeOptions::max_write_batch_size`; `update` `{q, u, multi: true}`, `u` a document or pipeline; `delete` `{q, limit: 0}`) with the database's write concern exactly as the driver serializes it (none when the URL sets none). `w=0` keeps writes on the driver. `writeErrors` / `writeConcernError` become the driver's own error values, so `E11000` / 121 are `Constraint` with the driver's message (minus its `inserted_ids` and labels).
* Retryable writes as on the driver: `insert` and `findAndModify` carry `lsid` (a native session pool: UUID v4, one command at a time per session, idle `logicalSessionTimeoutMinutes - 1` or network-errored sessions discarded) and an increasing `txnNumber`, unless `retryWrites=false` or the server is a standalone. After a network error or a `RetryableWriteError` / not-primary / shutdown / network / `ExceededTimeLimit` error (also as `writeConcernError`) the generation is retired, the primary rediscovered (waiting up to `serverSelectionTimeoutMS`) and the command resent once with the same `lsid` and `txnNumber`. Multi-document `update` / `delete` are not retried. A write that may have been sent never moves to the driver; one the pool cannot start does. A cancelled write drains its connection and discards its session.
* Test it with `SIDERITE_MONGO_NATIVE=1 MONGODB_URL=... cargo test -p siderite-backends --features mongodb-native --test mongodb -- --include-ignored --test-threads 1 --skip failover::`: the whole live suite runs on the native path (and fails if the deployment does not qualify); `tests/mongodb/native.rs`, `tests/mongodb/native_writes.rs` (its fail-point tests need a server started with `--setParameter enableTestCommands=1`) and the failover tests (`MONGODB_FAILOVER_URL`, a three-member replica set; reads, and inserts checked for duplicates) cover what is specific to it.

### Locking notes

* `select_for_update()` keeps locks until the surrounding transaction ends; use it inside `Db::transaction`. Outside one, PostgreSQL releases the locks immediately.
* PostgreSQL refuses `FOR UPDATE` on the nullable side of an outer join, so do not combine it with `select_related` or filters through nullable foreign keys.

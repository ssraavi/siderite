# siderite-backends

Query compilers and database adapters for the [siderite] ORM. A
`QuerySet` compiles to a backend-neutral `QueryPlan`; this crate turns
that plan into parameterised SQL or MongoDB pipelines and runs it on a
native driver. Values are **always** bound, never interpolated, and
every plan is checked against the backend's capabilities before any I/O.

| Backend | Feature | Type | Notes |
|---|---|---|---|
| SQLite | `sqlite-native` | `NativeSqliteBackend` | rusqlite, in process; reader pool plus one queued writer |
| PostgreSQL | `postgres-native` | `NativePgBackend` | tokio-postgres; Rustls TLS |
| MySQL 8.0.31+ | `mysql-native` | `NativeMySqlBackend` | mysql_async |
| MongoDB 5.0+ | `mongodb` | `MongoBackend` | Supported QuerySet subset; replica set for transactions |
| MongoDB (native reads/writes) | `mongodb-native` | `MongoBackend::connect_native` | Own `OP_MSG` pool for reads and retryable writes |
| Redis | `redis` | `RedisStore` | Key/hash/set client, not a QuerySet backend |

## Installation

```toml
[dependencies]
siderite-web = "0.2"
siderite-backends = { version = "0.2", features = ["postgres-native"] }
```

No backend is on by default (SQLite was before 0.3): enable
`sqlite-native` for SQLite. The older feature names `sqlite`, `postgres`
and `mysql` (which once selected SQLx backends) are aliases of the native
ones. See [Upgrading to 0.2][upgrading] for the SQLx removal.

## Connecting

Pick the SQL backend from a URL (`sqlite:`, `postgres://`, `mysql://`):

```rust
let db = siderite_backends::any::connect(&std::env::var("DATABASE_URL")?)
    .await?;
```

Or construct one directly:

```rust
use siderite::orm::Db;
use siderite_backends::postgres::native::{NativePgBackend, NativePgOptions};
use siderite_backends::sqlite::native::{
    JournalMode, NativeSqliteBackend, NativeSqliteOptions,
};

let sqlite = NativeSqliteBackend::connect_with(
    "sqlite://app.db?mode=rwc",
    NativeSqliteOptions {
        journal_mode: Some(JournalMode::Wal),
        ..NativeSqliteOptions::default()
    },
)
.await?;
let db = Db::new(sqlite);

let pg = NativePgBackend::connect_with(
    "postgres://app:secret@db/app?sslmode=verify-full",
    NativePgOptions { max_connections: 20, ..NativePgOptions::default() },
)
.await?;
let db = Db::new(pg);
```

MongoDB (feature `mongodb`):

```rust
use siderite::orm::Db;
use siderite_backends::mongodb::MongoBackend;

let db = Db::new(MongoBackend::connect(&mongodb_url, "app").await?);
```

With `mongodb-native`, `MongoBackend::connect_native` adds the native
`OP_MSG` path for reads and retryable writes; the driver keeps
transactions, raw commands and index creation.

Then use the models as usual: `User::objects(&db).filter(..).all()`.

## Backend notes

- **SQLite.** Reads run on the calling task over a set of reader
  connections; writes queue for one writer on Tokio's blocking pool.
  `group_commit` batches concurrent autocommit writes; `single_process`
  takes an exclusive lock for lower read overhead. Row locking, regex,
  `DISTINCT ON`, arrays and statistical aggregates are capability errors.
- **PostgreSQL.** Every value is stored natively. Supports `sslmode`,
  client certificates, `.pgpass` and per-connection `session_setup`;
  supports `DISTINCT ON`, arrays, regex and row locking.
- **MySQL.** UTC sessions, a fixed SQL mode, a bounded pool with a
  checkout deadline, and trigger-aware `RETURNING` emulation.
- **MongoDB.** A table is a collection; the primary key is `_id`. Reads
  compile to aggregation pipelines, including joins, `DISTINCT ON`,
  `ArrayAgg`, `EXISTS` / `IN` / scalar subqueries and window functions.
  Missing keys come from a counter collection in blocks. Raw commands go
  through `Db::mongo_command` and `Db::mongo_query` (bson 3 documents).
- **Redis.** `RedisStore` offers keys with millisecond TTLs, hashes, sets,
  JSON helpers and atomic `MULTI` / `EXEC` pipelines under an optional
  key prefix. It backs `RedisCache` in [`siderite-cache`][cache].

Canonical storage of each Rust type per backend (decimals, UUIDs,
timestamps, JSON) is listed in the [backends guide][guide].

## Raw SQL

```rust
use siderite::orm::params;
use siderite_backends::any::{AnyOptions, connect_with};

// Optional: rewrite `?` / `$n` placeholders for whichever engine the URL
// names, so the same raw SQL runs everywhere.
let db = connect_with(&url, AnyOptions { rewrite_placeholders: true })
    .await?;
let rows = db
    .raw_sql("SELECT * FROM todos WHERE id = ?", params![id])
    .await?;
```

QuerySet plans and the `query!` / `sql!` macros already compile per
dialect and are never rewritten.

## Features

| Feature | Enables |
|---|---|
| `sqlite-native` | SQLite |
| `postgres-native` | PostgreSQL |
| `mysql-native` | MySQL |
| `mongodb` | MongoDB through the official driver |
| `mongodb-native` | MongoDB plus the native `OP_MSG` data path |
| `redis` | `RedisStore` |
| `tls` | Redis over TLS (PostgreSQL and MySQL always build Rustls) |
| `sqlite`, `postgres`, `mysql` | Aliases of the native features |

## Documentation

- [Backends guide][guide], [backend matrix][matrix],
  [transactions][transactions]
- [API documentation][docs]
- [Changelog][changelog]

## License

Licensed under either of [Apache License, Version 2.0][apache] or
[MIT license][mit] at your option.

[siderite]: https://github.com/ssraavi/siderite
[cache]: https://crates.io/crates/siderite-cache
[upgrading]: https://ssraavi.github.io/siderite/start/upgrading/
[guide]: https://ssraavi.github.io/siderite/guides/data/backends/
[matrix]: https://ssraavi.github.io/siderite/reference/backend-matrix/
[transactions]: https://ssraavi.github.io/siderite/guides/data/transactions/
[docs]: https://docs.rs/siderite-backends
[changelog]: https://github.com/ssraavi/siderite/blob/master/CHANGELOG.md
[apache]: https://github.com/ssraavi/siderite/blob/master/LICENSE-APACHE
[mit]: https://github.com/ssraavi/siderite/blob/master/LICENSE-MIT

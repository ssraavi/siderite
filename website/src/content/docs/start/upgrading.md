---
title: Upgrading to 0.2
description: Breaking changes from 0.1 to 0.2 (SQLx removal, bson 3, MSRV) and how to update an application.
---

0.2 replaces the SQLx backends with native drivers and moves MongoDB to
bson 3. Most applications that connect with `connect(url)` and use the ORM
only need the toolchain update; code that touched SQLx types, passed its own
BSON documents or read readiness from request extensions needs the edits
below. The full list is in the
[changelog](https://github.com/ssraavi/siderite/blob/master/CHANGELOG.md).

## Checklist

1. Install Rust 1.100.1 or newer (`siderite setup --install`).
2. Bump every `siderite-*` dependency to `0.2` (the facade stays
   `siderite-web`).
3. Remove SQLx from your manifest and replace SQLx types (see below).
4. If you use MongoDB: depend on `bson = "3"` or use `mongodb::bson`, then
   port your own BSON code.
5. Run `siderite verify`, then your live-database tests.

## Rust 1.100.1

The minimum supported Rust version rises from 1.99 to 1.100.1.

## SQLx is gone

The SQLx-based `SqliteBackend`, `PgBackend` and `MySqlBackend` are removed
and `Cargo.lock` holds no SQLx crate. The native backends bind, decode and
classify errors as the 0.1 backends did.

What keeps compiling:

- `SqliteBackend`, `PgBackend` and `MySqlBackend` are deprecated aliases of
  `NativeSqliteBackend`, `NativePgBackend` and `NativeMySqlBackend`, so
  `PgBackend::connect(url)` still works (with a deprecation warning).
- The `sqlite`, `postgres` and `mysql` features of `siderite-backends` are
  aliases of `sqlite-native`, `postgres-native` and `mysql-native`.
- `siderite_backends::any::{connect, connect_backend}` are unchanged.

What you must change:

| 0.1 | 0.2 |
|---|---|
| `SqliteBackend::from_pool(pool)`, `PgBackend::from_pool`, `MySqlBackend::from_pool` | Removed. Connect by URL; the backend owns its pool. |
| `connect_with(url, sqlx::PoolOptions)` | `connect_with(url, Native*Options)`; `max_connections` and `acquire_timeout` keep their meaning. |
| `connect_with_init(url, options, ConnectionInit)` on PostgreSQL | `NativePgOptions { session_setup: vec![..], ..Default::default() }` |
| `connect_with_init` on MySQL | `NativeMySqlBackend::connect_options(opts, options)` with init statements on a `mysql_async::OptsBuilder` (pin `mysql_async` to the version `siderite-backends` uses) |
| `connection_init::ConnectionInit` | Removed. |
| `tls` feature for PostgreSQL / MySQL TLS | Not needed: the native drivers always build Rustls. `tls` now only concerns Redis. |
| `sqlx::Row`, `sqlx::query(..)` on the backend's pool | `Db::raw_sql`, `Db::native_sql` or the [checked SQL macros](/siderite/guides/data/sql-macros/). |

Example:

```rust
use siderite_backends::postgres::native::{NativePgBackend, NativePgOptions};

let db = NativePgBackend::connect_with(
    &url,
    NativePgOptions {
        max_connections: 20,
        session_setup: vec!["SET statement_timeout = '5s'".into()],
        ..Default::default()
    },
)
.await?;
```

Behaviour to check:

- **MySQL authentication.** Without SQLx's RSA key exchange,
  `sha256_password` and a first `caching_sha2_password` login need TLS.
  Connect over TLS, or use `mysql_native_password` for local
  development.
- **SQLite.** Reads run on reader connections on the calling task, writes
  queue for one writer connection. Tune with `NativeSqliteOptions`
  (`readers`, `journal_mode`, `synchronous`, `reads`, `writes`).
- **Raw SQL placeholders.** `connect` does not rewrite placeholders. To run
  the same `?` or `$n` text on every SQL database, connect with
  `any::connect_with` and set `AnyOptions::rewrite_placeholders`.
- **Benchmarks.** `--sqlite-driver sqlx` / `--mysql-driver sqlx` are gone
  from `benchmarks/run_benchmarks.py`.

## MongoDB: bson 3

`siderite-backends` now uses `bson` 3 and the `mongodb` driver's `bson-3`
feature. `Db::mongo_command` and `Db::mongo_query` (and the matching
`Executor` methods), `MongoBackend::raw_command` and `raw_cursor_command`
take and return bson 3 `Document`s, and `MongoBackend::database` hands out
a driver built on bson 3. ORM code that does not build BSON itself is
unaffected.

Depend on the same major version, either through the driver's re-export
(`mongodb::bson`) or directly:

```toml
bson = { version = "3", features = ["serde"] }
```

An application that also depends on `mongodb` with default features builds
both bson 2 and 3; use `default-features = false` with the `compat-3-3-0`
and `bson-3` features to build only 3.

Common edits (see the upstream
[migration guide](https://github.com/mongodb/bson-rust/blob/main/migration-3.0.md)):

| bson 2 | bson 3 |
|---|---|
| `bson::to_document`, `bson::from_document` | `serialize_to_document`, `deserialize_from_document` (need the `serde` feature) |
| `bson::from_slice`, `bson::to_vec` | `deserialize_from_slice`, `serialize_to_vec` |
| `doc.get_str("k") == Ok("v")` | `doc.get_str("k").ok() == Some("v")` (one `bson::error::Error` type) |
| `Regex { pattern: "a".into(), .. }` | `Regex { pattern: "a".try_into()?, .. }` (`CString`, no `0` byte) |
| `rawdoc.append("key", v)` | `rawdoc.append(cstr!("key"), v)` |
| `RawElement::len` | `RawElement::size` |

## JSON key order

`serde_json` is now always built with `preserve_order`, so
`serde_json::Value` objects keep insertion order in every build. In 0.1 this
was only on when the `mongodb` feature pulled it in; otherwise a `Value`
dump sorted keys. Update snapshot tests that expected sorted keys.

## Other API changes

- **Readiness.** Read readiness through the `Readiness` extractor; it is
  no longer inserted into request extensions by a router layer.
- **MongoDB compiler.** `compile::CompiledQuery` has `read: Read`
  (`Read::Find(..)` or `Read::Pipeline(..)`) instead of `pipeline`.
- **MongoDB keys.** Generated keys are reserved in blocks of 64, so keys
  from several processes interleave and a restart leaves gaps.
  `MongoBackend::with_key_block_size(1)` restores one `$inc` per insert.
- **Point lookups.** `QuerySet::get` drops `ORDER BY` unless `limit`,
  `offset` or `distinct_on` needs it.
- **Joins through non-null keys.** `join`, `select_related` and related
  filters use `INNER JOIN` through non-null foreign keys. Rows are the
  same under referential integrity, but a row whose non-null key points at
  nothing (MongoDB, or SQL without a constraint) is now dropped.
  Hand-written `FkSlot` impls get `NULLABLE` (default `true`); code that
  builds `RelHop` values sets the new `nullable` field.
- **`ArrayAgg` capability.** It now checks
  `Feature::ArrayAggregates` instead of `Feature::Arrays`.
- **Dump options.** `DumpOptions` has an `exclude_unset` field: build it
  with `DumpOptions::new()` and the builder methods rather than a struct
  literal. `model::prepare_object` returns the present fields as a
  `FieldsSet`.

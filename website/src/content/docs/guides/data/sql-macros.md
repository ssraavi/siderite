---
title: Checked SQL
description: query!, query_as! and query_scalar! check raw SQL against the database at build time, with an offline cache for CI.
---

`siderite::query!`, `query_as!` and `query_scalar!` check a SQL statement
at build time: the database prepares it (nothing runs) and reports its
parameters and columns. The macro then expands to a `TypedQuery` whose rows
decode by column index, with the types the database reported.

```rust
let todo = siderite::query!("SELECT id, title, note FROM todos WHERE id = ?", id)
    .fetch_one(&db)
    .await?;
// todo.id: i64, todo.title: String, todo.note: Option<String>

#[derive(Debug)]
struct Todo { id: i64, title: String }
let todos = siderite::query_as!(Todo, "SELECT id, title FROM todos")
    .fetch_all(&db)
    .await?;

let count: i64 = siderite::query_scalar!("SELECT COUNT(*) FROM todos")
    .fetch_one(&db)
    .await?;
```

Each query offers `fetch_all`, `fetch_one` (`QueryError::DoesNotExist`
without rows), `fetch_optional` and `execute` (rows changed). Placeholders
follow the backend: `?` on SQLite and MySQL, `$1` on PostgreSQL.

## Types

| Database type | Rust type |
|---|---|
| boolean | `bool` |
| integers | `i64` |
| floating point | `f64` |
| `numeric` / `DECIMAL` | `siderite::orm::typed::Decimal` |
| text | `String` |
| bytes | `Vec<u8>` |
| `uuid` | `typed::Uuid` |
| `date` / `time` | `typed::Date` / `typed::Time` |
| `timestamptz` / `DATETIME` | `typed::Timestamp` (UTC) |
| `json` / `jsonb` / arrays | `typed::Json` |
| anything else | `siderite::orm::Value` |

A column is `Option<T>` unless the database proves it `NOT NULL`:

- **PostgreSQL** reports every type; a column read straight from a table
  is `NOT NULL` when its definition is and no outer join can null it.
  Expressions (`count(*)` included) are nullable.
- **MySQL** reports column types and `NOT NULL` (accounting for outer joins
  and aggregates), but no parameter types.
- **SQLite** reports declared types (an affinity outside `STRICT` tables)
  and no parameter types. Migrations store dates, UUIDs and JSON as
  `TEXT`, so override those columns. An unaliased `COUNT(..)` is a
  non-null integer; other expressions are `Value`.

Arguments are checked against the parameter types the database reports:
an `i64` parameter takes `i64`, `&i64`, `Option<i64>` or narrower
integers; a text parameter takes `String` or `&str`.

## Overrides

Write them in the column alias:

| Alias | Effect |
|---|---|
| `AS "id!"` | not null |
| `AS "note?"` | nullable |
| `AS "at: Timestamp"` | decode as that type (`_` infers it from a `query_as!` field) |
| `AS "at!: Timestamp"` | both |

## Databases and the offline cache

The macros check against `SIDERITE_DATABASE_URL`, then `DATABASE_URL`;
`db = "analytics"` checks against `SIDERITE_DATABASE_URL_ANALYTICS`. Live
checks need the matching feature of the `siderite` crate: `sql-sqlite`,
`sql-postgres` or `sql-mysql`.

Without a database, or with `SIDERITE_OFFLINE=true`, the macros read the
offline cache: one `.siderite/query-<sha256>.json` per statement at the
workspace root (or `SIDERITE_OFFLINE_DIR`). Commit it, and refresh it after
changing a query or the schema:

```bash
siderite sql prepare
```

Arguments after `--` go to `cargo check`, for example
`siderite sql prepare -- --features my-app/live-sql` when the live-check
feature is behind a feature of your own package.

`siderite sql prepare` empties the cache, rebuilds the packages that use
the macros and writes an entry for every statement; entries no query uses
disappear. `--check` compares a fresh run with the committed cache and
exits with 1 on any missing, changed or unused entry, for CI. Each macro
includes its cache file, so editing the cache rebuilds the crate.

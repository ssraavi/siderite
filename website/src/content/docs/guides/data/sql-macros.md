---
title: Checked SQL
description: query!, query_as! and query_scalar! check raw SQL against the database at build time, with an offline cache for CI.
---

`siderite::query!`, `query_as!` and `query_scalar!` check a SQL statement
at build time: the database prepares it (nothing runs) and reports its
parameters and columns. The macro then expands to a `TypedQuery` whose rows
decode by column index, with the types the database reported. File-based
(`query_file!`, `query_file_as!`, `query_file_scalar!`), item-form
(`#[siderite::sql_query]`), multi-database (`dbs = [...]`), arity-only
(`*_unchecked!`) and multi-dialect (`siderite::sql!`) variants cover the
full workflow.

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

#[siderite::sql_query("SELECT id, title FROM todos WHERE id = ?", id: i64)]
#[derive(Debug)]
struct TodoRow;
let named = TodoRow::fetch_one(&db, 1).await?;
```

Each query offers `fetch_all`, `fetch_one` (`QueryError::DoesNotExist`
without rows), `fetch_optional` and `execute` (rows changed). Placeholders
follow the backend: `?` on SQLite and MySQL, `$1` on PostgreSQL.

When `query_as!` (or `query_file_as!`) targets a `#[derive(Model)]` struct,
it also checks column nullability and `SqlType` compatibility against
`ModelMeta` at compile time.

## Files, item queries, unchecked and `sql!`

- **`query_file!`, `query_file_as!`, `query_file_scalar!`**: read SQL from a
  path relative to `CARGO_MANIFEST_DIR` and register it with `include_str!`
  so edits trigger a rebuild.
- **`#[siderite::sql_query(...)]`**: attach to a unit struct (`struct Row;`)
  to generate the fields and `query`, `fetch_all`, `fetch_one`,
  `fetch_optional` and `execute` methods, with parameters declared as
  `, id: i64`. Accepts inline SQL or `file = "queries/todo.sql"`.
- **`query_unchecked!`, `query_as_unchecked!`, `query_scalar_unchecked!`**
  (and `query_file_*_unchecked!`): skip database introspection and check
  placeholder arity (pass `dialect = "sqlite"`, `"postgres"` or `"mysql"`
  when SQL uses dialect-specific tokens like PostgreSQL JSON `?`/`#>` or
  MySQL `#` comments / `\'` escapes).
- **`siderite::sql!("SELECT ... WHERE id = :id", id)`**: translates neutral
  `:name` placeholders at compile time into `$1` (PostgreSQL) and `?`
  (MySQL / SQLite), picking the dialect string and parameter order by
  `BackendKind` at runtime with no SQL parsing at runtime (`DialectQuery`).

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
`db = "analytics"` checks against `SIDERITE_DATABASE_URL_ANALYTICS`, and
`dbs = ["default", "sqlite_test"]` checks against several databases and
requires compatible parameter and column types (using the widest
nullability). Live checks need the matching feature of the `siderite`
crate: `sql-sqlite`, `sql-postgres` or `sql-mysql`.

Without a database, or with `SIDERITE_OFFLINE=true`, the macros read the
offline cache: one `.siderite/query-<sha256>.json` per statement and a
schema fingerprint file (`.siderite/schema.fingerprint`, or
`schema-<alias>.fingerprint` for named aliases) at the workspace root (or
`SIDERITE_OFFLINE_DIR`). Commit them, and refresh them after changing a
query or the schema:

```bash
siderite sql prepare
```

`siderite migrate` and `siderite rollback` refresh the fingerprint file when
an offline cache exists, causing affected crates to recompile and flagging
stale offline entries until `siderite sql prepare` runs again.

Arguments after `--` go to `cargo check`, for example
`siderite sql prepare -- --features my-app/live-sql` when the live-check
feature is behind a feature of your own package.

`siderite sql prepare` rebuilds the packages that use the macros into a
staging directory, verifies a consistent schema fingerprint per alias,
and updates the committed cache while removing obsolete entries (leaving
the existing cache untouched if compilation or verification fails).
`--check` compares a fresh run with the committed cache and exits with 1
on any missing, changed or unused entry, for CI. Each macro includes its
cache file and schema fingerprint, so editing either rebuilds the crate.

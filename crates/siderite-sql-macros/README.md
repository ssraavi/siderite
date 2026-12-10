# siderite-sql-macros

Compile-time checked SQL for [siderite]. `query!`, `query_as!` and
`query_scalar!` ask the database to prepare a statement at build time
(nothing runs), read its parameter and column types, and expand to a
typed query whose rows decode by column index. Builds without a database
read an offline cache in `.siderite/` instead.

> Use these macros through the facade crate [`siderite-web`][facade]
> (`siderite::query!` and friends). Enable `sql-sqlite`, `sql-postgres`
> or `sql-mysql` on `siderite-web` for live checks.

## Example

```rust
let todo = siderite::query!(
    "SELECT id, title, note FROM todos WHERE id = ?",
    id
)
.fetch_one(&db)
.await?;
// todo.id: i64, todo.title: String, todo.note: Option<String>

#[derive(Debug)]
struct Todo {
    id: i64,
    title: String,
}

let todos = siderite::query_as!(Todo, "SELECT id, title FROM todos")
    .fetch_all(&db)
    .await?;

let count: i64 = siderite::query_scalar!("SELECT COUNT(*) FROM todos")
    .fetch_one(&db)
    .await?;
```

Each query offers `fetch_all`, `fetch_one`, `fetch_optional` and
`execute`. Placeholders follow the backend: `?` on SQLite and MySQL, `$1`
on PostgreSQL. When `query_as!` targets a `#[derive(Model)]` struct, it
also checks column nullability and types against the model metadata.

## The macro family

| Macro | Does |
|---|---|
| `query!`, `query_as!`, `query_scalar!` | Inline SQL, checked against the database |
| `query_file!`, `query_file_as!`, `query_file_scalar!` | SQL from a file relative to `CARGO_MANIFEST_DIR`; edits trigger a rebuild |
| `#[sql_query("...", id: i64)]` | On a unit struct: generates fields and `fetch_*` / `execute` methods |
| `*_unchecked!` | Skip introspection and check placeholder arity only |
| `sql!("... :id ...", id)` | Neutral `:name` placeholders translated to `$n` or `?` at compile time; the dialect is picked at runtime |

`db = "analytics"` checks against `SIDERITE_DATABASE_URL_ANALYTICS`;
`dbs = ["default", "sqlite_test"]` checks against several databases and
requires compatible types.

## Types and nullability

Integers decode as `i64`, floating point as `f64`, text as `String`,
bytes as `Vec<u8>`, and `numeric`, `uuid`, dates, times, timestamps and
JSON as the matching types in `siderite::orm::typed`. A column is
`Option<T>` unless the database proves it `NOT NULL`. Override in the
column alias:

| Alias | Effect |
|---|---|
| `AS "id!"` | Not null |
| `AS "note?"` | Nullable |
| `AS "at: Timestamp"` | Decode as that type |
| `AS "at!: Timestamp"` | Both |

## Offline builds and CI

The macros check against `SIDERITE_DATABASE_URL`, then `DATABASE_URL`.
Without a database, or with `SIDERITE_OFFLINE=true`, they read the
offline cache: one `.siderite/query-<sha256>.json` per statement plus a
schema fingerprint. Commit the cache, refresh it with
`siderite sql prepare` after changing a query or the schema, and verify
it in CI with `siderite sql prepare --check`.

## Features

| Feature | Enables |
|---|---|
| `sqlite`, `postgres`, `mysql` | Live checks against that database |

On `siderite-web` these are `sql-sqlite`, `sql-postgres` and
`sql-mysql`.

## Documentation

- [Compile-time checked SQL guide][guide]
- [API documentation][docs]
- [Changelog][changelog]

## License

Licensed under either of [Apache License, Version 2.0][apache] or
[MIT license][mit] at your option.

[siderite]: https://github.com/ssraavi/siderite
[facade]: https://crates.io/crates/siderite-web
[guide]: https://ssraavi.github.io/siderite/guides/data/sql-macros/
[docs]: https://docs.rs/siderite-sql-macros
[changelog]: https://github.com/ssraavi/siderite/blob/master/CHANGELOG.md
[apache]: https://github.com/ssraavi/siderite/blob/master/LICENSE-APACHE
[mit]: https://github.com/ssraavi/siderite/blob/master/LICENSE-MIT

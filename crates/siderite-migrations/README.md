# siderite-migrations

Django-inspired schema migrations for the [siderite] ORM. The
autodetector diffs snapshots of your compiled models (`ModelMeta`) against
the migration graph and writes JSON migration files; the executor applies
them through `siderite_orm::Db` on PostgreSQL, SQLite, MySQL or MongoDB.

## Usage

Most projects never call this crate directly: `AppCli` in
[`siderite-cli`][cli] wires it into the application binary, so
`makemigrations` sees the compiled models.

```bash
siderite makemigrations --name add_users
siderite migrate
siderite showmigrations
siderite rollback --steps 1
```

| Command | What it does |
|---|---|
| `makemigrations [--name SLUG] [--empty] [--dry-run]` | Diff the models against the graph and write `migrations/NNNN_slug.json`; never connects to a database |
| `migrate [TARGET] [--dry-run]` | Apply unapplied migrations up to `TARGET` |
| `rollback --steps N` / `rollback TARGET` | Unapply the last `N` migrations, or everything after `TARGET` |
| `showmigrations` | `[X]` applied / `[ ]` pending, in graph order |
| `squashmigrations FROM TO [--name SLUG]` | Collapse a contiguous range into one migration |

`--dry-run` prints the SQL (or MongoDB commands) and executes nothing.

## Embedding migrations in the binary

```rust
use siderite_migrations::{
    EmbeddedFile, MigrationGraph, Migrator, embed_migrations, load_embedded,
};

const MIGRATIONS: &[EmbeddedFile] = embed_migrations!("migrations");

let graph = MigrationGraph::build(load_embedded(MIGRATIONS)?)?;
let report = Migrator::new(&db, &graph).migrate(None, false).await?;
```

The build fails on invalid JSON, a missing or duplicate `id`, or a
dependency on a migration that is not embedded. Without embedding,
`load_dir` reads the `migrations/` directory at runtime.

## File format

One pretty-printed JSON file per migration:

```json
{
  "id": "0001_initial",
  "dependencies": [],
  "operations": [
    { "op": "create_model",
      "model": { "name": "Author", "table": "authors", "fields": [] } }
  ],
  "atomic": true,
  "checksum": "cbf29ce484222325"
}
```

- The graph must be a single-headed DAG; missing dependencies, cycles and
  multiple leaves are errors.
- The checksum covers `id`, `dependencies`, `operations`, `atomic` and
  `replaces`. An applied migration whose file changed is refused.
- `atomic` wraps the migration in a transaction where DDL is
  transactional (PostgreSQL, SQLite).

## Operations

`CreateModel`, `DeleteModel`, `AddField`, `RemoveField`, `AlterField`,
`RenameField`, `RenameModel`, `CreateIndex`, `DeleteIndex`,
`AddConstraint`, `DeleteConstraint`, `RunSQL` and `RunRust`. Every
operation has a reverse except `RunSQL` without `reverse_sql` and
`RunRust` without `backwards`; rollback refuses irreversible migrations
instead of guessing. Renames are applied only when hinted
(`RenameHints`), so a rename is never mistaken for a drop and an add.

## Safety

- `migrate` and `rollback` take a backend lock first (PostgreSQL advisory
  lock, MySQL `GET_LOCK`, SQLite `BEGIN IMMEDIATE`, a MongoDB lock
  document), so concurrent replicas cannot apply a migration twice.
  `--lock-timeout-ms` bounds the wait.
- SQLite changes that `ALTER TABLE` cannot express rebuild the table.
- MySQL DDL is not transactional, so progress is recorded per statement
  and an interrupted migration resumes where it stopped;
  `inspectmigrations` reports interrupted or uncertain state.

## Main items

| Module | Contents |
|---|---|
| `state` | Serializable model snapshots built from `ModelMeta` |
| `operation` | The operations above |
| `autodetector` | Deterministic `diff` between two states |
| `schema_editor` | PostgreSQL, SQLite and MySQL DDL |
| `loader`, `migration` | JSON files, dependency graph, checksums |
| `executor` | `Migrator`: history table, migrate, rollback, dry run |
| `cli` | The management commands, called from the app binary |

## Features

| Feature | Enables |
|---|---|
| `mongodb` | MongoDB migrations (collections, named and unique indexes) |

## Documentation

- [Migrations guide][guide]
- [CLI guide][cli-guide]
- [API documentation][docs]
- [Changelog][changelog]

## License

Licensed under either of [Apache License, Version 2.0][apache] or
[MIT license][mit] at your option.

[siderite]: https://github.com/ssraavi/siderite
[cli]: https://crates.io/crates/siderite-cli
[guide]: https://ssraavi.github.io/siderite/guides/data/migrations/
[cli-guide]: https://ssraavi.github.io/siderite/guides/production/cli/
[docs]: https://docs.rs/siderite-migrations
[changelog]: https://github.com/ssraavi/siderite/blob/master/CHANGELOG.md
[apache]: https://github.com/ssraavi/siderite/blob/master/LICENSE-APACHE
[mit]: https://github.com/ssraavi/siderite/blob/master/LICENSE-MIT

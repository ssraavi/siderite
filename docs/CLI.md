# Command line

> Generated from the website pages ([guides/production/cli](https://ssraavi.github.io/siderite/guides/production/cli/)),
> followed by reference detail that is only kept here.

Install the CLI, then use it instead of typing `cargo run -- …`:

```bash
cargo install siderite-cli --features sqlite
siderite new myapp                 # or: siderite new myapp --template api
cd myapp
siderite run
```

`new` writes an API crate that depends on the crates.io release
matching the CLI's version (`siderite-web = { version = "0.2.1" }` from
CLI 0.2.1); `--path DIR` points the dependencies at a local checkout
instead. In a Cargo package, `run`, `routes`, `check`,
`dbshell`, `makemigrations` and the other migration commands invoke
`cargo run -- <command>` so `AppCli` in your binary sees the app. `build`,
`test`, `fmt`, `lint` and `clean` are `cargo build` / `test` / `fmt` /
`clippy` / `clean` in the package, with every argument after the command
passed through unchanged and the exit status forwarded
(`siderite build --release` replaces `cargo build --release -p myapp`,
`siderite lint -- -D warnings` runs Clippy). `lint` is Rust linting; it
is unrelated to the framework's `check`. A missing `rustfmt` or `clippy`
component is reported with the `rustup component add` command to run. Without a package, `migrate` / `rollback` /
`showmigrations` / `squashmigrations` run against JSON files.

| | `siderite` in a package | Standalone (no package) | `AppCli` in your binary |
|---|---|---|---|
| Needs your `App` and models | compiles them via cargo | no | yes |
| Commands | `new`, `doctor`, `verify`, `run`, `routes`, `check`, `dbshell`, `openapi export`, migrations, `build`, `test`, `fmt`, `lint`, `clean` | `migrate`, `rollback`, `showmigrations`, `squashmigrations` | `run`, `routes`, `check`, `dbshell`, migrations |

Exit codes: `0` success, `1` failure (or `check` found an error), `2` usage
error.

## Standalone binary

```bash
cargo install siderite-cli --features sqlite,postgres,mysql
siderite migrate --database-url postgres://app@localhost/app
siderite showmigrations --migrations-dir db/migrations
```

Every backend is an opt-in cargo feature of `siderite-cli`: `sqlite`,
`postgres`, `mysql` and `mongodb` (the release binaries include SQLite,
PostgreSQL and MySQL). The backend is picked by
URL scheme (`sqlite:`, `postgres://`, `mysql://`); a URL for a backend that
was not compiled in is an error. Error messages never contain the URL.
`squashmigrations` only reads and writes files, so it works without a
database URL.

## `AppCli`

```rust
use siderite_cli::{AppCli, CliSettings};
use siderite::prelude::*;

#[tokio::main]
async fn main() -> std::process::ExitCode {
    AppCli::new(build_app)
        .models(&[User::META, Post::META])
        .settings(
            CliSettings::new()
                .addr("0.0.0.0:8000")
                .database("default", "postgres://app@localhost/app"),
        )
        .migrations_dir("migrations")
        .run()
        .await
}
```

`AppCli::new` takes a factory: `check` builds the app more than once.
`CliSettings` holds the listen address and database URLs by alias. Build it
from loaded configuration with `CliSettings::from(&siderite::config::load()?)`,
which takes `server.addr` and every `databases.<alias>.url`. Its `Debug`
output lists aliases only. `AppCli::run_from(args)` takes explicit
arguments, which is handy in tests.

`run` connects every SQL alias and registers them as the app’s
`Databases`. Two hooks shape that registry:

```rust
AppCli::new(build_app)
    .configure_db(|_alias, db| db.with_signals(receivers::signals()))
    .database_router(AppRouter)
```

`configure_db` runs once per connected alias, before registration.
`database_router` installs a [DatabaseRouter](https://ssraavi.github.io/siderite/guides/data/database-routing/).

### Runtime and development commands

`AppCli`'s commands come from `siderite-cli` features. `runtime` (`run`,
`check`, `routes`) is always built; `migrate` adds `migrate`, `rollback`
and `showmigrations` and comes with every engine feature (`sqlite`,
`postgres`, `mysql`, `mongodb`), so an app without a database leaves the
migration runner out; `dev` adds `makemigrations`, `squashmigrations`,
`inspectmigrations`, `openapi export`, `dbshell` and `seed`; `ai` adds the
`ai` commands. A project from `siderite new` depends on `siderite-cli`
with `default-features = false, features = ["runtime", ENGINE]` and
declares `dev = ["siderite-cli/dev", "siderite-cli/ai"]`. The `siderite`
tool passes `--features dev` to the `cargo run` it starts when the package
declares that feature, so the commands just work; `siderite build
--release` leaves it off, and the deployed binary carries only the
runtime commands. Without `dev`, `check` skips the model-versus-migration
comparison (`migrations.W001`) and the schema rendering checks; without
`migrate` it skips the migration graph too.

## Commands

| Command | What it does |
|---|---|
| `run [--addr ADDR]` | Connects every configured SQL database, registers each under its alias, and serves the app. Redis and MongoDB aliases are skipped: register those yourself in the factory |
| `routes [--json]` | Prints `METHOD PATH operation_id` for every route, mounts included |
| `check [--json]` | Validates configuration, models, migrations, routes, and the backend. Exits `1` when an error is found. Run through the `siderite` tool, it first warns (`features.W001`, on stderr) when the code uses a `siderite-web` feature that `Cargo.toml` leaves off |
| `dbshell` | Starts the database’s native client |
| `openapi export [--output PATH] [--force]` | Writes the OpenAPI 3.1 document to stdout or `PATH`; no database, server or migration |
| `makemigrations [--name SLUG] [--empty] [--dry-run]` | Diffs compiled models against the graph and writes a JSON migration. Never connects to a database |
| `migrate [TARGET] [--dry-run]` | Applies migrations |
| `rollback [--steps N \| TARGET] [--dry-run]` | Unapplies migrations |
| `showmigrations [--json]` | `[X]` applied / `[ ]` pending |
| `inspectmigrations` | Read-only report of interrupted migrations |
| `squashmigrations FROM TO [--name SLUG]` | Collapses a range. Never connects to a database |
| `sql prepare [--check]` | Refreshes (or checks in CI) the `.siderite/` offline cache for `query!` macros |

See [Migrations](https://ssraavi.github.io/siderite/guides/data/migrations/) for the file format and
reversibility.

### Global flags

| Flag | Meaning |
|---|---|
| `--database ALIAS` | Alias used by `migrate`, `rollback`, `showmigrations`, and `dbshell` (default `default`) |
| `--database-url URL` | Database URL, overriding the settings |
| `--migrations-dir DIR` | Directory of JSON migrations (default `migrations`) |
| `--addr ADDR` | Listen address for `run` |
| `--json` | One JSON report on stdout (`check`, `routes`; see below) |
| `--help`, `-h` | Help |

Flags may appear anywhere and take `--flag value` or `--flag=value`.

### Choosing the application

`run`, `routes`, `check`, `dbshell`, the migration commands, `build` and `test` act on one application package. The project flags below are accepted **before the command** only; everything after the command (or after `--`) is forwarded unchanged, so `siderite run -p 9` still hands `-p 9` to your binary.

| Flag | Meaning |
|---|---|
| `--manifest-path PATH` | Use the workspace or package of this `Cargo.toml` (or of the directory holding one). |
| `--package NAME`, `-p NAME` | Use this workspace member. |
| `--bin NAME` | Run (or, for `build` / `test`, restrict to) this binary of the package. |

A plain package (the nearest `Cargo.toml` with a `[package]`, no `[[bin]]`, `autobins`, `default-run` or `src/bin/`) is used directly, exactly as before, without running `cargo metadata`. Project flags, virtual workspace roots and packages with several binaries select through `cargo metadata --no-deps` (so `cargo` must be on `PATH`; otherwise the command fails with exit `1` and says so). Without project flags, when no package manifest is found above the current directory and `cargo metadata` fails (a broken or unreadable workspace, no `cargo`), commands such as `siderite migrate --database-url ...` still run in standalone mode. Only normal dependencies on `siderite-web` make a package an application (dev and build dependencies do not). Project flags before `new` are a usage error, and `-p=NAME` / `--bin=NAME` forms are accepted.

Selection is deterministic:

1. `--package` and `--manifest-path` win. A manifest of a virtual workspace falls through to rule 3.
2. Otherwise the package nearest to the current directory (a nested package beats the package around it).
3. Otherwise, from a virtual workspace root or other directory outside every package, the single member that depends on `siderite-web` and has a binary. Several candidates is a usage error (exit `2`) that lists them and names `--package`; none keeps the usual "needs an application" error.

In the chosen package, `--bin` wins, then `default-run`, then the only binary. Several binaries with neither is a usage error listing them; `build` and `test` do not need a choice. Paths are passed to cargo as separate arguments, so directories with spaces work.

```bash
siderite -p api run                      # from a virtual workspace root
siderite --manifest-path "my app/Cargo.toml" routes
siderite --bin serve check
```

### Precedence

**Listen address** (`run`): `--addr`, then the `ADDR` environment
variable, then `CliSettings::addr`, then `127.0.0.1:8000`. Empty values
count as unset.

**Database** (`migrate`, `rollback`, `showmigrations`, `dbshell`):
`--database-url`, then the URL configured for the selected alias, then,
for the `default` alias only, `DATABASE_URL`. With none of those, the
command fails with a “no database” error naming the alias.

## Development loop

```bash
siderite dev                       # build, run, r+Enter rebuilds
siderite dev -- --addr 0.0.0.0:8000
```

`dev` builds the app, runs it, and rebuilds when a file the binary was
compiled from changes (taken from cargo's dep-info, so path dependencies
and `include_str!` files count), or `Cargo.toml`, `Cargo.lock`,
`siderite.toml` or `migrations/`. Files the app writes at run time never
trigger a rebuild, and editing a migration never applies it. A failed
build keeps the previous version serving; a successful one stops the old process (SIGTERM, then SIGKILL
after `--grace-ms`, default 5 s, including anything it started) and waits
for its port to be free before starting the new one. Ctrl-C cancels a
build and stops the app. This restarts the process; it is not hot reload.

## Generators

```bash
siderite generate route items             # src/routes/items.rs
siderite generate route items --dry-run   # show it only
siderite generate model book title:String 'pages:i32?' --table books
siderite generate model edition 'book:ForeignKey<book>' \
  'status:Enum<Draft,Published>?=Draft' 'title:String=Untitled edition' price:f64=9.95
siderite generate resource book title:String --table books
siderite generate test resource book title:String --table books
```

A generated route module has one documented handler (`GET /items`,
operation ID `items_index`), its response type and a `routes()` function.
siderite never edits your existing code; it prints the two lines that
register the module. A generated model has an `id` primary key and
accepts scalar fields (`i32`, `i64`, `f64`, `bool`, or `String`), relations
(`ForeignKey<Target>` and `OneToOne<Target>`), and text-backed Rust enums
(`Enum<First,Second>`). Append `?` for a nullable field. A relation target can be
a snake_case sibling module such as `book` or an explicit type path such as
`crate::models::book::Book`. Append `=DEFAULT` to set a database default on a
scalar or enum field. Use an integer, finite `f64` (decimal or scientific
notation), boolean, literal string, or declared enum variant according to the
field type. Register the model and its relation
targets with `AppCli::models`, then run `makemigrations`.

`generate resource` uses scalar fields with optional `?` and adds a paged list (ordered by `id`, at most 100 per
page, always two queries), create, get, replace (`PUT`), partial update
(`PATCH`: absent fields stay, `null` clears nullable ones) and delete
handlers with validated bodies, 404s for missing rows and an `id` that
never changes; they have no authentication until you add it.
Existing files are never overwritten.

`generate test route NAME` and `generate test resource NAME ...` (the
same arguments as the generator) write `tests/NAME.rs` with
`siderite-testkit`: status codes, content type, the documented operation,
a create-then-fetch round trip, and failure cases (a `405`, rejected
bodies, a `404`). A resource test creates a throwaway in-memory SQLite
database from the model, so your configured databases are never used.

### CI workflow

```bash
siderite generate ci --dry-run   # .github/workflows/siderite.yml
siderite generate ci
```

A GitHub Actions workflow that runs `siderite verify` on every push and
pull request and keeps the JSON report as an artifact. A separate `live`
job runs `siderite verify --live` only by hand or on `main`, with
PostgreSQL or MySQL service containers when the CLI is built with those
features. The Rust version is pinned (toolchain file, `rust-version`, or
the `rustc` you use now) and the CLI is installed exactly as
`Cargo.lock` pins it. The workflow holds no secrets. An existing workflow
is never overwritten; `--update` replaces only one this command wrote.

## Dependencies

```bash
siderite add serde --features derive   # cargo add for the app package
siderite add --preset postgres         # enable PostgreSQL support
siderite add --preset mysql --dry-run  # show the change only
siderite remove serde
```

Cargo makes every manifest edit, so `workspace = true` and path or git
sources stay as they are. A preset only adds a feature to the existing
`siderite-cli` dependency. `remove --preset` changes nothing and tells you
which feature to delete by hand, so features you added yourself survive.

## Setup

```bash
siderite setup             # report only
siderite setup --install   # also run the rustup steps it suggests
```

Checks rustup, `rustc` (against siderite's minimum Rust version),
`cargo`, `rustfmt`, `clippy` and a C linker, and prints the exact command
to fix each gap for your operating system. `--install` runs only rustup
commands (toolchain and components) and never edits shell profiles or
installs system packages.

## Shell completions

```bash
siderite completions bash > ~/.local/share/bash-completion/completions/siderite
siderite completions fish > ~/.config/fish/completions/siderite.fish
siderite completions zsh > "${fpath[1]}/_siderite"
```

Generated from the same command list as the help, so they never drift.
Your shell profile is never edited.

## Local services

```bash
siderite services up            # PostgreSQL in a container, ready to use
export "$(siderite services env)"   # DATABASE_URL for this shell
siderite services down          # stop it; the data stays
siderite services destroy postgres --yes   # delete container and data
```

Optional, and only with a container runtime you installed: Docker or
Podman on `PATH`, or the program named by `SIDERITE_CONTAINER_RUNTIME`.
Each project gets its own container and data volume, named after the
package directory and a random id. The port is published on `127.0.0.1`
only, and the password is generated; both are kept in `.siderite/local/`,
which git ignores. `up` waits until the database accepts connections
(`--timeout`, default 60 s). Reports never show the password;
`services env` prints it, because that is what it is for.

## Doctor

```bash
siderite doctor          # or: siderite doctor --json
```

Checks, without building the app or touching a database: `rustc` and
`cargo` are present and at least the Rust version siderite and your
package need; `rustfmt` and `clippy` are installed; `siderite.toml` and
`SIDERITE_*` variables load; each database alias uses a supported scheme
that this `siderite` binary was built for; and whether the listen address
is free (advisory). Missing `psql`/`mysql`/`sqlite3` clients are reported
for information only. Every warning or error comes with a fix hint; the
exit code is `1` when a check fails.

`siderite doctor --live [--database ALIAS]... [--timeout-ms N]` also
connects to the configured databases (all of them, or the ones named),
read-only, and reads each one's migration status: at most four at a
time, each within the timeout (default 5 s). Only the requested aliases
can fail, errors never show URLs, SQLite files are opened read-only and
never created, and Redis/MongoDB aliases are not probed.

## Verify

```bash
siderite verify          # fmt, lint, build, test and check
siderite verify --live   # also the ignored (live-service) tests
```

One report for the whole local verification: each step's status, time
and, on failure, the redacted end of its output. A failed build skips the
tests and the framework check; files are never reformatted and migrations
are never applied. `--json` writes one `verify` envelope; compiler errors
and Clippy findings appear there with their codes, file spans and rendered
explanations.

## Configuration

```bash
siderite config show             # every value and its source, redacted
siderite config validate --json  # load it and check database URLs
```

Both read what `siderite_config::load` reads from the package
directory: `siderite.toml`, `SIDERITE_*` variables and the `DATABASE_URL`
and `ADDR` aliases. `show` prints each resolved key with the source that
won: a default, the file, the variable's name or an override. Secrets are
always redacted (`--redacted` only says so): secret keys show `***`, URLs
lose their passwords. `validate` exits `1` when the settings do not load
(`config.E004`) or a database URL is unusable (`config.E002`,
`config.E003`).

## Docs search

```bash
siderite docs search queryset filter
siderite docs search transaction --json --limit 3
```

Searches the documentation of the installed CLI's version without a
network connection. Results name the source file and line, link to it at
the release tag and list the Cargo features the section mentions. If your
project's `Cargo.lock` uses another siderite version, a warning says so.

## Explain

```bash
siderite explain models.E003     # cause, fix, verification command
siderite explain E0308           # points to rustc --explain
siderite explain --list          # every siderite code
```

Every diagnostic code siderite reports has an entry: why it appears, the
smallest correction and the command that shows it is fixed, for this
version. Compiler codes and Clippy lints point to their official pages
instead of a siderite explanation; an unknown code exits `1`.

## AI context

```bash
siderite ai dump-context            # Markdown
siderite ai dump-context --json     # versioned JSON envelope
siderite ai dump-context --live     # also read migration status
```

`siderite ai init` writes `.siderite/context.md` for AI assistants:
commands, conventions, this project's models and routes, and examples
compiled against your siderite version. Rerun it after changes (`--check`
tells CI when it is stale). Only the block between its markers is
generated; your notes around it are kept, and a hand-edited block is
left alone unless you pass `--force`. `--link AGENTS.md` (or any
instruction file, relative to the repository root) adds a short block
there pointing at the context file; nothing else in that file changes,
reruns are idempotent, and a file with broken or repeated blocks stops
with `ai.E002`.

`ai dump-context` describes the app from its compiled metadata: framework
version, database aliases and backend kinds (never URLs), models and
their fields, documented routes, and migration status (`unknown` unless
`--live`). Output is bounded (`--max-bytes`), says what was cut, and is
redacted. It names the binary and its build time so stale context can be
recognised.

For one task, `siderite ai context --task "add a tag filter to posts"`
picks the matching models and routes, the relevant documentation and
examples for your siderite version, and any files you name with
`--include`, within a byte budget (`--budget`, default 32768). It says
what it left out and what it could not know. Included files must be in
the app package; git-ignored and secret-looking files are skipped.

Before handing work back, `siderite ai validate` runs the same steps as
`siderite verify` and lists each failure with its file and line, the fix
`siderite explain` gives for its code, a documentation link and the
command that reproduces it. It changes nothing, and a clean report only
means these checks passed: application logic still needs its own tests.

## JSON output

`check`, `docs search`, `doctor`, `explain`, `routes`, `showmigrations` and `verify` accept `--json`, before or after the command
(`siderite --json routes`, `siderite check --json`). Stdout then carries
exactly one JSON value and a newline, a versioned envelope described by
[`docs/schemas/cli-report-v1.json`](https://github.com/ssraavi/siderite/blob/master/docs/schemas/cli-report-v1.json):

```json
{"schema_version":1,"command":"routes","ok":true,"data":{"routes":[]},"diagnostics":[]}
```

- Exit codes keep their meaning: `0` success, `1` failure (`check` found an
  error, `ok: false`), `2` usage error.
- Every failure is an envelope too, with `data: null`, `ok: false` and one
  diagnostic: `cli.E001` usage error, `cli.E002` the command failed,
  `cli.E003` the application exited without a report (build failure,
  crash, or a `siderite-cli` that predates `--json`).
- Through `siderite`, cargo's build output and anything the app factory
  prints go to stderr: the app writes its report to a private file
  (`SIDERITE_REPORT_PATH`), never to the shared stdout.
- `--json` with any other command, with `--help`, or without a command is
  a usage error. `routes` lists documented routes only (hidden endpoints
  are omitted).
- `showmigrations --json` reports the selected alias, where its URL came
  from (never the URL), and each migration's `id` and `applied` flag in
  the text order. It is a read-only live query bounded to 30 seconds; a
  missing database or unreadable history is a failure, never an empty
  list.

## OpenAPI export

```bash
siderite openapi export > openapi.json
siderite openapi export --output openapi.json --force
```

The document is the one `/openapi.json` serves (`App::openapi()`),
pretty-printed and deterministic, and export works with the HTTP docs
disabled. Only the app factory runs, so keep it free of side effects. A
relative `--output` is resolved against your current directory; the file
is written atomically and an existing file is replaced only with `--force`.

## Release packages

```toml
# Cargo.toml
[package.metadata.siderite.package]
assets = ["static"]        # migrations/ is included when it exists
```

```bash
siderite build                  # once, to create Cargo.lock; commit it
siderite package --release      # target/siderite-package/NAME-VERSION-HOST
```

The package is a directory with the release binary (`bin/NAME`), the
declared assets, the migrations, `manifest.json` (versions, target,
`rustc`, every file's size and SHA-256, the shared libraries the binary
needs) and `SHA256SUMS` for `sha256sum -c`. The build uses
`--locked`, so it uses exactly the versions in `Cargo.lock`. `.env*`
files, databases, keys, `.git*`, `target` and `.siderite` are always left
out, and a declared file that holds a credential stops packaging. The
binary is run once with an empty `PATH` to show it works without Cargo.
Nothing is deployed and no migration is applied.

## Upgrades

```bash
siderite upgrade --to 0.2.0 --dry-run
```

A preview only; nothing is written. For each siderite dependency it shows
the manifest to edit and the change: a registry version, a git tag
`v0.2.0`, or, for a path dependency, a note to check out that version
there yourself. Inherited `workspace = true` dependencies are edited in
the workspace root. It says what semver allows and lists the changed,
removed, deprecated and security notes this CLI carries for the target;
without notes, compatibility is reported as unknown. It ends with the
commands that verify the upgrade, including an OpenAPI comparison.

## MCP server

```bash
cargo install siderite-cli --features mcp
siderite mcp      # Model Context Protocol on stdin/stdout
```

An optional, read-only Model Context Protocol server for editors and
assistants, built on the official Rust SDK. It offers tools only, never
writes files or runs commands, and has no network listener. Messages are
limited to 1 MiB, each call to 30 seconds and a 256 KiB result, cancelled
calls stop, and closing stdin ends it. Stdout carries protocol messages
only. Its tools search this version's docs, explain diagnostic codes and
list the commands, with the same results as `docs search --json`,
`explain --json` and `commands --json`.

`siderite mcp --app` also offers the selected application's summary,
documented routes, models and OpenAPI document. The app is built and run
only when one of these tools is first called; answers are cached until
the project's files change and say whether they are `cached`, `rebuilt`
or `stale`. It adds `project_check` (framework checks, not lint), and
`--live --database ALIAS` adds read-only migration status for the named
aliases only. Migrations are never applied through MCP.

## Comparing OpenAPI documents

```bash
siderite openapi export --output openapi.json   # on the old version
siderite openapi diff openapi.json new.json     # exit 1 on breaking
```

`openapi diff BASE CURRENT` reads two local JSON documents and lists what
changed for existing clients. Changes are breaking (removed operations,
newly required inputs, narrower request schemas, response properties that
disappear), unknown (things it does not compare) or additive. Each change
names its JSON pointer in either document. Only `#/` references are
followed; nothing is fetched. Unknown counts as incompatible, so the exit
status is `1` for breaking or unknown changes, which suits a CI check.

## `check`

`check` runs without starting a server or opening a database. Each issue
prints as `error: [models.E003] message` or `warning: [id] message`.
Messages never contain database URLs.

| Id | Level | Meaning |
|---|---|---|
| `config.E001` | error | models are registered but no `default` database is configured |
| `config.E002` | error | a database URL has no scheme or does not parse |
| `config.E003` | error | a database URL uses an unsupported scheme |
| `models.E001` | error | two models use the same table |
| `models.E002` | error | a model name is registered more than once |
| `models.E003` | error | a model has no primary key |
| `models.E004` | error | a foreign key points to a model that is not registered |
| `models.E005` | error | a many-to-many relation (or its through model) targets an unregistered model |
| `models.E006` | error | two fields map to the same column |
| `models.E007` | error | a model has more than one primary-key field |
| `migrations.E001` | error | the migration files cannot be loaded |
| `migrations.E002` | error | the migration dependency graph is invalid |
| `migrations.E003` | error | the migrations do not replay cleanly |
| `migrations.W001` | warning | model changes are not recorded in any migration; run `makemigrations` |
| `openapi.E001` | error | the OpenAPI document cannot be generated |
| `routes.E001` | error | the app cannot be built into a router |
| `backend.E001` | error | the `default` database is Redis, which cannot hold models |
| `backend.E002` | error | a model needs joins the `default` backend does not support |
| `backend.E003` | error | the schema cannot be created on the `default` backend |
| `backend.W001` | warning | the backend has no schema migrations; `migrate` will refuse to run |

Migration checks are skipped when no migrations directory is passed to
`siderite_cli::check`; `AppCli` always passes its own.

## Seed datasets

```rust
AppCli::new(build_app)
    .seed("demo", "A user with two posts", |s| async move {
        // s.db is the selected database, inside one transaction
        demo_data(&s.db).await?;
        Ok(())
    })
```

```bash
siderite seed --list
siderite seed --dataset demo                # the `default` database
siderite --database analytics seed --dataset demo
```

A dataset runs only when you name it: never on startup, after
migrations or by default. The report says which dataset went into which
database alias, with the URL's password removed. The whole dataset runs in
one transaction (SQLite, PostgreSQL and MySQL), so a failure
(`seed.E001`) leaves nothing behind. Seeding never deletes or resets
data, never reads SQL files, and is not a migration: nothing is recorded
and there is nothing to roll back. Write datasets so a second run is
harmless, for example by looking rows up before inserting them.

## `dbshell`

`dbshell` starts `sqlite3`, `psql`, or `mysql` on the selected database and
returns the client’s exit code. Passwords never appear on the command line
or in output: `psql` receives `PGPASSWORD` and `mysql` receives `MYSQL_PWD`
in its environment. A userinfo password and a PostgreSQL `?password=` query
parameter both move into `PGPASSWORD` and are stripped from the URL passed
to `psql`. A URL that carries `sslpassword` is refused. For MySQL only
host, port, user, and database are forwarded. An in-memory SQLite URL, an
unknown scheme, or a client that is not on `PATH` is an error. MongoDB and
Redis are not supported.

## See also

- [Checked SQL](https://ssraavi.github.io/siderite/guides/data/sql-macros/) — `siderite sql prepare [--check]`
- [Migrations](https://ssraavi.github.io/siderite/guides/data/migrations/)
- [Configuration](https://ssraavi.github.io/siderite/guides/production/config/)
- [Signals](https://ssraavi.github.io/siderite/guides/data/signals/)

## Further detail

### `AppCli`

```rust
use siderite_cli::{AppCli, CliSettings};
use siderite::prelude::*;

#[tokio::main]
async fn main() -> std::process::ExitCode {
    AppCli::new(build_app)                       // a factory: check builds the app more than once
        .models(&[User::META, Post::META])
        .settings(
            CliSettings::new()
                .addr("0.0.0.0:8000")
                .database("default", "postgres://app@localhost/app"),
        )
        .migrations_dir("migrations")
        .run()
        .await
}
```

`CliSettings` is a thin adapter holding the listen address and the database URLs by alias. Build it from loaded configuration with `CliSettings::from(&siderite::config::load()?)`, which takes `server.addr` and every `databases.<alias>.url`, or set the fields by hand. Its `Debug` output lists aliases only, because URLs can contain passwords. `AppCli::run_from(args)` takes explicit arguments, which is handy in tests.

`run` connects every SQL alias and registers them as the app's `Databases`. Two hooks shape that registry:

```rust
AppCli::new(build_app)
    // Runs once per connected alias, before registration.
    .configure_db(|_alias, db| db.with_signals(receivers::signals()))
    // Routes models to aliases (see DATABASE_ROUTING.md).
    .database_router(AppRouter)
```

### Commands

| Command | What it does |
|---|---|
| `run [--addr ADDR]` | Connects every configured SQL database, registers each under its alias (`App::database`), and serves the app. Aliases whose URL is Redis or MongoDB are skipped: register those yourself in the factory. |
| `routes [--json]` | Prints `METHOD PATH operation_id` for every route, mounts included. |
| `check [--json]` | Validates configuration, models, migrations, routes and the backend (see below). Exits `1` when an error is found. |
| `dbshell` | Starts the database's native client. Replaces Django-style `shell`. |
| `openapi export [--output PATH] [--force]` | Writes the app's OpenAPI 3.1 document (pretty JSON, the same `App::openapi()` that serves `/openapi.json`) to stdout or `PATH`. Builds the app from the factory only: no database connection, server or migration; works with the HTTP docs disabled. |
| `makemigrations [--name SLUG] [--empty] [--dry-run]` | Diffs compiled models against the migration graph and writes a JSON migration. Never connects to a database. |
| `migrate [TARGET] [--dry-run]` | Applies migrations. |
| `rollback [--steps N \| TARGET] [--dry-run]` | Unapplies migrations. |
| `showmigrations [--json]` | `[X]` applied / `[ ]` pending. With `--json`, the same rows as a report (see below). |
| `squashmigrations FROM TO [--name SLUG]` | Collapses a range. Never connects to a database. |

See [MIGRATIONS.md](MIGRATIONS.md) for the migration commands in detail.

### Output contract

Commands build typed reports first (`siderite_cli::report::build`, pure functions that open no database connection) and render them second (`report::text`, `report::json`); renderers never parse each other's output. The text output of `check` and `routes` is unchanged and covered by golden tests.

Structured reports share one additive envelope, described by [`docs/schemas/cli-report-v1.json`](schemas/cli-report-v1.json) (JSON Schema draft 2020-12):

```json
{"schema_version":1,"command":"routes","ok":true,"data":{"routes":[]},"diagnostics":[]}
```

- `schema_version` changes only for breaking changes; new fields are additive, so consumers ignore unknown properties.
- `ok` is `false` when any diagnostic has severity `error`. A diagnostic has `code` (the stable `check` ids below), `severity` (`info`, `warning`, `error`), `message` and optional `location` and `hint`. Codes match `^[a-z][a-z0-9_]*\.[EWI][0-9]{3}$`; `info` is reserved and never makes a report fail. Free text is redacted when the diagnostic is built and again when it is rendered: URL passwords (the userinfo ends at the last `@`, so unencoded `/ ? # @`, spaces and quotes are covered), every URL of a comma-separated list, and secret-looking `key=value` pairs anywhere (query parameters, libpq DSNs, `;Pwd=`, `sig=`) become `***`.
- Reports are sorted deterministically: routes by path then method, models by name then table, fields by name then column, tags alphabetically. `routes` lists documented routes (from OpenAPI; hidden endpoints are omitted), not a complete runtime inventory.
- Exit codes: `0` success, `1` failure (including a `check` that finds an error), `2` usage error.
- JSON mode (`--json`, accepted before or after `check`, `doctor`, `routes` and `showmigrations`) writes exactly one JSON value and a newline to stdout; logs and diagnostics go to stderr. The OpenAPI export is the raw OpenAPI document, not enveloped.
- In JSON mode every failure is an envelope as well, with `ok: false`, `data: null` and one diagnostic:

  | Code | Exit | Meaning |
  |---|---|---|
  | `cli.E001` | `2` | usage error (unknown command or flag, `--json` with a command other than `check` / `routes`, with `--help` or without a command) |
  | `cli.E002` | `1` | the command failed before producing its report (for example the OpenAPI document cannot be generated) |
  | `cli.E003` | `1` (`2` if the app exited `2`) | the application exited without a valid report: a build failure, a crash, or a `siderite-cli` that predates `--json` |

- `siderite` runs the application with `SIDERITE_REPORT_PATH` set to a private, freshly created file and sends the child's stdout to stderr. The application writes its report to that file, so cargo output and anything the app factory prints can never corrupt stdout. An application binary run directly writes the report to its own stdout; keep the factory silent in that case.

### Command contract

Every command is declared once in `siderite_cli::commands::COMMANDS`: its name, usage, summary, where it runs (`tool`: the `siderite` binary; `app`: your binary through `cargo run`; `app_or_standalone`: your binary, or JSON migration files without a package; `cargo`: a Cargo subcommand with arguments forwarded unchanged), what it needs (`nothing`, `package`, `app`), what it may change (`project_files`, `output_file`, `database`, `build_artifacts`, `runs_code`, `toolchain`, `containers`; empty means read-only), whether it touches live services (`never`, `opt_in`, `always`) and its output formats (`text`, `json`, `markdown`, `document`, `mcp`). Dispatch, both help texts and `--json` validation read this table.

`siderite commands` prints it as a table; `siderite commands --json` writes a `commands` envelope (`data.version` 1, `data.siderite`, `data.commands`) for AI clients and scripts, described by the report schema.

### Shell completions

`siderite completions bash|zsh|fish` prints a completion script built from the command contract: commands, subcommands (`openapi export`, `ai init`) and each command's flags as declared in its usage, plus the global flags. Nothing is installed and no shell profile is edited; load it yourself, for example:

```bash
siderite completions bash > ~/.local/share/bash-completion/completions/siderite
siderite completions zsh > "${fpath[1]}/_siderite"     # then restart zsh
siderite completions fish > ~/.config/fish/completions/siderite.fish
```

The scripts are tested by running them in bash, zsh and fish.

### `generate`

`siderite generate KIND NAME [--dry-run]` writes new source files into the selected package through the same write plan as `new`: a file is only created (rerunning with identical output reports it unchanged; a file you changed is a conflict, never overwritten), paths cannot escape the package, and `--dry-run` shows the exact files. Generated code is compiled and exercised in siderite's own tests, so it matches the public API of the version that writes it. siderite never edits existing code: it prints the lines to add.

- `generate route NAME [--path /URL]` writes `src/routes/NAME.rs`: a documented `GET` handler at `/NAME` (or `--path`, a literal path; add parameters by hand) with the explicit operation ID `NAME_index` and tag `NAME`, a documented response type (`NameInfo`, deriving `Serialize` and `Schema`) and `pub fn routes() -> Vec<Route>`. `NAME` is a snake_case identifier and not a keyword. Registering it takes two lines, which the command prints: declare the module (`pub mod routes { pub mod NAME; }` in `src/lib.rs`, or `pub mod NAME;` in an existing `src/routes.rs` or `src/routes/mod.rs`) and add `.routes(routes::NAME::routes())` to the app. `siderite check` then reports any duplicate operation ID.
- `generate model NAME [FIELD:TYPE[?][=DEFAULT]]... [--table TABLE]` writes `src/models/NAME.rs` with an auto-assigned `i64` primary key `id` and ordering by `id`. The table defaults to `NAME`. Declare the module and add its model metadata to `AppCli::models` as printed, then run `makemigrations`.
  - The scalar types are `i32`, `i64`, `f64`, `bool`, and `String`. Append `?` to any field type to make it nullable.
  - `ForeignKey<book>` and `OneToOne<book>` refer to `super::book::Book`. You can also specify an explicit path such as `ForeignKey<crate::models::book::Book>`. Relations create a `FIELD_id` column and use the ORM's default cascade policy. Register the target model with `AppCli::models` as well.
  - `Enum<Draft,Published>` declares a Rust enum named after the model and field, such as `EditionStatus`. The database stores the variant names as text.
  - `=DEFAULT` creates a server-side default through `#[field(db_default = ...)]`. Use an integer for `i32` or `i64`, a finite number for `f64`, `true` or `false` for booleans, literal text for strings, or a declared variant for enums. Floating-point defaults accept decimals and scientific notation, such as `price:f64=9.95` and `rate:f64=-1.25e-3`. Quote the entire field argument for shell-sensitive text or angle brackets.
  - Try `siderite generate model edition 'book:ForeignKey<book>' 'status:Enum<Draft,Published>?=Draft' 'title:String=Untitled edition' copies:i32=1 price:f64=9.95 --dry-run`.
- `generate resource NAME [FIELD:TYPE[?]]... [--table TABLE]` takes scalar fields with optional `?` and writes the same model file as `generate model` (an identical existing file is left unchanged) and `src/routes/NAME.rs` with `NewName` (the creation and replacement body: required `String` fields must not be empty, nullable fields may be omitted), `NamePatch` (every field a `Change<T>`), `NameOut` (the response) and six handlers:
  - `GET /TABLE?page=N&per_page=M`: one `Page<NameOut>` (`items`, `total`, `page`, `per_page`, `total_pages`) ordered by `id`, so pages are stable; `per_page` is 1 to 100 (default 20) and anything else is `422`. It always runs two statements, a count and one fetch, whatever the page size, and never one query per row. Rows written between the two statements can make `total` disagree with the items (see Pagination in ROUTING.md).
  - `POST /TABLE`: stores the row; `201` with it.
  - `GET /TABLE/{id}`: `200`, or `404` when there is no such row.
  - `PUT /TABLE/{id}`: replaces every field (the `NewName` rules apply); `200` with the row, `404` when missing.
  - `PATCH /TABLE/{id}`: changes only the fields present in the body; an absent field keeps its value, `null` clears a nullable field and is `422` for any other; `200` with the row, `404` when missing.
  - `DELETE /TABLE/{id}`: `204`, or `404` when missing.

  The primary key never changes: bodies reject unknown fields with `422`, so `id` (or any misspelled or hostile field name) in a body changes nothing. Bodies that fail validation or do not match the field types are `422` before the handler runs. Reads use the router's read database and writes its write database (`State<Databases>`, registered by `AppCli`). Updates read and then save the row, so with concurrent writers to one row the last write wins. Operation IDs are `list_NAME`, `create_NAME`, `get_NAME`, `replace_NAME`, `update_NAME` and `delete_NAME`. The handlers are unauthenticated examples, and no migration is run: register the model and routes as printed, then run `makemigrations` and `migrate`. The output is tested against SQLite for every operation (the list's two-statement budget is counted per request), partial updates, `null` handling, unknown and hostile field names, `404`s and each `422` case.

- `generate test route NAME [--path /URL]` and `generate test resource NAME [FIELD:TYPE[?]]... [--table TABLE]` write `tests/NAME.rs`, an integration test through `siderite-testkit` that calls `CRATE::app()` (the package name with `-` as `_`). The tests check what clients rely on instead of restating the handler. A route test checks `GET` for `200`, `application/json` and a string `message`, checks that another method is `405`, and checks the documented operation ID. A resource test does a create (`201`) and then a fetch (`200`) that returns the same row, followed by a list whose `total` is `1`. It also checks failure cases: a body with an `id` and a body missing a required field are each `422`, an unknown id is `404`, and rejected requests store nothing. Database fixtures stay opt-in and disposable: a resource test creates its own in-memory SQLite database from the model's metadata (`TestDatabase::sqlite_memory().with_models(..)`) and registers it as `default` for that client only; route tests use no database. The command prints what the test expects: the module registered in `app()` in `src/lib.rs` and, when `Cargo.toml` lacks them, the `siderite-testkit` and `serde_json` dev-dependencies. The output is compiled and run in siderite's own tests.

- `generate ci [--update] [--dry-run]` writes `.github/workflows/siderite.yml` at the repository root (the nearest directory with `.git`, else the package). Its `verify` job runs `siderite verify --json | tee verify.json` on pushes to `main`, pull requests and manual runs, and uploads the report as the `verify` artifact even when verification fails. Its `live` job runs only on manual runs and on `main`, after `verify`, with `siderite verify --live --json` (artifact `verify-live`). It gets service containers for the backends the CLI is built with: PostgreSQL 17 with trust authentication (`DATABASE_URL=postgres://postgres@localhost:5432/app`) and MySQL 8.4 with an empty root password (`MYSQL_URL`). The workflow therefore holds no secrets and no `secrets.` references. The toolchain is pinned from `rust-toolchain.toml` / `rust-toolchain`, else the package's `rust-version`, else the `rustc` in use when generating. The CLI is installed with `cargo install --locked` from exactly what `Cargo.lock` pins: the git commit, the registry version, or a path inside the repository (a path outside it, or no lock entry, is an error). A package below the repository root gets `working-directory`. An existing workflow is never overwritten; `--update` replaces the file only when it starts with the generator's marker line (a hand-written workflow is a conflict), and `--update --dry-run` shows the diff first.

### `add` and `remove`

`siderite add CRATE... [cargo add options]` and `siderite remove CRATE... [cargo remove options]` run `cargo add` / `cargo remove --package NAME` for the selected app package (`--manifest-path` and `--package` choose it as for other commands), so Cargo makes every manifest edit: workspace inheritance (`workspace = true`), path and git sources and formatting are kept as Cargo keeps them (Cargo may rewrite a path dependency relative to the manifest). The command is printed before it runs, and Cargo's exit code is returned.

`siderite add --preset postgres` (or `mysql`) enables that backend for the app: it runs `cargo add --package NAME siderite-cli --features postgres`, which only adds the feature to the existing `siderite-cli` dependency and keeps its source. A preset needs `siderite-cli` to be a dependency already (it is in projects from `siderite new`), so it never picks a new source. `--dry-run` shows Cargo's exact change without writing it. Presets and crate names do not mix in one call. Several presets run one Cargo command each; a failure stops the rest and lists what was already applied, since nothing is rolled back. `remove --preset NAME` writes nothing: Cargo cannot remove one feature, and removing the dependency would drop features and settings the preset did not add, so it names the line to edit instead. Redis and MongoDB have no presets: they are set up in the app, not through `siderite-cli` features.

### `new`

`siderite new NAME [--database sqlite|postgres|mysql|none] [--template default|api] [--path DIR] [--dry-run]` writes an API crate in `NAME/`, which must not exist or be empty. Its `Cargo.toml` turns off the defaults of `siderite-web` and `siderite-cli` and lists what the project uses: `http2` and `openapi`, plus `orm` and the engine (which brings the migration commands) unless `--database none`, which also leaves out `migrations/` and the `[databases]` settings. Add other features (`ws`, `forms`, ...) as the app needs them; see the Feature flags reference. `--dry-run` prints every file it would create with its full contents (as a diff from nothing) and writes nothing.

Templates:

- `default`: one route, the CLI entry point, settings and an empty `migrations/` (the original layout).
- `api`: a validated `POST /greetings` endpoint with documented request and response types, a liveness route (`/livez`), integration tests in `tests/api.rs` (success, 422 cases, liveness, OpenAPI) with `siderite-testkit`, a commented `siderite.toml` and a README with the development workflow (`dev`, `verify`, `test`, generators, migrations, presets).

Every template also writes `.siderite/template.toml`, recording the template's name, its version and the siderite version that wrote it, for upgrade previews. Generated Rust is formatted with `rustfmt` when it is installed, and a test (run with the slow suite) generates each template and requires `siderite verify` to pass on it.

Commands that write source files share one write plan: paths are relative with no `..`, may not pass through a symbolic link, may not collide with each other, and an existing file is never overwritten (identical contents are left alone; different contents are a conflict that stops the whole plan before anything is written). Each file is written atomically. Package names must start with a lowercase letter, use only lowercase letters, digits, `-` and `_`, and not be a Rust keyword.

### `dev`

`siderite dev [--grace-ms N] [-- ARGS]` builds the app and runs its binary with `run ARGS`, supervised, and rebuilds when its inputs change. It restarts processes; it is not in-process hot reload.

- Inputs are the files the binary was compiled from, read from cargo's dep-info file next to the executable (every local source file, path dependencies and `include_str!` files included), plus `Cargo.toml`, `Cargo.lock` and `siderite.toml` of the package and workspace root, and the `migrations/` directory. Until the first successful build, the package's `src/` and `build.rs` stand in. The target directory and `.git`, `.hg`, `.svn` and `target` directories inside the workspace are never inputs, so databases, logs and uploads the app writes do not restart it.
- Parent directories are watched non-recursively (saves by rename are seen). A burst of changes is debounced (150 ms quiet, at most 1 s) into one rebuild; changes during a build coalesce into one more. A watcher overflow or error counts as a change rather than being dropped. If the platform watcher cannot start, `dev` keeps running and `r` + Enter still rebuilds.
- Editing a migration restarts the app but never applies it; run `siderite migrate` yourself.
- Each build is `cargo build --message-format=json-diagnostic-rendered-ansi`: compiler diagnostics print as usual and the binary to run comes from cargo's artifact messages (`--bin`, then `default-run`, then the only binary).
- A failed build leaves the last healthy app running. A successful build stops the running app first and waits until it has exited (so its port is free), then starts the new one.
- Stopping sends SIGTERM to the app's process group, waits `--grace-ms` (default 5000), then sends SIGKILL; anything the app started in its group is killed too, and `dev` waits (up to 2 s) until no live member is left.
- Typing `r` and Enter requests a rebuild as well.
- Ctrl-C cancels a running build (cargo and the compilers it started are killed with their process group) and stops the app.
- The app's stdin is not attached; `siderite dev` reads it for the `r` command.

Watching uses the `notify` crate (inotify, FSEvents, ReadDirectoryChangesW). Measured idle cost on Linux: no CPU time over 10 s, about 14 MB resident, 6 threads. Process groups, graceful stop and group cleanup apply on Linux and macOS (tested on Linux). On Windows each child runs in a Job Object that contains its process tree; `dev` asks it to stop with Ctrl+Break, kills what remains after the grace period, and runs the app from a copy of the binary so the next build can replace the original. The `windows-process` CI job tests this shutdown path.

### `services`

`siderite services up [postgres] [--port N] [--image IMAGE] [--timeout SECS] [--json]` runs a PostgreSQL development database for the selected package (or the current directory) in a container, then waits until it accepts connections over TCP (`pg_isready` inside the container; default 60 s, `services.E003` on timeout). The container runtime is an explicit prerequisite: `SIDERITE_CONTAINER_RUNTIME` (a program name or path), else `docker`, else `podman` on `PATH`; with none, `services.E001`. A runtime command that fails, or a container that stops while starting, is `services.E002` with the end of the runtime's redacted error output.

Resources are project scoped: the container `siderite-<dir>-<id>-postgres` and the volume `siderite-<dir>-<id>-postgres-data`, where `<id>` is random, both labelled `dev.siderite.service=postgres` and `dev.siderite.project=<path>`. The port is published on `127.0.0.1` only (a free port, or `--port`). The user is `siderite`, the database is named after the directory and the password is 32 random hexadecimal characters; they are passed to the runtime through its environment, never on a command line. The id, port, image and credentials are kept in `.siderite/local/postgres.json`; the directory holds a `.gitignore` of `*` and is owner-only on Unix. The default image is `postgres:17-alpine`; `--image` changes it for later runs too (a volume initialized by another major version will not start).

`services down` stops and removes the container and keeps the volume and the recorded state, so the next `up` resumes with the same data and credentials. `services status` reports the container (`running`, `stopped`, `absent`) and whether the data volume exists. Deleting data is a separate command that must name the service and confirm: `services destroy postgres --yes` removes the container, the volume and the recorded state. `services env` prints `DATABASE_URL=postgres://...` including the password, for `export` or a `.env` file; every other output shows the URL without it. `--json` writes a `services up|down|status|destroy` envelope whose `data` is `{runtime, services}`; each service has `name`, `status`, `container`, `volume`, `data_volume`, `image`, `address` and `url`. Only PostgreSQL is offered; other recipes come after their own fixture tests.

### `setup`

`siderite setup [--json] [--install]` checks the build prerequisites and prints the exact next step for this operating system: rustup, `rustc` (at least siderite's `rust-version`), `cargo`, `rustfmt`, `clippy` and a C linker (`cc`, `gcc` or `clang`; on Windows the MSVC linker is reported for information, since rustc finds it through Visual Studio). It never prompts, so a terminal and a script get the same report; `--json` writes a `setup` envelope with the `doctor` data shape. A missing `rustc`, `cargo` or linker exits `1` (`doctor.E001`, `doctor.E002`, `setup.E001`).

Nothing is installed unless you pass `--install`, which runs only `rustup`: `rustup toolchain install stable` for a missing or too old `rustc` (plus `rustup default stable` when there is no toolchain at all) and `rustup component add rustfmt` / `clippy` for missing components. Each command is printed before it runs. Shell profiles and system packages are never changed; without rustup, `setup` prints the rustup installer command instead of running it.

### `doctor`

`siderite doctor [--json]` runs in the standalone binary, so it works even when the app does not compile. It never connects to a database, builds the project or changes anything.

| Check | Fails (error) when | Warns when |
|---|---|---|
| `project` | | project selection is ambiguous or invalid (`doctor.W005`) |
| `release-profile` | | the workspace root `Cargo.toml` lacks part of the size-optimised `[profile.release]` that `siderite new` writes (`doctor.W007`); the hint prints the table |
| `web-features` | | the app's code (or `log.json = true`) uses a `siderite-web` feature that `Cargo.toml` leaves off (`features.W001`, one per feature); the hint names the feature to add |
| `toolchain.rustc` | `rustc` is missing (`doctor.E001`), older than siderite's `rust-version` (`doctor.E003`) or the project's (`doctor.E004`) | its version cannot be read (`doctor.W006`) |
| `toolchain.cargo` | `cargo` is missing (`doctor.E002`) | |
| `toolchain.rustfmt`, `toolchain.clippy` | | the component is not installed (`doctor.W001`, `doctor.W002`) |
| `config` | `siderite.toml` or `SIDERITE_*` variables do not load (`doctor.E005`; values of secret keys are not shown) | |
| `database.ALIAS` | the URL has no or an unsupported scheme (`doctor.E006`) | this `siderite` binary was built without that backend's feature (`doctor.W003`) |
| `client.sqlite3`, `client.psql`, `client.mysql` | | never: missing clients are `info`, only `dbshell` needs them |
| `server.addr` | | the address is in use or cannot be bound (`doctor.W004`). Advisory: the port may change state before `run` |

Tools are probed in the project directory (so `rust-toolchain.toml` applies) with a 20-second bound each, in parallel. URLs are never printed, only alias and scheme. The exit code is `1` when any check fails, else `0`; `--json` writes one envelope whose `data.checks` lists `{name, status, detail}` in the order above, with a diagnostic (code, hint) per warning or error.

#### `doctor --live`

`siderite doctor --live [--database ALIAS]... [--timeout-ms N] [--migrations-dir DIR]` adds one `live.ALIAS` check per requested alias (every configured alias when none is named) after the offline checks. Each probe connects and reads the migration status with the same code as `showmigrations --json`, bounded by `--timeout-ms` (default 5000) per alias, at most four at a time. Only the requested aliases can fail: an unreachable server, bad credentials or a timeout is `doctor.E007` for that alias, an alias that is not configured is `doctor.E008`, and nothing else in the report changes. Errors name the alias, never the URL.

Probes do not change schema or data: the history table is only read, and SQLite files are opened read-only (`mode=ro`) and never created (a missing file is an error; a relative path is resolved against the project directory). In-memory SQLite, Redis and MongoDB aliases are reported as not probed. Connecting is not entirely free of effects: PostgreSQL and MySQL pools run their session setup (for example setting the session time zone), the server logs the connection, and failed logins count toward any lockout policy; none of this persists past the connection.

### `verify`

`siderite verify [--json] [--live]` runs the whole local verification of the app and reports every step in one place. The steps, in order: `fmt` (`cargo fmt --check`), `lint` (`cargo clippy --all-targets -- -D warnings`), `build` (`cargo build --all-targets`), `test` (`cargo test --all-targets`) and `check` (`cargo run -- check --json`, the framework checks). Every step runs even after an earlier one failed, except that a failed `build` skips `test` and `check`. A missing `rustfmt` or `clippy` fails its step with the `rustup component add` command.

The default profile is offline. `--live` also runs the ignored tests (`cargo test --all-targets -- --include-ignored`), which is where tests that need running services belong. `verify` never formats files, never applies migrations and never connects to a database itself.

Each step records its status (`passed`, `failed` or `skipped`), wall time, exit code and, for a failure, the last 30 lines of its output with credentials redacted. Text output is one line per step, the rendered compiler errors and output of each failed step, and a summary; `--json` writes one `verify` envelope whose `data` is `{profile, diagnostic_format, test_results, steps}` with a `verify.E001` diagnostic per failed step. The exit code is `1` when any step failed. Progress lines go to stderr.

`lint`, `build` and `test` run with Cargo's stable `--message-format=json`, so each step also lists its compiler diagnostics (rustc and Clippy) as `{level, code, message, spans, rendered}`: the error code (`E0308`, `clippy::needless_return`), every source span (`file`, lines, columns, `primary`, `label`) and the full explanation as rustc prints it. Duplicates (Cargo replays cached messages) are dropped, errors come first, and at most 50 are kept per step (`omitted_diagnostics` counts the rest). The `check` step lists the framework check's own diagnostics (`code`, `severity`, `message`, `location`, `hint`) in `framework_diagnostics`, read from the app's report rather than its terminal output. `diagnostic_format` (currently `1`) versions this shape. Individual test results need unstable libtest options, so `test_results` is `aggregate`: a test step reports whether `cargo test` passed as a whole, and its output tail holds the test binaries' own output; nothing is parsed from terminal text.

### `config show` and `config validate`

`siderite config show [--redacted] [--json]` prints the effective configuration of the selected package (or the current directory outside a package): every resolved key, its value and the source with the highest precedence that set it (`default`, `file` with its path, `environment` with the variable's name, or `override`). It reads the same sources as `siderite_config::load` and `doctor`: `siderite.toml` in the package directory, `SIDERITE_*` variables and the `DATABASE_URL` / `ADDR` aliases. Values are always redacted: keys that may hold a secret show `***`, or a URL without its credentials, and credentials inside other text are removed. `--redacted` is accepted to make that explicit; no flag prints secrets.

`siderite config validate [--json]` loads the same sources into `Settings`. A value the settings cannot take is `config.E004` (its message is redacted); each database URL then gets the `check` URL checks (`config.E002`, `config.E003`). Problems exit `1`. `--json` writes one `config show` or `config validate` envelope whose `data` is `{file, file_exists, entries}`; each entry has `key`, `value` and `source` (`{kind, detail}`). `entries` is empty for `validate`.

### `docs search`

`siderite docs search QUERY... [--json] [--limit N]` searches the framework documentation of this CLI's own version, offline. The index is packaged with the CLI and built from the website's start, guides, reference and tutorial pages (one entry per `##` section), from the changelog (one `changelog` entry per release section) and from the workspace examples, which are compiled in siderite's own build (`compiled: true`). Nothing from your project is indexed or sent anywhere.

Ranking is keyword based (BM25 over the section text, with a bonus for words in the title); sections containing every query word come first, and ties are broken by id, so the same query always gives the same order. `--limit` (1 to 50, default 5) bounds the results. Each result carries its id, title, source file and line, a link to that file at the release tag (`source_url`), the Cargo features the section says it needs, the lines matching the query and, in JSON, the section text (cut at 4,000 characters, with `truncated`).

`data.docs_version` is the version the docs describe. When the nearest `Cargo.lock` above the current directory locks a different siderite version, the report adds a `docs.W001` warning naming both versions and the `cargo install siderite-cli --version ...` command for matching docs; the exit code stays `0`.

### `explain`

`siderite explain CODE [--json]` explains a diagnostic code: its cause, the minimal correction and the command that verifies the fix, plus the docs section (`docs search` id) and the first version that emits it. `siderite explain --list` lists every siderite code. Codes match case-insensitively. The catalog is checked against the source by a test, so every code siderite can report has an entry and no entry outlives its code.

Rust compiler codes (`E0308`) and Clippy lints (`clippy::needless_return`) are not explained by siderite: the answer points to `rustc --explain` and the official error-code or lint page. Any other code is `explain.E001` and exits `1`. `--json` writes one `explain` envelope whose `data` is `{siderite, entries}`; each entry has `code`, `source` (`siderite`, `rustc` or `clippy`), `title`, `since`, `cause`, `fix`, `verify`, `docs` and `url`.

### `showmigrations --json`

Works in the app binary and in the standalone `siderite` binary. `data` holds the selected `alias` (`null` in the standalone binary, which has no aliases), where the URL came from (`source`: `flag`, `settings` or `environment`; the URL itself is never printed), the `migrations` as `{id, applied}` in the order of the text output, and `applied` / `pending` counts. Both outputs come from the same `Migrator::show()` rows; nothing parses printed lines.

The read is live but explicit and read-only: it opens the selected database, reads the history table (it never creates it) and is bounded to 30 seconds for connecting and reading together (`cli.E002` with a timeout message after that). Note that the PostgreSQL and MySQL drivers retry a refused connection until that bound. A missing database, an unreadable history or a changed applied file is a failure envelope (exit `1`, or `2` for a missing URL in the standalone binary), never an empty success. Errors name the alias, not the URL.

### `openapi export`

```bash
siderite openapi export > openapi.json
siderite openapi export --output openapi.json          # refuses to replace
siderite openapi export --output openapi.json --force  # replaces atomically
```

- The output is the raw OpenAPI document, not a report envelope, so `--json` does not apply. Paths, operations and components come out sorted, so repeated exports are byte-identical.
- The factory must be side-effect free: export calls it once and only reads the document. Nothing is sandboxed; a factory that connects or prints still does so (prints go to stderr when run through `siderite`).
- `--output` is relative to the directory `siderite` was run in. The file is written to a temporary sibling, synced, then linked into place, so readers never see a partial document. An existing file is never replaced without `--force`, including one created concurrently; `--force` replaces it with an atomic rename.
- A document that cannot be generated (for example duplicate operation ids) exits `1` with nothing on stdout.

### `package`

`siderite package --release [--output DIR] [--force] [--json]` builds a release directory for the host target from the selected application package. It never deploys and never applies migrations.

- **Locked dependencies.** The binary is built with `cargo build --release --locked`, so the dependency versions are exactly those in `Cargo.lock`. Without a `Cargo.lock` the command stops before building (`package.E001`: run `siderite build` once, then review and commit the lock file); a lock file that would need changes fails the build in the same way.
- **Contents.** `bin/NAME` (the selected binary), the paths declared in `[package.metadata.siderite.package] assets = [...]`, and the migrations (`migrations = "DIR"`, default `migrations/` when it exists). Declared paths must be relative and inside the package; symbolic links are refused.
- **Never included.** `.env*`, `*.db` (and journals), `*.sqlite`, `*.sqlite3`, `*.pem`, `*.key`, `*.p12`, `*.pfx`, `*.keystore`, `*.local.toml`, SSH keys (`id_rsa*`, `id_dsa*`, `id_ecdsa*`, `id_ed25519*`), `.git*` (`.git`, `.gitignore`, `.gitkeep`), `target` and `.siderite` are left out wherever they appear, in any letter case, and are listed in `excluded`. A selected file that holds something credential-like stops packaging (`package.E002`); every selected file is scanned whole, whatever its size or encoding, and one that cannot be read stops packaging too.
- **Manifest.** `manifest.json` records the package and version, the binary path, the target triple, `profile: "release"`, `locked: true`, `rustc --version`, the siderite versions in `Cargo.lock`, every file with its size and SHA-256, the excluded paths and `native`: the shared libraries the binary needs as `ldd` (Linux) or `otool -L` (macOS) reports them (`tool: null` when neither is available). `SHA256SUMS` lists the same checksums for `sha256sum -c`. Files are sorted and the manifest has no timestamps.
- **Smoke test.** The packaged binary's `routes` command is run from the package with an empty `PATH`; if it fails (`package.E003`) the package is discarded.
- **Output.** `target/siderite-package/NAME-VERSION-HOST` unless `--output DIR`. The package is assembled in a temporary sibling and moved into place. An existing directory is replaced only with `--force`, and only if it is an earlier package (it has a `manifest.json`); anything else is never deleted. `--json` writes a `package` envelope whose `data` is `{output, manifest}`.

### `upgrade`

`siderite upgrade --to VERSION --dry-run [--json]` previews upgrading the framework crates (`siderite`, `siderite-cli`, `siderite-testkit`) of the selected package to an explicit version. It never writes a file; without `--dry-run` it is a usage error, and rewriting manifests or sources is out of scope.

- **Sources.** A registry dependency's requirement becomes `version "VERSION"`; a git dependency (its URL and branch, tag or rev are shown) becomes `tag = "vVERSION"`, the release tag naming; a path dependency cannot be redirected by siderite (`upgrade.W002`, check out the version there). A dependency the package inherits with `workspace = true` is edited in the workspace root `Cargo.toml`, which the report names.
- **Compatibility.** `semver` compares the locked siderite version with the target: `compatible` within one release line (`0.x` minor or `x` major), `breaking` across lines, `downgrade`, or `unknown`. The notes are the bullet points of the target's `Changed`, `Removed`, `Deprecated` and `Security` sections in the changelog packaged with this CLI (the docs index carries it). When the CLI has no section for the target (a newer or unreleased version), `notes_known` is `false` and `upgrade.W001` says compatibility is unknown.
- **Verification.** The report lists the steps in order: export the OpenAPI document before editing, edit, `siderite build` (updates `Cargo.lock`), `siderite verify`, `siderite makemigrations --dry-run`, export again and `siderite openapi diff`.

A package with no framework dependency gets `upgrade.W003`. Warnings do not change the exit status (`0`). `--json` writes an `upgrade` envelope whose `data` is `{from, to, dry_run, dependencies, compatibility, verify}`.

### The Cargo-free journey

[JOURNEY.md](JOURNEY.md) lists the end-to-end developer journey that needs no direct Cargo command (setup, scaffold, dev, a resource, migrations, generated tests, AI context, verify, package), the test that runs it, and the remaining product gaps.

### `mcp`

`siderite mcp` (built with the `mcp` feature: `cargo install siderite-cli --features mcp`) is a Model Context Protocol server on stdin and stdout for editors and assistants. Without the feature the command is a usage error that says how to get it, and nothing MCP-related is compiled in.

- **Protocol.** The transport and negotiation come from the official Rust SDK (`rmcp` 3.5). A client's `initialize` gets the version it asked for when the SDK knows it (`2024-11-05`, `2025-03-26`, `2025-06-18`, `2025-11-25`), otherwise the newest version the server supports. The server advertises the `tools` capability only: no resources, prompts, sampling or logging.
- **Boundary.** Stdout carries protocol messages only; the server's own messages go to stderr and are redacted. There is no network listener, and no tool runs commands, writes files or connects to a database. Every tool is annotated read-only and non-destructive, but annotations are hints, not the security boundary: the tool table itself is fixed and read-only.
- **Limits.** One message is at most 1 MiB; a longer line ends the session (exit `1`). Each tool call has 30 seconds and a 256 KiB JSON result; past either, the call returns a tool error rather than hanging or flooding the client. A call the client cancels (`notifications/cancelled`) is stopped and gets no answer. Malformed JSON and unknown methods are answered or ignored without ending the session.
- **Shutdown.** Closing stdin ends the session with exit `0`.
- **Tools.** Always offered, read-only and answered from what is packaged with this CLI: `about` (the version this server describes and its limits); `search_docs` (`query`, `limit` 1 to 50, default 5), whose result is exactly the `docs search --json` envelope for this version, mismatch warning included; `explain_diagnostic` (`code`), exactly the `explain CODE --json` envelope (an unknown code is its `explain.E001` diagnostic); and `list_commands`, the `commands --json` envelope, so clients can discover commands, what they need and what they change. Running commands, `verify` included, is a separate explicit action in the CLI and is not offered as a tool.
- **Project tools (`--app`).** Only `siderite mcp --app` (with the usual `--manifest-path`, `--package` and `--bin` selection) offers `project_summary`, `project_routes`, `project_models` and `project_openapi`, because answering them runs the selected application: starting the server alone builds and runs nothing. The first project call runs `cargo run -- ai dump-context --format json` in the package with stdin closed and the app's stdout and stderr sent to the server's stderr, so nothing it prints reaches the protocol stream; the report travels through a private file. The result is cached against a fingerprint of the package's files (sizes and modification times, `target`, `.git` and `.siderite` excluded, plus the nearest `Cargo.lock`). Each answer is `{snapshot, data}`, where `snapshot` is `cached`, `rebuilt` (built for this call) or `stale` (files changed during the build). The data is the same typed report as `ai dump-context`: summary (framework, app, features, database aliases and backends without URLs, counts, completeness, migration state, binary), documented routes, registered models and the OpenAPI document (`null` when it was too large to include). One build runs at a time; project calls may take up to 10 minutes, and a cancelled or timed-out call kills cargo's whole process group (on Unix), so rustc and the app it started stop with it.
- **Checks.** With `--app`, `project_check` returns what `siderite check --json` reports (`ok`, the summary and the diagnostics): framework validation of models, migrations, routes, OpenAPI and the backend. It is described to clients as framework checks, not Rust linting (`siderite lint` is Clippy and is not offered).
- **Live status (opt-in).** `siderite mcp --app --live --database ALIAS` (repeat `--database` for more aliases) adds `migration_status`, which runs `showmigrations --json` for one of those aliases and returns the report. Its `database` argument must name an alias given on the command line; anything else is refused. `--live` without `--app` or without an alias, or an alias without `--live`, is a usage error. Database URLs come from the app's configuration as usual and never appear in results.
- **Never offered.** Applying or rolling back migrations, generating code and running arbitrary commands are not MCP tools.

### `openapi diff`

`siderite openapi diff BASE CURRENT [--json]` compares two OpenAPI 3 JSON files (for example two `openapi export` outputs) for existing clients. It needs no package and connects to nothing.

- **Matching.** Operations match by method and path template; parameter names are ignored, so `/books/{id}` and `/books/{key}` are the same route. Parameters match by location and name (header names case-insensitively), path-level parameters included.
- **Breaking.** Removed operations; removed `2xx`/`3xx` responses; removed media types; new required parameters, parameters that became required and request bodies that became required. In request schemas: types no longer accepted (including `null`), removed enum values, a new enum, newly required properties, tightened `max*`/`min*` bounds, and removed properties when `additionalProperties` is `false`. In response schemas: new types (including `null`), removed properties and properties no longer required.
- **Unknown, treated as incompatible.** References outside the document (never fetched) or that do not resolve; schemas using `oneOf`, `anyOf`, `allOf`, `not`, conditionals, `patternProperties` or `discriminator` that differ at all; changed `pattern` or `format`; new response enum values; removed parameters, request bodies and non-success responses; changed `security` or `callbacks`; nesting deeper than 32 levels.
- **Additive.** New operations, optional parameters, optional request bodies, responses, media types, and properties (optional ones in requests).
- **Not compared.** Response headers, links, examples, descriptions, servers and webhooks.

Each change has `impact`, a stable `kind` (`operation_removed`, `required_property_added`, ...), the operation (`POST /books`), a message, and JSON pointers into BASE and CURRENT. A shared component is compared once per pair of locations, and its findings point into `components`. Breaking changes add `openapi.E002` and unknown ones `openapi.E003`; either makes the exit status `1`, and additive-only or identical documents exit `0`. `--json` writes an `openapi diff` envelope whose `data` is `{base, current, summary, changes}`. Changes are ordered breaking first, then unknown, then additive.

### `ai dump-context`

`siderite ai dump-context [--format markdown|json] [--live] [--max-bytes N]` (`--json` is the same as `--format json`) prints the application snapshot below as context for AI tools: Markdown by default (headings and tables for databases, models with their fields, documented routes, migration status and notes), or the `ai dump-context` envelope whose `data` holds the `snapshot`, its `source` (binary name and build time, so a stale context can be spotted) and `migrations`.

- Offline by default: nothing connects, and `migrations.state` is `unknown`. `--live` reads the selected database's migration status through the `showmigrations --json` code (read-only, bounded to 30 s); a failure is `state: failed` with a redacted `ai.E001` error and exit `1`, never an empty success.
- Secrets never reach the output: database URLs appear as alias and backend kind only, and descriptions, summaries and every OpenAPI string are redacted.
- `--max-bytes` bounds the snapshot; anything cut is marked incomplete in both formats, with a `snapshot.W001` note.
- Through `siderite`, the context is the only stdout output; cargo and anything the app factory prints go to stderr. When the app writes nothing (a build failure), stdout stays empty and the exit code is `1` (`--format json` output must be valid JSON).

### `ai init`

`siderite ai init [--check] [--dry-run] [--force]` writes `.siderite/context.md`, the one context file `siderite` owns in a project, for AI assistants and editors to read. The file has a generated block between `<!-- siderite:context begin ... -->` and `<!-- siderite:context end -->`: the commands to use, framework conventions, this project's databases, models and documented routes (from the snapshot, without timestamps), and examples for this framework version. The examples live in `crates/siderite-cli/src/ai/examples/` and are compiled and exercised in the test suite, so they match the release they ship with. Nothing is fetched from the network and no source files are copied.

- Everything outside the markers belongs to you and is kept byte for byte; a new file starts with a "Project notes" section for that.
- The begin marker records `format`, the `siderite` version and a hash of the block. A rerun reports the file as up to date, stale (another framework version, or the project changed; the diff is shown and the block replaced) or edited by hand (the block differs from its hash: nothing is written and the diff is shown; `--force` replaces the block and still keeps your text outside it). A file without markers is never touched.
- `--check` writes nothing and exits `1` when the file is missing or stale (for CI); `--dry-run` shows the exact change. The file is written through the shared write plan (no symbolic-link escapes, atomic).
- It runs in the app binary, so through `siderite` the file lands in the package directory.
- `--link FILE` (repeatable) also maintains a short block in an instruction file you choose, such as `AGENTS.md`, saying where the context file is. Nothing is linked unless asked. `FILE` is relative to the repository root (the nearest directory with `.git`, else the package) and may not contain `..`. The block sits between `<!-- siderite:link begin -->` and `<!-- siderite:link end -->` and only points at the context file with a relative link; it gives no instruction about precedence over other files. A file without the markers gets the block appended after a blank line, a file with one block has it replaced in place, and every byte outside the markers is kept. Reruns with nothing changed write nothing; `--check` also exits `1` when a link block would change. Several blocks, or a begin without an end, stop the command with `ai.E002` and the marker lines, writing nothing.

### `ai context`

`siderite ai context --task TEXT [--budget BYTES] [--include PATH]... [--json]` builds context for one task. Everything is selected locally by keyword and nothing is sent anywhere.

- Parts, in priority order: a project summary (app, siderite version, database aliases and backends, counts); the models whose name, table or fields match the task words (name matches count double; the rest are listed by name); the matching routes (the rest are counted); the files named with `--include`; the best four documentation sections and two compiled examples of this siderite version (as in `docs search`).
- The budget unit is bytes of the Markdown output (default 32768, from 4096 to 4194304). Parts are taken in order; the first that does not fit is cut at a line boundary (an open code block is closed) when at least 400 bytes are left, and later parts that do not fit are listed under "Not included" with their size. The whole output, that list included, stays within the budget, and the same inputs always give the same output.
- Each part names its source and version: compiled app metadata, a docs file and line, an example compiled in siderite's build, or the included file. "Not included" also lists what is missing: migration status (never read here), source files when none were included, and anything that matched nothing.
- `--include` takes files or directories, relative to where you run `siderite`. Only paths inside the app package are read; files git ignores are skipped (without git, `target`, `node_modules` and hidden directories are), names that usually hold secrets (`.env*`, `*.pem`, `*.key`, SSH keys such as `id_ed25519*`, `*.local.toml`, ...; the same rule `package` uses) are refused even when tracked, as are symbolic links, whether named directly or found under an included directory (never followed), binary files and files over 1 MiB, and at most 200 files are read. Contents are redacted like every other output.
- `--json` writes an `ai context` envelope whose `data` holds `task`, `siderite`, `docs_version`, `budget` (`unit`, `limit`, `used`), `parts`, `omitted`, `missing` and the `markdown` itself.

### `ai validate`

`siderite ai validate [--json] [--live]` runs exactly the `verify` pipeline (same steps, order and profiles; no rules of its own) and reports it as findings for an AI tool. Each finding has the step, level, code, message, location (`file:line:column` of the primary compiler span, or the framework diagnostic's location), what `siderite explain` says about the code (its fix, and the docs section or the official rustc or Clippy page) and the command that reproduces it. Compiler errors and the framework check's errors and warnings become findings; a failed step without either (formatting, a test failure) is one finding pointing at its command. The same compiler error reported by `lint` and `build` appears once. Findings are bounded to 50, errors first (`omitted_findings` counts the rest).

`commands` lists the failed steps' commands, then `siderite verify` for the whole run. Nothing is fixed automatically, and every report, a clean one included, states that passing these checks does not prove a change correct: application logic still needs task-specific acceptance tests. The exit code is `verify`'s.

### Application snapshot

`siderite_cli::report::snapshot::snapshot(app, models, settings, limits)` builds a bounded, versioned description of an application for tools and AI context (`ai dump-context` renders it). It reads compiled metadata only and opens no connection. The `snapshot` envelope's `data`:

| Field | Content |
|---|---|
| `format`, `format_version` | `siderite-snapshot`, `1` (bumped only for breaking changes) |
| `framework` | `name` and `version` of the framework compiled into the app |
| `app` | OpenAPI `title`, `version`, `description` (redacted) |
| `features` | `siderite-cli` features compiled into the app binary (`mysql`, `postgres`) |
| `databases` | configured aliases with their backend kind; never URLs |
| `models`, `routes` | the `models` and `routes` reports (documented routes only) |
| `openapi` | the OpenAPI document with every string redacted, or `null` |
| `completeness` | per section: `complete`, `total`, `included`, `reason` |

`Limits` bound the result (defaults: 1 MiB in total, 500 models, 2,000 routes, 512 KiB of OpenAPI). Items are cut from the end of their sorted order, so output is deterministic; each cut is recorded in `completeness` with a `snapshot.W001` warning. The total budget drops the OpenAPI document first, then routes, then models. An OpenAPI document that cannot be generated is a `snapshot.E001` error with empty, incomplete routes and spec; models are still reported.

### `seed`

`AppCli::seed(name, summary, |s: Seeding| async move { ... })` registers a dataset; `Seeding` carries `db` (the selected database), `alias` and `dataset`, and the callback returns `Result<(), SeedError>` (`SeedError` is a boxed error, so `?` works on ORM errors). `siderite seed --list [--json]` lists the registered datasets and `siderite seed --dataset NAME [--json]` loads one into the database the global flags select (`--database ALIAS`, `--database-url`, else the configured URL, else `DATABASE_URL` for `default`). An unknown or twice-registered name is a usage error naming the registered datasets; nothing connects before the name is resolved.

The dataset runs in one transaction whenever the backend has transactions (SQLite, PostgreSQL and MySQL all do), so a dataset that returns an error is rolled back and reported as `seed.E001` (exit `1`) with its redacted message. Seeding is deliberately small: it runs only when a dataset is named, never deletes or resets data first, reads no SQL files and records nothing in the migration history, so it cannot be mistaken for a reversible migration. Write datasets to be idempotent (look rows up before inserting, or rely on unique keys). The text report names the dataset, the alias, the URL without its password and whether a transaction was used; `--json` writes a `seed` envelope whose `data` is `{datasets, loaded}`, where `loaded` is `null` for `--list` and otherwise `{dataset, database, url_source, url, transaction}`.

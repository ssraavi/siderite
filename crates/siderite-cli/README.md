# siderite-cli

The `siderite` command-line tool for [siderite] applications, and
`AppCli`, the command line you embed in your application binary.

- Create a project, run it with live rebuilds, test, lint and verify it.
- Generate routes, models, CRUD resources and their tests.
- Make, apply, inspect, roll back and squash migrations.
- Export and diff the OpenAPI document, seed data, open a database shell
  and package a release.

Daily work stays inside `siderite`; it delegates compilation to Cargo,
so the Rust toolchain (1.100.1 or newer) remains a prerequisite.

## Installation

Prebuilt binaries for Linux (x86-64 and ARM64, static musl) and macOS
(Intel and Apple silicon) are attached to each [GitHub release][releases].
Elsewhere, install from crates.io:

```bash
cargo install siderite-cli --features sqlite
# with PostgreSQL, MySQL and the MCP server:
cargo install siderite-cli --features sqlite,postgres,mysql,mcp
```

## Quick start

```bash
siderite new my_api          # or: siderite new my_api --template api
cd my_api
siderite run                 # http://127.0.0.1:8000, docs at /docs
```

The default scaffold uses SQLite and creates an application with
`AppCli`, configuration (`siderite.toml`) and a `migrations/` directory.

## Commands

| Command | Purpose |
|---|---|
| `siderite run` | Build and serve the application |
| `siderite dev` | Rebuild and restart on changes (`r` + Enter forces a rebuild) |
| `siderite build`, `test`, `fmt`, `lint`, `clean` | Cargo, scoped to the app package, arguments passed through |
| `siderite verify` | Format, lint, build, test and check in one report |
| `siderite check` | Validate configuration, models, migrations, routes and backend |
| `siderite doctor` | Check the toolchain, configuration and database URLs |
| `siderite routes` | List routes with their operation ids |
| `siderite generate route\|model\|resource\|test ...` | Write new modules; existing files are never overwritten |
| `siderite add`, `remove` | `cargo add` / `cargo remove` for the app, with presets (`--preset postgres`) |
| `siderite makemigrations` | Diff compiled models and write a JSON migration |
| `siderite migrate`, `rollback`, `showmigrations` | Apply, unapply and list migrations |
| `siderite inspectmigrations`, `squashmigrations` | Recovery report; collapse a range |
| `siderite dbshell` | Open the database's native client |
| `siderite seed --dataset NAME` | Run a named seed dataset in one transaction |
| `siderite sql prepare [--check]` | Refresh or verify the offline cache for `query!` |
| `siderite openapi export`, `openapi diff` | Write the document; list breaking changes between two |
| `siderite services up\|down\|env` | A local PostgreSQL container for development |
| `siderite config show\|validate` | Every setting and its source, redacted |
| `siderite package --release` | A release directory with binary, assets, migrations and checksums |
| `siderite upgrade --to VERSION --dry-run` | Preview a framework upgrade |
| `siderite docs search`, `explain CODE` | Offline documentation and diagnostic explanations |
| `siderite ai dump-context`, `ai init` | Project context for AI assistants |
| `siderite mcp` | Read-only Model Context Protocol server on stdio (feature `mcp`) |
| `siderite completions bash\|zsh\|fish` | Shell completions |

`--json` gives machine-readable reports for `check`, `routes`, `doctor`,
`verify` and others. Exit codes: `0` success, `1` failure, `2` usage
error. Errors and reports never print database URLs or passwords.

## `AppCli` in your binary

Commands that need your app and models (`run`, `routes`, `check`,
`dbshell`, `makemigrations`, ...) run through `AppCli` in the
application's `main`; in a package, `siderite <command>` invokes
`cargo run -- <command>` for you.

```rust
use siderite::prelude::*;
use siderite_cli::{AppCli, CliSettings};

fn build_app() -> App {
    App::new().title("My API").routes(routes![/* handlers */])
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let settings = match siderite::config::load() {
        Ok(settings) => CliSettings::from(&settings),
        Err(err) => {
            eprintln!("{err}");
            return std::process::ExitCode::from(1);
        }
    };
    AppCli::new(build_app)
        .models(&[User::META, Post::META])
        .settings(settings)
        .migrations_dir("migrations")
        .run()
        .await
}
```

`run` connects every configured SQL database and registers each under its
alias. `configure_db` adjusts each connection (for example to attach
signals), `database_router` installs a database router, and `seed`
registers named datasets.

## Standalone mode

Outside a Cargo package, `siderite` runs JSON-file migrations directly:

```bash
siderite migrate --database-url postgres://app@localhost/app
siderite showmigrations --migrations-dir db/migrations
```

Each backend needs its feature: `sqlite`, `postgres`, `mysql` or
`mongodb`. It cannot run `makemigrations`, which needs your
compiled models.

## Features

| Feature | Enables |
|---|---|
| `sqlite` | SQLite (native driver) |
| `postgres` | PostgreSQL (native driver) |
| `mysql` | MySQL (native driver) |
| `mongodb` | MongoDB migrations |
| `mcp` | `siderite mcp` |

## Documentation

- [CLI guide][guide]
- [First app tutorial][first-app]
- [API documentation][docs]
- [Changelog][changelog]

## License

Licensed under either of [Apache License, Version 2.0][apache] or
[MIT license][mit] at your option.

[siderite]: https://github.com/ssraavi/siderite
[releases]: https://github.com/ssraavi/siderite/releases
[guide]: https://ssraavi.github.io/siderite/guides/production/cli/
[first-app]: https://ssraavi.github.io/siderite/start/first-app/
[docs]: https://docs.rs/siderite-cli
[changelog]: https://github.com/ssraavi/siderite/blob/master/CHANGELOG.md
[apache]: https://github.com/ssraavi/siderite/blob/master/LICENSE-APACHE
[mit]: https://github.com/ssraavi/siderite/blob/master/LICENSE-MIT

---
title: Upgrading to 0.3
description: Breaking changes from 0.2 to 0.3 (opt-in SQLite, CLI and framework features) and how to update an application.
---

This guide describes the upcoming 0.3 release. To try these changes from
a local checkout, pass its path to `siderite new --path`.

0.3 makes application binaries contain only what they use. Release
binaries get smaller; in exchange, a few things that used to be compiled
in by default must now be asked for. The full list is in the
[changelog](https://github.com/ssraavi/siderite/blob/master/CHANGELOG.md).

## Checklist

1. If the app uses SQLite, enable the `sqlite` feature of `siderite-cli`
   (below).
2. Enable the `siderite-web` features the app uses that are now off by
   default: `ws`, `forms`, `multipart`, `compression`, `static-files`,
   `cache` or `json-logs` (below).
3. Optionally slim `siderite-cli` to the runtime commands and add a `dev`
   feature (below); nothing breaks if you skip this in 0.3.
4. Run `siderite doctor` and add the release profile it prints, if any
   ([Deploying](/siderite/guides/production/deploying/)).
5. Build and run the tests. Check the routes and protocols your app serves
   if you disabled `openapi` or `http2`.

## SQLite is opt-in

`siderite-backends` has no default backend any more, and `siderite-cli`
no longer forces SQLite on. An app that never opens a SQLite database
drops bundled SQLite (and the SQLite migration code) from its binary:
about 2.3 MiB for hello world.

An app that does use SQLite adds the feature:

```toml
[dependencies]
siderite-cli = { version = "0.3", features = ["sqlite"] }
# only if the app opens SQLite itself, not just through AppCli:
siderite-backends = { version = "0.3", features = ["sqlite-native"] }
```

Without it, connecting to a `sqlite:` URL fails with "SQLite URLs require
siderite-cli built with `--features sqlite`", and `siderite doctor` warns
with `doctor.W003`. `makemigrations` and `squashmigrations` need no
database driver at all.

The `siderite` tool itself: `cargo install siderite-cli --features
sqlite` (the release binaries include SQLite, PostgreSQL and MySQL).
`siderite_cli::connect::scratch_db` now needs the `sqlite` feature.

## Development commands are a feature

`AppCli` commands are split by `siderite-cli` feature:

| Feature | Commands |
|---|---|
| `runtime` (always built) | `run`, `check`, `routes` |
| `migrate` (on with `sqlite`, `postgres`, `mysql`, `mongodb`, `dev`, `ai`) | `migrate`, `rollback`, `showmigrations` |
| `dev` | `makemigrations`, `squashmigrations`, `inspectmigrations`, `openapi export`, `dbshell`, `seed` |
| `ai` | `ai init`, `ai context`, `ai dump-context` |
| `mcp` | `siderite mcp` |

The default is still `["runtime", "dev", "ai"]` in 0.3, so existing apps
keep every command. To ship a smaller binary, do what `siderite new`
now writes:

```toml
[dependencies]
siderite-cli = { version = "0.3", default-features = false, features = ["runtime", "sqlite"] }

[features]
dev = ["siderite-cli/dev", "siderite-cli/ai"]
```

The `siderite` tool passes `--features dev` to every `cargo run` it
starts (`siderite run`, `makemigrations`, `seed`, `ai`, `dev`, `verify`)
when the package declares `dev`, and leaves it off for
`siderite build --release`. A release binary asked for a dev command
answers "`makemigrations` is a dev command; build with `--features
siderite-cli/dev`". Without `dev`, `check` still validates routes, models
and the migration graph, but skips the comparison of models with the
recorded migrations (`migrations.W001`) and the schema rendering
(`backend.E002`/`E003`), which need the autodetector.

An app without a database engine feature (hello world) leaves the
migration runner out entirely: `migrate` answers that it needs
`siderite-cli/migrate`, and `check` skips the migration graph.

`siderite-migrations` gained an `autodetect` feature (on by default) for
the autodetector, squashing and `make_migrations`; `migrate` and
`rollback` do not need it. Its workspace dependency is
`default-features = false`, so crates that call `diff` or
`make_migrations` enable `autodetect`.

## Framework features

`siderite-web` now compiles in only what an app turns on. The defaults
are `http2`, `openapi`, `orm`, `regex` and `url`, so most apps build
unchanged; these became opt-in:

| Feature | Enables |
|---|---|
| `ws` | `#[ws]`, `WebSocketUpgrade`, `WebSocket`, `Message` |
| `forms` | `Form<T>`, `OAuth2PasswordRequestForm` |
| `multipart` | `Multipart`, `MultipartField` |
| `compression` (`compression-gzip`, `compression-br`) | `Compression`, `App::compression` |
| `static-files` | `App::static_files`, `App::spa` |
| `cache` | `siderite::cache` |
| `json-logs` | `log.json = true` |

```toml
[dependencies]
siderite-web = { version = "0.3", features = ["ws", "forms"] }
```

A missing feature is a compile error that names it: `#[ws]` says "needs
the `ws` feature of siderite-web", and so do `#[derive(Model)]` (`orm`),
`#[field(pattern)]` (`regex`) and `#[field(url)]` (`url`). For types and
methods it is the usual "cannot find" error; the
[feature flags](/siderite/reference/features/) page lists where each
item lives. `log.json = true` without `json-logs` is a configuration
error at startup.

`siderite check` and `siderite doctor` warn (`features.W001`) when the
code uses a feature the manifest leaves off, before the build fails.

An app can also drop defaults it does not use, for example an API with
no database (what `siderite new --database none` writes):

```toml
siderite-web = { version = "0.3", default-features = false, features = ["http2", "openapi"] }
```

Without `openapi` the app serves no `/openapi.json`, `/docs` or `/redoc`;
handlers still describe themselves, so `siderite openapi export` keeps
working. Without `orm` there is no `siderite::orm`, `query!`,
`App::database` or `Page::fetch`. Without `http2` the server speaks
HTTP/1.1 only. The [Binary size](/siderite/guides/production/binary-size/)
guide shows what each step saves and how to build a static musl binary.

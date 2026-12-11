---
title: Installation
description: Add siderite to a Rust project, pick cargo features, and set the MSRV.
---

siderite is published on crates.io. Add the facade crate, Tokio and Serde:

```toml
[dependencies]
siderite-web = "0.2"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
serde = { version = "1", features = ["derive"] }
```

To follow unreleased changes, depend on the repository instead:
`siderite-web = { git = "https://github.com/ssraavi/siderite" }`.

The `siderite-web` package is the public facade; its library is named
`siderite`, so code still writes `use siderite::prelude::*;`. (The crates.io
name `siderite` belongs to an unrelated project.) Most applications depend
only on it.

## Toolchain

| Requirement | Value |
|---|---|
| Rust edition | 2024 |
| MSRV | 1.100.1 |
| Async runtime | Tokio |

```bash
rustup toolchain install 1.100.1
```

## Cargo features

Database adapters live in `siderite-backends`, which the facade does not
re-export. Add it to the crate that opens the connection (typically your
binary) with the backends you need. The 0.2 release enables SQLite by
default. In 0.3, each backend is opt-in.

```toml
[dependencies]
siderite-backends = { version = "0.2", features = ["postgres-native"] }
```

| Feature | What it unlocks | Live-test variable |
|---|---|---|
| `sqlite-native` (`sqlite`) | Native SQLite `QuerySet` backend (`sqlite` alias) | none |
| `postgres-native` (`postgres`) | Native PostgreSQL | `DATABASE_URL=postgres://...` |
| `mysql-native` (`mysql`) | Native MySQL 8 | `MYSQL_URL=mysql://...` |
| `mongodb` | MongoDB (supported QuerySet subset) | `MONGODB_URL=mongodb://...` |
| `mongodb-native` | MongoDB plus the native `OP_MSG` read and write path | `MONGODB_URL=mongodb://...` |
| `redis` | Redis key/hash/set client and `RedisCache` | `REDIS_URL=redis://...` |
| `tls` | Redis over TLS (`rediss://`); PostgreSQL and MySQL always build Rustls | none |

Features of `siderite-web` itself: `msgpack` (MessagePack responses),
`task-redis` and `task-rabbitmq` (durable background task queues), and the
`sql-*` features below.

For compile-time checked SQL macros (`query!`, `query_as!`, `query_scalar!`),
enable `sql-sqlite`, `sql-postgres`, or `sql-mysql` on `siderite-web` when
checking against a live database; without them, macros read `.siderite/`.
See [Checked SQL](/siderite/guides/data/sql-macros/).

A URL for a backend that was not compiled in is an error. Unsupported QuerySet
features fail with a `BackendCapabilityError` before any I/O. Redis is a typed
client, not a QuerySet backend.

See [Backends](/siderite/guides/data/backends/) for the feature matrix.

## Workspace crates

| Crate | Role |
|---|---|
| `siderite-web` | Facade and prelude (library `siderite`) |
| `siderite-core` | App, routing, extractors, RFC 7807 errors |
| `siderite-validation` | `Validate`, rules, constrained types, `Schema` |
| `siderite-orm` | `Model`, `QuerySet`, relations, transactions |
| `siderite-backends` | SQLite, PostgreSQL, MySQL, MongoDB, Redis |
| `siderite-macros` | Route attributes, `routes![]`, derives |
| `siderite-sql-macros` | Compile-time checked `query!`, `query_as!`, `query_scalar!`, `sql!` |
| `siderite-openapi` | OpenAPI 3.1 document and UIs |
| `siderite-migrations` | Autodetector, JSON migrations, schema editor |
| `siderite-config` | Layered settings, `Secret`, tracing |
| `siderite-cache` | Memory/Redis cache, `RouteCache` |
| `siderite-sessions` | Cookie sessions and CSRF tokens (not in the facade) |
| `siderite-cli` | `AppCli` and the standalone `siderite` binary |
| `siderite-testkit` | In-process `TestClient` and `TestDatabase` |

The full map and dependency rules live in [Crate map](/siderite/reference/crates/).

## Install the CLI

On Linux and macOS, a
[release](https://github.com/ssraavi/siderite/releases) carries a prebuilt
`siderite` binary; applications still build with the toolchain above. Set
`t` to `x86_64-unknown-linux-musl` or `aarch64-unknown-linux-musl` (static,
any distribution), or `x86_64-apple-darwin` or `aarch64-apple-darwin`:

```bash
v=0.2.1 t=aarch64-apple-darwin
base=https://github.com/ssraavi/siderite/releases/download/v$v
a=siderite-$v-$t.tar.gz
curl -fLO "$base/$a" -fLO "$base/$a.sha256"
shasum -a 256 -c "$a.sha256"
tar -xzf "$a"
install -m 755 "siderite-$v-$t/siderite" ~/.local/bin/
```

On Windows and elsewhere, install the 0.2 release from crates.io with
`cargo install siderite-cli --version 0.2.1`. See the upgrade guide for
the CLI's 0.3 feature flags.

To try the unreleased scaffolds, clone the repository, build the CLI with
`cargo install --path crates/siderite-cli --features sqlite`, and run
`siderite new my_api --path /path/to/siderite` with the checkout's path.

## Clone and run the examples

```bash
git clone https://github.com/ssraavi/siderite
cd siderite
cargo install --path crates/siderite-cli
cd examples/hello_world
siderite run
```

`cargo run -p hello_world -- run` is the same thing without installing the CLI.

Open [http://127.0.0.1:8000/hello/ann](http://127.0.0.1:8000/hello/ann) and
[http://127.0.0.1:8000/docs](http://127.0.0.1:8000/docs) (Swagger UI).

PostgreSQL, MySQL, MongoDB, and Redis examples need the matching URL. Start
them from the repository `docker-compose.yml`:

```bash
docker compose up -d --wait
```

The compose header lists host ports and credentials. Details are in
[Testing](/siderite/guides/production/testing/).

## Next

- [First application](/siderite/start/first-app/) — walk the Hello World app
- [Core concepts](/siderite/start/concepts/) — `App`, prelude, `Db`, `Schema` vs `Model`

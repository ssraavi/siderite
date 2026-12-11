---
title: Feature flags
description: Every Cargo feature of siderite-web and siderite-cli, its default, and what it compiles in.
---

An application binary contains only the features it turns on. Defaults
cover a typical JSON API with a database; everything else is opt-in.
Feature gates affect both the API and runtime behavior. The tables below
show which APIs and behaviors each feature enables.

## `siderite-web`

| Feature | Default | Enables | Pulls in |
|---|---|---|---|
| `orm` | yes | `siderite::orm`, `#[derive(Model)]`, `#[model_hooks]`, `#[receiver]`, `query!` and friends, `App::database`, `State<Databases>`, `Page::fetch`, `sql_check` | `siderite-orm`, `siderite-sql-macros`, `rust_decimal` |
| `openapi` | yes | `/openapi.json`, Swagger UI (`/docs`) and ReDoc (`/redoc`) | (routes only) |
| `http2` | yes | HTTP/2 and h2c next to HTTP/1.1 | `h2`, hyper's HTTP/2 |
| `regex` | yes | `#[field(pattern = "...")]` | `regex` |
| `url` | yes | `Url`, `HttpUrl`, `#[field(url)]` | `url`, `idna` |
| `ws` | no | `#[ws]`, `WebSocketUpgrade`, `WebSocket`, `Message` | axum's `ws` (`tokio-tungstenite`) |
| `forms` | no | `Form<T>`, `OAuth2PasswordRequestForm` | axum's `form` |
| `multipart` | no | `Multipart`, `MultipartField` | axum's `multipart` (`multer`) |
| `compression` | no | `Compression` with gzip and brotli | `compression-gzip` + `compression-br` |
| `compression-gzip` | no | `Compression` with gzip | `flate2` |
| `compression-br` | no | `Compression` with brotli | `brotli` |
| `static-files` | no | `App::static_files`, `App::spa` | tower-http's `fs` |
| `cache` | no | `siderite::cache` (`MemoryCache`, `RedisCache`, `RouteCache`) | `siderite-cache`, `lru` |
| `json-logs` | no | `log.json = true` | tracing-subscriber's `json` |
| `msgpack` | no | `MsgPack`, `MsgPackDump` | `rmp-serde` |
| `task-redis`, `task-rabbitmq` | no | durable background task queues | `redis`, `lapin` |
| `sql-sqlite`, `sql-postgres`, `sql-mysql` | no | live checks of `query!` at build time (implies `orm`) | the database driver, at build time |

`siderite new` writes `default-features = false` with `http2`,
`openapi` and, unless `--database none`, `orm`. `siderite check` and
`siderite doctor` warn (`features.W001`) when the code uses a feature
that is off.

Without `openapi`, handlers still describe themselves: `App::openapi()`
and `siderite openapi export` produce the same document; only the routes
that serve it are left out. JSON objects keep declaration order in every
build (`serde_json`'s `preserve_order`), so a value dump and a streamed
dump agree byte for byte.

### What a missing feature looks like

| Using | Without | Error |
|---|---|---|
| `#[derive(Model)]`, `#[model_hooks]`, `#[receiver]` | `orm` | "need the `orm` feature of siderite-web" |
| `#[ws]` | `ws` | "#[ws] needs the `ws` feature of siderite-web" |
| `#[field(pattern)]` | `regex` | "#[field(pattern)] needs the `regex` feature of siderite-web" |
| `#[field(url)]` | `url` | "#[field(url)] needs the `url` feature of siderite-web" |
| `Form`, `Multipart`, `Compression`, `App::static_files`, `siderite::cache`, ... | its feature | "cannot find" (the table above names the feature) |
| `log.json = true` | `json-logs` | a configuration error at startup |

## `siderite-cli`

| Feature | Default | Enables |
|---|---|---|
| `runtime` | yes | `run`, `check`, `routes` (always built) |
| `migrate` | via `dev`, `ai` and every engine | `migrate`, `rollback`, `showmigrations` |
| `dev` | yes | `makemigrations`, `squashmigrations`, `inspectmigrations`, `openapi export`, `dbshell`, `seed` |
| `ai` | yes | `ai init`, `ai context`, `ai dump-context` |
| `sqlite`, `postgres`, `mysql`, `mongodb` | no | the database engine (each turns on `migrate`) |
| `mcp` | no | `siderite mcp` |

`siderite new` writes `default-features = false` with `runtime` and the
chosen engine, plus a `dev` app feature that the `siderite` tool turns
on for every `cargo run` it starts. See
[Runtime and development commands](/siderite/guides/production/cli/#runtime-and-development-commands).

## Lower-level crates

The facade forwards to these; depend on them directly only when not
using `siderite-web`.

| Crate | Features (default in bold) |
|---|---|
| `siderite-core` | **`http2`**, **`orm`**, **`openapi`**, `ws`, `forms`, `multipart`, `compression`, `compression-gzip`, `compression-br`, `static-files`, `msgpack`, `task-redis`, `task-rabbitmq` |
| `siderite-validation` | **`regex`**, **`url`** |
| `siderite-config` | **`json-logs`** |
| `siderite-backends` | `sqlite-native`, `postgres-native`, `mysql-native`, `mongodb` (none by default) |
| `siderite-migrations` | **`autodetect`**, `mongodb` |

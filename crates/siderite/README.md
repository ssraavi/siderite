# siderite-web

An async-first Rust web framework with FastAPI-style routing,
Pydantic-style validation and a Django-style ORM. This is the facade
crate: it is published as `siderite-web`, its library is named
`siderite`, and it is the only framework crate most applications need.

- Handlers are plain `async fn`s. Extractors (`Path`, `Query`, `Json`,
  `Form`, headers, cookies, security schemes, dependencies) validate their
  input and document themselves.
- Invalid input is rejected with a `422` problem document (RFC 7807) that
  lists every error with its location, not just the first.
- An OpenAPI 3.1 document is generated from the handler signatures and
  served at `/openapi.json`, with Swagger UI at `/docs` and ReDoc at
  `/redoc`.
- Models are structs with `#[derive(Model)]`; queries are lazy, typed
  `QuerySet`s compiled for SQLite, PostgreSQL, MySQL or MongoDB.

**Status: alpha.** The framework, ORM, adapters and CLI workflow are
implemented and tested; public APIs may still change before 1.0. Targets
stable Rust, edition 2024, MSRV 1.100.1.

## Installation

```toml
[dependencies]
siderite-web = "0.2"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
serde = { version = "1", features = ["derive"] }
```

The dependency is named `siderite-web`, but code imports it as
`siderite`. Add [`siderite-backends`][backends] for a database and
[`siderite-cli`][cli] for `AppCli` (serve, check, migrations). The quickest
start is the CLI, which writes a ready-to-run project:

```bash
cargo install siderite-cli --features sqlite
siderite new my_api
cd my_api
siderite run
```

## Example

```rust
use siderite::prelude::*;

#[derive(Deserialize, Validate, Schema)]
struct Greeting {
    shout: Option<bool>,
}

#[derive(Serialize, Deserialize, Validate, Schema)]
struct Message {
    #[field(min_length = 1, max_length = 280)]
    message: String,
}

/// Greet somebody by name.
#[get("/hello/{name}", tag = "greetings")]
async fn hello(
    Path(name): Path<String>,
    Query(q): Query<Greeting>,
) -> PlainText<String> {
    let msg = format!("hello, {name}");
    let shout = q.shout.unwrap_or(false);
    PlainText(if shout { msg.to_uppercase() } else { msg })
}

#[post("/echo", status = 201)]
async fn echo(Json(m): Json<Message>) -> Json<Message> {
    Json(m)
}

#[tokio::main]
async fn main() -> Result<(), ServerError> {
    App::new()
        .title("Hello")
        .routes(routes![hello, echo])
        .run("127.0.0.1:8000")
        .await
}
```

Models and queries:

```rust
use siderite::prelude::*;

#[derive(Model, Serialize, Deserialize, Schema, Debug, Clone)]
#[model(table = "users", ordering = ["name"])]
pub struct User {
    #[field(primary_key, auto)]
    pub id: i64,
    #[field(max_length = 100, index)]
    pub name: String,
    pub age: Option<i32>,
    #[field(auto_now_add)]
    pub created_at: DateTime<Utc>,
}

let adults = User::objects(&db)
    .filter(User::age.ge(18).and(User::name.icontains("ann")))
    .order_by([User::created_at.desc()])
    .limit(20)
    .all()
    .await?;
```

## What the facade contains

| Path | Crate | Contents |
|---|---|---|
| `siderite::*` | [`siderite-core`][core] | `App`, routing, extractors, responses, DI, middleware, lifespan, WebSockets, SSE, background tasks, RFC 7807 errors |
| `siderite::prelude` | all | Everything a typical application imports |
| `siderite::validation` | [`siderite-validation`][validation] | `Validate`, `Dump`, constrained types, `Schema` |
| `siderite::orm` | [`siderite-orm`][orm] | `Model`, `QuerySet`, `Db`, relations, transactions; re-exports `chrono`, `uuid`, `rust_decimal` |
| `siderite::openapi` | [`siderite-openapi`][openapi] | OpenAPI 3.1 document model |
| `siderite::config` | [`siderite-config`][config] | Layered settings, `Secret` |
| `siderite::cache` | [`siderite-cache`][cache] | `Cache`, `MemoryCache`, `RouteCache` |
| macros | [`siderite-macros`][macros] | `#[get]`…`#[ws]`, `routes!`, `#[derive(Model, Validate, Schema)]`, `#[model_hooks]`, `#[receiver]` |
| `siderite::query!`… | [`siderite-sql-macros`][sql-macros] | Compile-time checked SQL |

Database adapters ([`siderite-backends`][backends]), migrations
([`siderite-migrations`][migrations]), sessions
([`siderite-sessions`][sessions]), the CLI ([`siderite-cli`][cli]) and test
helpers ([`siderite-testkit`][testkit]) are separate dependencies.

## Features

| Feature | Enables |
|---|---|
| `msgpack` | `MsgPack` and `MsgPackDump` responses |
| `task-redis` | Durable background task queue on Redis |
| `task-rabbitmq` | Durable background task queue on RabbitMQ |
| `sql-sqlite`, `sql-postgres`, `sql-mysql` | Live build-time checks of `query!` and friends; without them only the offline cache in `.siderite/` is read |

No feature is on by default.

## Documentation

- [Guides and tutorials][guides]: first app, routing, validation, ORM,
  migrations, security, deployment
- [Upgrading to 0.2][upgrading]
- [API documentation][docs]
- [Changelog][changelog]

## License

Licensed under either of [Apache License, Version 2.0][apache] or
[MIT license][mit] at your option.

[guides]: https://ssraavi.github.io/siderite/
[upgrading]: https://ssraavi.github.io/siderite/start/upgrading/
[docs]: https://docs.rs/siderite-web
[changelog]: https://github.com/ssraavi/siderite/blob/master/CHANGELOG.md
[apache]: https://github.com/ssraavi/siderite/blob/master/LICENSE-APACHE
[mit]: https://github.com/ssraavi/siderite/blob/master/LICENSE-MIT
[backends]: https://crates.io/crates/siderite-backends
[cache]: https://crates.io/crates/siderite-cache
[cli]: https://crates.io/crates/siderite-cli
[config]: https://crates.io/crates/siderite-config
[core]: https://crates.io/crates/siderite-core
[macros]: https://crates.io/crates/siderite-macros
[migrations]: https://crates.io/crates/siderite-migrations
[openapi]: https://crates.io/crates/siderite-openapi
[orm]: https://crates.io/crates/siderite-orm
[sessions]: https://crates.io/crates/siderite-sessions
[sql-macros]: https://crates.io/crates/siderite-sql-macros
[testkit]: https://crates.io/crates/siderite-testkit
[validation]: https://crates.io/crates/siderite-validation

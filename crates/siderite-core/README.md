# siderite-core

The HTTP layer of [siderite]: application builder, routing, extractors,
responses, dependency injection, middleware, lifespan, WebSockets,
server-sent events, background tasks and RFC 7807 errors.

The HTTP engine underneath is an internal detail. The public API is made
of siderite's own types and traits, and every extractor and response type
can describe itself, so the OpenAPI 3.1 operation of a route is derived
from its handler's signature.

> Applications normally depend on the facade crate
> [`siderite-web`][facade], which re-exports everything here (plus the
> route macros) under `siderite::` and `siderite::prelude`.

## Example

```rust
use siderite::http::StatusCode;
use siderite::prelude::*;

async fn list_users() -> Json<Vec<String>> {
    Json(vec!["ann".into()])
}

async fn create_user(Json(name): Json<String>) -> Json<String> {
    Json(name)
}

#[tokio::main]
async fn main() -> Result<(), ServerError> {
    App::new()
        .title("Users")
        .version("1.0.0")
        .route(
            "/users",
            post(create_user)
                .status(StatusCode::CREATED)
                .tag("users")
                .get(list_users)
                .summary("List users"),
        )
        .request_id()
        .request_logging()
        .run("0.0.0.0:8000")
        .await
}
```

With the facade, the route attributes do the same:
`#[post("/users", status = 201, tag = "users")]` on the handler and
`App::new().routes(routes![create_user, list_users])`.

## What is included

**Routing.** `get`, `post`, `put`, `patch`, `delete`, `head`, `options`
build a `MethodRouter`; metadata builders (`summary`, `description`, `tag`,
`operation_id`, `deprecated`, `hidden`, `status`, `response_model`) feed
the OpenAPI document. Path templates use `{name}` and `{*rest}`.
`App::mount("/api/v1", child)` nests applications. Duplicate routes,
duplicate operation ids and bad paths are rejected when the app is built.

**Extractors.** `Path<T>`, `Query<T>`, `Json<T>`, `Form<T>`,
`Multipart`, `State<T>`, `Depends<T>`, `Provided<T>`, `Header<H>`,
`Cookies`, `WebSocketUpgrade`, `RawRequest`, and security schemes
(`HttpBearer`, `HttpBasic`, `ApiKey<S>`, `OAuth2PasswordBearer<S>`,
`Security<T, S>`). Body and query extractors run the
[validation][validation] pipeline; failures become a `422` listing every
error. `Option<T>` makes most extractors optional.

**Responses.** `Json<T>` (serialized through `Dump`), `JsonDump<T>`,
`PlainText`, `Html`, `NoContent`, `Redirect`, `WithStatus`,
`WithHeaders`, `WithCookies`, `StreamingResponse`, `FileResponse`,
`Sse`, `Cached` and, with the `msgpack` feature, `MsgPack` /
`MsgPackDump`. `App::static_files` and `App::spa` serve a directory.

**Errors.** `ApiError` and `ApiResult<T>` produce
`application/problem+json` documents. Internal error details are logged,
never returned to the client.

**Dependency injection.** `Dependency` types resolve once per request
(cached, cycle-checked) and may depend on each other. `App::provide`
shares application-scoped values; `App::override_dependency` and
`override_value` replace them in tests. Teardowns run after the response
is produced.

**Middleware.** `App::layer` takes any `tower::Layer`;
`middleware::from_fn` builds one from a function. Built-ins: `cors`,
`compression` (gzip, brotli), `csrf_origin`, `trusted_hosts`,
`https_redirect`, `request_id`, `request_logging`, `timeout`,
`concurrency_limit`, `body_limit` and `rate_limit`. Request logging never
records headers, query strings or bodies.

**Lifespan.** `on_startup` / `on_shutdown` hooks, `lifespan_resource`
values with teardown, graceful shutdown on Ctrl-C and SIGTERM with a
shared deadline (`shutdown_timeout`), server limits for sockets, HTTP/2
streams and WebSocket upgrades, and a `Readiness` extractor. Opt-in
probe routes: `health::liveness("/livez")` and
`health::readiness("/readyz", checks)` with bounded, cached checks such
as `sql_check(db)`.

**Background tasks.** `BackgroundTasks` runs bounded, process-local work
after a successful response; shutdown drains it. Durable queues on Redis
(`task-redis`) and RabbitMQ (`task-rabbitmq`) implement the `Task` /
`TaskQueue` traits with acknowledgement and retry.

## Features

| Feature | Enables |
|---|---|
| `msgpack` | MessagePack responses |
| `task-redis` | `background::redis::RedisTaskQueue` (TLS via `rediss://`) |
| `task-rabbitmq` | `background::rabbitmq::RabbitMqTaskQueue` (TLS via `amqps://`) |

## Documentation

- Guides: [routing], [extractors], [dependency injection][di],
  [middleware and lifespan][middleware], [errors], [security],
  [background tasks][tasks], [OpenAPI][openapi-guide]
- [API documentation][docs]
- [Changelog][changelog]

## License

Licensed under either of [Apache License, Version 2.0][apache] or
[MIT license][mit] at your option.

[siderite]: https://github.com/ssraavi/siderite
[facade]: https://crates.io/crates/siderite-web
[validation]: https://ssraavi.github.io/siderite/guides/http/validation/
[routing]: https://ssraavi.github.io/siderite/guides/http/routing/
[extractors]: https://ssraavi.github.io/siderite/guides/http/extractors/
[di]: https://ssraavi.github.io/siderite/guides/http/di/
[middleware]: https://ssraavi.github.io/siderite/guides/http/middleware/
[errors]: https://ssraavi.github.io/siderite/guides/http/errors/
[security]: https://ssraavi.github.io/siderite/guides/http/security/
[tasks]: https://ssraavi.github.io/siderite/guides/http/background-tasks/
[openapi-guide]: https://ssraavi.github.io/siderite/guides/http/openapi/
[docs]: https://docs.rs/siderite-core
[changelog]: https://github.com/ssraavi/siderite/blob/master/CHANGELOG.md
[apache]: https://github.com/ssraavi/siderite/blob/master/LICENSE-APACHE
[mit]: https://github.com/ssraavi/siderite/blob/master/LICENSE-MIT

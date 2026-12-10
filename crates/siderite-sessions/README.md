# siderite-sessions

Cookie sessions and CSRF tokens for [siderite] applications.

This crate is an adapter: it owns cookie mechanics, session id
generation and rotation, expiry and CSRF tokens, and nothing about
identity. Users, login flows and password storage stay in your
application, which calls `Session::login` once it has authenticated
someone. It is not re-exported by the facade crate, so add it alongside
[`siderite-web`][facade].

## Installation

```toml
[dependencies]
siderite-web = "0.2"
siderite-sessions = "0.2"
# With Redis-backed sessions:
# siderite-sessions = { version = "0.2", features = ["redis"] }
```

## Example

```rust
use siderite::prelude::*;
use siderite_sessions::{
    MemoryStore, Session, SessionConfig, SessionLayer,
};

async fn login(session: Session) -> &'static str {
    // ...authenticate the user first...
    session.login("ada");
    "welcome"
}

async fn me(session: Session) -> String {
    session.user().unwrap_or_else(|| "anonymous".into())
}

let store = MemoryStore::default();
let config = SessionConfig::new().csrf_key(csrf_key_bytes);
let layer = SessionLayer::new(store, config)?;

App::new()
    .route("/login", post(login))
    .route("/me", get(me))
    .layer(layer)
    .run("0.0.0.0:8000")
    .await?;
```

## The `Session` extractor

| Method | Does |
|---|---|
| `get::<T>(key)` / `insert(key, value)` / `remove(key)` | JSON values stored in the session |
| `login(user)` | Log a user in and rotate the session id (defeats session fixation) |
| `user()` | The logged-in user, if any |
| `logout()` | Delete the session and expire the cookie |
| `rotate()` | New id, same data; use on any privilege change |
| `csrf_token()` | HMAC-SHA256 token bound to the session id |
| `verify_csrf(token)` | Constant-time token check |

Changes are written back by `SessionLayer` when the request ends.

## Secure defaults

`SessionConfig::new()` issues a `__Host-session` cookie that is
`HttpOnly`, `Secure`, `Path=/`, has no `Domain` and is `SameSite=Lax`,
with a 30 minute idle timeout, a 12 hour absolute lifetime and a 2 second
bound on every store call. Builders change each of these (`cookie_name`,
`same_site`, `idle_timeout`, `absolute_lifetime`, `write_interval`,
`store_timeout`, `csrf_key`, `csrf_header`). `insecure_development()`
drops `Secure` for plain-HTTP development and is never inferred.

Stores only ever see the SHA-256 hex of a session id (`id_hash`), never
the id itself.

## CSRF

Pair sessions with the `CsrfOrigin` middleware from `siderite-core`
(`App::csrf_origin`), which rejects cross-site unsafe requests by
`Sec-Fetch-Site`, `Origin` and `Referer`. Add a CSRF token for HTML forms
and whenever the cookie is `SameSite=None`; in that case the layer checks
the token header (`x-csrf-token` by default) itself.

## Stores

| Store | Feature | Notes |
|---|---|---|
| `MemoryStore` | default | Process-local, bounded; `sweep()` removes expired sessions |
| `CacheStore` | `cache` | Any `siderite_cache::Cache` |
| `CacheStore` on `RedisCache` | `redis` | Shared across processes |

Implement `SessionStore` for any other storage.

## Documentation

- [Security guide: browser sessions and CSRF][guide]
- [API documentation][docs]
- [Changelog][changelog]

## License

Licensed under either of [Apache License, Version 2.0][apache] or
[MIT license][mit] at your option.

[siderite]: https://github.com/ssraavi/siderite
[facade]: https://crates.io/crates/siderite-web
[guide]: https://ssraavi.github.io/siderite/guides/http/security/#browser-sessions-and-csrf
[docs]: https://docs.rs/siderite-sessions
[changelog]: https://github.com/ssraavi/siderite/blob/master/CHANGELOG.md
[apache]: https://github.com/ssraavi/siderite/blob/master/LICENSE-APACHE
[mit]: https://github.com/ssraavi/siderite/blob/master/LICENSE-MIT

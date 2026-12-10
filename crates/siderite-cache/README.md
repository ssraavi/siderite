# siderite-cache

Cache backends and HTTP response caching for [siderite] applications: a
small async `Cache` trait, an in-process LRU (`MemoryCache`), a Redis
cache (`RedisCache`, feature `redis`) and `RouteCache`, a `tower` layer
that caches `GET` and `HEAD` responses.

Re-exported by the facade crate [`siderite-web`][facade] as
`siderite::cache`.

## Example

```rust
use siderite_cache::{Cache, CacheExt, MemoryCache};
use std::time::Duration;

let cache = MemoryCache::new(1024);

cache.set("greeting", b"hello".to_vec(), None).await?;
cache.set_json("n", &7u32, Some(Duration::from_secs(60))).await?;
assert_eq!(cache.get_json::<u32>("n").await?, Some(7));

// Read through: run the closure on a miss and store its result.
let stats: Stats = cache
    .get_or_set("stats", Some(Duration::from_secs(60)), || async {
        Ok(compute_stats().await)
    })
    .await?;
```

## The `Cache` trait

| Method | Behaviour |
|---|---|
| `get(key)` | `Option<Vec<u8>>`; expired entries count as missing |
| `set(key, value, ttl)` | Store bytes; `None` keeps the entry until evicted |
| `set_if_absent(key, value)` | Atomic creation |
| `set_if_absent_with_ttl(key, value, ttl)` | Atomic expiring creation (one `SET NX PX` on Redis) |
| `delete(key)` | `true` when an entry was removed |
| `increment(key, by)` | Redis `INCRBY` semantics |
| `clear()` | Remove every entry (Redis: only this cache's key prefix) |

`CacheExt` adds `get_json`, `set_json` and `get_or_set` to every
`Cache`. Implement `Cache` for your own store to plug it in.

## Backends

- **`MemoryCache::new(capacity)`**: in-process LRU with per-entry TTL,
  bounded to `capacity` entries.
- **`RedisCache`** (feature `redis`): `RedisCache::connect(url)`, or
  `RedisCache::new(store)` on a `siderite_backends::redis::RedisStore`.
  Uses the store's key prefix and native TTLs. Add `tls` for `rediss://`.

## Route caching

Caching is **opt-in**. With the layer on the whole app, only responses
marked `Cache-Control: public` are stored; `Cached::public(ttl, ..)`
sets that header:

```rust
use siderite::cache::{MemoryCache, RouteCache};
use siderite::prelude::*;
use std::time::Duration;

#[get("/items")]
async fn list_items() -> Cached<Json<Vec<Item>>> {
    Cached::public(Duration::from_secs(60), Json(load_items().await))
}

let app = App::new()
    .routes(routes![list_items, me]) // `me` is never stored
    .layer(
        RouteCache::new(MemoryCache::new(1024))
            .max_body_bytes(256 * 1024),
    );
```

On a single route, `default_ttl` caches every response of that route
without the `public` marker:

```rust
let cached = RouteCache::new(cache.clone())
    .default_ttl(Duration::from_secs(30));
let app = App::new().route("/stats", get(stats).layer(cached));
```

- **Key**: method, scheme, `Host`, path and query, `Accept` and
  `Accept-Encoding`, length-prefixed so virtual hosts sharing one cache
  never see each other's responses.
- **Stored only when** the status is `200`, there is no `Set-Cookie`,
  `Cache-Control` allows it, `Vary` names only `Accept` or
  `Accept-Encoding`, and the body is at most `max_body_bytes` (1 MiB by
  default).
- **Bypass**: requests carrying credentials (`Authorization`, `Cookie`,
  API keys, session or token headers) are neither answered from nor
  stored in the cache. Streaming bodies pass through untouched.
- **Invalidation**: successful unsafe requests (`POST`, `PUT`, `PATCH`,
  `DELETE`) rotate the target's generation, so stale entries are never
  served again; `invalidate_target` does the same after other writes.
- **Bounded**: each namespace admits a limited number of new targets per
  `generation_ttl` window, so unique query strings cannot grow the store
  without limit.
- Every response through the layer gets `x-cache: hit` or `miss`.
  Backend errors fail open: the request is served from the origin.

## Features

| Feature | Enables |
|---|---|
| `redis` | `RedisCache` |
| `tls` | Redis over TLS |

## Documentation

- [Cache guide][guide]
- [API documentation][docs]
- [Changelog][changelog]

## License

Licensed under either of [Apache License, Version 2.0][apache] or
[MIT license][mit] at your option.

[siderite]: https://github.com/ssraavi/siderite
[facade]: https://crates.io/crates/siderite-web
[guide]: https://ssraavi.github.io/siderite/guides/production/cache/
[docs]: https://docs.rs/siderite-cache
[changelog]: https://github.com/ssraavi/siderite/blob/master/CHANGELOG.md
[apache]: https://github.com/ssraavi/siderite/blob/master/LICENSE-APACHE
[mit]: https://github.com/ssraavi/siderite/blob/master/LICENSE-MIT

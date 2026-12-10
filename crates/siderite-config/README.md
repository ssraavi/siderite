# siderite-config

Layered configuration for [siderite] applications, built on
[figment]. It loads a typed `Settings` value (application, server,
databases, cache, logging) from defaults, TOML files and the environment,
keeps secrets out of logs, and installs tracing.

Re-exported by the facade crate [`siderite-web`][facade] as
`siderite::config`; it also works on its own.

## Example

```rust
use siderite_config::{ConfigBuilder, load};

// siderite.toml (optional) + SIDERITE_* + DATABASE_URL / ADDR
let settings = load()?;

let settings = ConfigBuilder::new()
    .file("config/app.toml")
    .env_prefix("MYAPP_")
    .set("app.debug", true)
    .build()?;

println!("listening on {}", settings.server.addr);
if let Some(db) = settings.databases.get("default") {
    let url: &str = db.url.expose(); // Debug/Display print [REDACTED]
}
```

## Sources and precedence

Lowest to highest:

1. compiled defaults
2. TOML files (`file` for a required file, `file_optional` for an
   optional one)
3. the environment
4. programmatic overrides (`set`), which always win

Environment keys use `__` for nesting once the prefix is stripped:
`SIDERITE_DATABASES__ANALYTICS__URL` sets `databases.analytics.url`.
The unprefixed aliases `DATABASE_URL` (`databases.default.url`) and
`ADDR` (`server.addr`) are also read; prefixed keys win over them.

`extract::<T>()` deserializes the same merged tree into your own type, so
application-specific sections can sit next to the built-in ones.
`explain()` reports which source set each key.

## `Settings`

```toml
secret_key = "change-me"

[app]
name = "blog"          # default "siderite"
debug = false

[server]
addr = "0.0.0.0:8080"  # default "127.0.0.1:8000"

[databases.default]
url = "postgres://app:pw@db/app"
max_connections = 10

[databases.analytics]
url = "sqlite://analytics.db"

[cache]
url = "redis://cache:6379/0"
max_entries = 1024

[log]
level = "info"
json = false
```

## Secrets

Database URLs, `cache.url` and `secret_key` are `Secret<String>`:

- `Debug` and `Display` print `[REDACTED]`; call `expose()` to read the
  value.
- There is no `Serialize` implementation, so a secret cannot be written
  back out by accident.
- `ConfigError` messages never include the value of a secret-looking key
  (`url`, `password`, `token`, `secret_key`, `api_key`, ...).

## Tracing

`init_tracing(&settings.log)` installs a `tracing` subscriber. `RUST_LOG`
overrides `log.level`, and `log.json` selects JSON output.

## Documentation

- [Configuration guide][guide]
- [Observability guide][observability]
- [API documentation][docs]
- [Changelog][changelog]

## License

Licensed under either of [Apache License, Version 2.0][apache] or
[MIT license][mit] at your option.

[siderite]: https://github.com/ssraavi/siderite
[figment]: https://docs.rs/figment
[facade]: https://crates.io/crates/siderite-web
[guide]: https://ssraavi.github.io/siderite/guides/production/config/
[observability]: https://ssraavi.github.io/siderite/guides/production/observability/
[docs]: https://docs.rs/siderite-config
[changelog]: https://github.com/ssraavi/siderite/blob/master/CHANGELOG.md
[apache]: https://github.com/ssraavi/siderite/blob/master/LICENSE-APACHE
[mit]: https://github.com/ssraavi/siderite/blob/master/LICENSE-MIT

---
title: Binary size
description: What makes a siderite binary large, how to keep only what the app uses, and static musl builds.
---

A siderite application is one executable. Its size comes from three
places: the release profile, the `siderite-web` and `siderite-cli`
features the app turns on, and the database drivers it links. A new
project from `siderite new` already gets all three right; this page
explains the knobs for existing apps and for going further.

## What the examples weigh

Stripped release binaries on x86-64 Linux, measured by
`scripts/size-report.sh` (each example built the way a user's app is):

| App | 0.2 defaults | 0.3 |
|---|---|---|
| `hello_world` (no database) | 9.21 MiB | 2.33 MiB |
| `todo_sqlite` (bundled SQLite) | 9.92 MiB | 6.01 MiB |
| `blog_postgres` | 13.54 MiB | 6.53 MiB |
| `todo_mongo` | 19.09 MiB | 10.07 MiB |

CI fails when a stripped size differs from `benchmarks/size-baseline.json`
by more than 5%. When an example shrinks by more than 5%, update the
baseline with a fresh report from x86-64 Linux.

## 1. The release profile

`lto = "fat"`, `codegen-units = 1` and `strip = "symbols"` remove the
framework code an app never calls and the symbol table. This is the
biggest single step (about a quarter of hello world). See
[Deploying and release builds](/siderite/guides/production/deploying/)
for the table, the optional `opt-level = "z"` and `panic = "abort"`, and
what they cost; `siderite doctor` warns (`doctor.W007`) when the profile
is missing.

## 2. Framework features

Turn off what the app does not use. A project without a database:

```toml
[dependencies]
siderite-web = { version = "0.3", default-features = false, features = ["http2", "openapi"] }
siderite-cli = { version = "0.3", default-features = false, features = ["runtime"] }
```

`siderite new --database none` writes exactly this. With a database,
add `"orm"` to `siderite-web` and the engine to `siderite-cli`
(`"sqlite"`, `"postgres"`, `"mysql"` or `"mongodb"`), which also brings
the migration commands. Everything else (`ws`, `forms`, `multipart`,
`compression`, `static-files`, `cache`, `json-logs`, ...) is opt-in; the
[Feature flags](/siderite/reference/features/) reference lists what each
one enables and pulls in. `siderite check` and `siderite doctor` warn
(`features.W001`) when the code uses a feature the manifest leaves off.

What the features save on hello world, measured one step at a time:

| Step | Stripped |
|---|---|
| 0.2 defaults, release profile | 6.67 MiB |
| SQLite no longer compiled in | 4.34 MiB |
| Development commands behind `dev` | 3.22 MiB |
| Migration runner only with a database | 2.33 MiB |

Turning `http2` off saves another 0.36 MiB (an `api` project without a
database: 2.86 MiB with it, 2.50 MiB without).

`http2` stays on by default: HTTP/2 matters behind most proxies and for
browsers opening several streams. Turn it off only when a proxy in front
speaks HTTP/1.1 to the app anyway.

Link-time optimisation already drops features an app enables but never
calls, so a stray feature costs build time more than size. The database
driver is different: its code is reached from the connection URL at run
time, so every enabled engine is linked in full. Enable only the engines
the app connects to.

## 3. Static builds with musl

A fully static binary runs on any x86-64 or arm64 Linux, including
`scratch` and distroless images. siderite uses rustls (no OpenSSL), so a
musl build needs only the musl C toolchain for the few C dependencies
(`ring`, bundled SQLite):

```bash
rustup target add x86_64-unknown-linux-musl
sudo apt-get install musl-tools        # provides musl-gcc
siderite build --release --target x86_64-unknown-linux-musl
```

The binary lands in `target/x86_64-unknown-linux-musl/release/` and
`file` reports it as `static-pie linked`. An `api` project without a
database builds to about 3.0 MiB this way, and 6.2 MiB with bundled
SQLite.

musl's memory allocator is slower than glibc's under many threads. For a
busy server, measure with your own load test; if allocation shows up,
set a global allocator such as `mimalloc` in `main.rs`:

```rust
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;
```

A minimal container image then needs nothing but the binary, the
settings and the migrations:

```dockerfile
FROM scratch
COPY target/x86_64-unknown-linux-musl/release/myapp /myapp
COPY siderite.toml /siderite.toml
COPY migrations /migrations
ENTRYPOINT ["/myapp"]
CMD ["run"]
```

Add CA certificates (for example from `gcr.io/distroless/static`) when
the app makes outgoing TLS connections that verify against the system
store.

## Finding what is large

```bash
cargo install cargo-bloat
cargo bloat --release --crates -n 20
```

`--crates` groups the `.text` section by crate; `--filter CRATE` lists
the functions of one crate. In the repository,
`scripts/size-report.sh --top 20` prints the same table for every
example.

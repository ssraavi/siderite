---
title: Deploying and release builds
description: The release profile siderite new writes, optional size settings, and what each one costs.
---

Build the binary you deploy with `siderite build --release` (or
`cargo build --release`). Copy the executable and `siderite.toml` to the
server, or configure it with `SIDERITE_*` variables. For a database-backed
app, also copy the `migrations/` directory and run `./myapp migrate`.
Start the app with `./myapp run`.

## The release profile

`siderite new` writes this profile into the new project's `Cargo.toml`:

```toml
[profile.release]
lto = "fat"
codegen-units = 1
strip = "symbols"
```

| Setting | Effect |
|---|---|
| `lto = "fat"` | Optimises across crates and drops the framework code the app never calls. Slower release builds, no runtime cost. |
| `codegen-units = 1` | Lets LTO see the whole crate at once: smaller and usually faster code, slower builds. |
| `strip = "symbols"` | Removes the symbol table. Panic messages keep their text; backtraces lose function names. |

Together they take the hello-world app from about 9.7 MB to about 7.0 MB
stripped size on x86-64 Linux (`scripts/size-report.sh` in the
repository measures the examples). Debug builds and `cargo test` are not
affected.

Only the workspace root's profile applies. If a setting is missing or
differs from the recommended profile, `siderite doctor` warns
(`doctor.W007`) and prints the table to add.

## Optional settings

These shrink the binary further but change behaviour, so they are not in
the default profile:

```toml
[profile.release]
opt-level = "z"   # or "s": optimise for size, not speed
panic = "abort"   # no unwinding
```

- `opt-level = "z"` often saves another 10–30% but costs throughput on
  hot paths (JSON, validation, the ORM). Measure with your own load test
  first.
- `panic = "abort"` removes the unwinding tables. With unwinding, a panic
  in a handler fails only the request (or connection) it ran on; with
  `abort` the whole process exits, dropping every request in flight. Use
  it only where a supervisor restarts the process and that is
  acceptable.

## Keeping symbols for profiling

To profile a release build, override the strip setting for one build
without editing the manifest:

```bash
CARGO_PROFILE_RELEASE_STRIP=none CARGO_PROFILE_RELEASE_DEBUG=1 \
  siderite build --release
```

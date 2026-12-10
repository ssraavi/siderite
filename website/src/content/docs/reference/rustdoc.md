---
title: API rustdoc
description: Hosted rustdoc for every workspace crate.
---

Every public item is documented. CI builds rustdoc with
`RUSTDOCFLAGS='-D warnings'` and publishes it next to this site.

**Crate rustdoc:** [siderite API](/siderite/api/siderite/) (generated on deploy).

The hosted rustdoc follows `master`. For a released version, use docs.rs,
which builds every crate with all features enabled.

| Crate | `master` | Released (docs.rs) |
|---|---|---|
| `siderite-web` (`siderite`) | [/api/siderite/](/siderite/api/siderite/) | [siderite-web](https://docs.rs/siderite-web) |
| `siderite-core` | [/api/siderite_core/](/siderite/api/siderite_core/) | [siderite-core](https://docs.rs/siderite-core) |
| `siderite-validation` | [/api/siderite_validation/](/siderite/api/siderite_validation/) | [siderite-validation](https://docs.rs/siderite-validation) |
| `siderite-orm` | [/api/siderite_orm/](/siderite/api/siderite_orm/) | [siderite-orm](https://docs.rs/siderite-orm) |
| `siderite-backends` | [/api/siderite_backends/](/siderite/api/siderite_backends/) | [siderite-backends](https://docs.rs/siderite-backends) |
| `siderite-macros` | [/api/siderite_macros/](/siderite/api/siderite_macros/) | [siderite-macros](https://docs.rs/siderite-macros) |
| `siderite-sql-macros` | [/api/siderite_sql_macros/](/siderite/api/siderite_sql_macros/) | [siderite-sql-macros](https://docs.rs/siderite-sql-macros) |
| `siderite-openapi` | [/api/siderite_openapi/](/siderite/api/siderite_openapi/) | [siderite-openapi](https://docs.rs/siderite-openapi) |
| `siderite-migrations` | [/api/siderite_migrations/](/siderite/api/siderite_migrations/) | [siderite-migrations](https://docs.rs/siderite-migrations) |
| `siderite-config` | [/api/siderite_config/](/siderite/api/siderite_config/) | [siderite-config](https://docs.rs/siderite-config) |
| `siderite-cache` | [/api/siderite_cache/](/siderite/api/siderite_cache/) | [siderite-cache](https://docs.rs/siderite-cache) |
| `siderite-sessions` | [/api/siderite_sessions/](/siderite/api/siderite_sessions/) | [siderite-sessions](https://docs.rs/siderite-sessions) |
| `siderite-cli` | [/api/siderite_cli/](/siderite/api/siderite_cli/) | [siderite-cli](https://docs.rs/siderite-cli) |
| `siderite-testkit` | [/api/siderite_testkit/](/siderite/api/siderite_testkit/) | [siderite-testkit](https://docs.rs/siderite-testkit) |

Build it locally:

```bash
cargo doc --workspace --no-deps --all-features --open
```

On this GitHub Pages site the same output is copied to `/api/` after the
Starlight build. The rustdoc pages are not in the Starlight sidebar; they
use rustdoc’s own navigation.

## See also

- [Crate map](/siderite/reference/crates/)
- [Prelude](/siderite/reference/prelude/)

---
title: Releasing
description: Release checklist and crate publish order.
---

## Checklist

1. Run the gates: `cargo fmt --check`,
   `cargo clippy --workspace --all-targets --all-features -- -D warnings`,
   `cargo test --workspace --all-features`,
   `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features`.
2. Run the live-database suites against `docker-compose.yml` (see
   [Testing](/siderite/guides/production/testing/)).
3. Check the MSRV: `cargo +1.100.1 check --workspace --all-features --all-targets`.
4. Run `cargo deny check`.
5. Move the `[Unreleased]` section of `CHANGELOG.md` under the new version
   and bump `workspace.package.version` plus the `version` of every internal
   dependency in the root `Cargo.toml`.
6. Push the tag `vX.Y.Z` (or dispatch `.github/workflows/release.yml`
   from `master` with **release** checked). The workflow re-runs CI,
   publishes prebuilt CLI archives, creates the GitHub release, and
   publishes the crates to crates.io in the order below after approval.

## Publish order

Each crate depends only on crates listed before it (normal dependencies):

1. `siderite-config`
2. `siderite-macros`
3. `siderite-validation`
4. `siderite-openapi`
5. `siderite-orm`
6. `siderite-backends`
7. `siderite-sql-macros`
8. `siderite-core`
9. `siderite-migrations`
10. `siderite-cache`
11. `siderite-sessions`
12. `siderite-cli`
13. `siderite-testkit`
14. `siderite-web`

`siderite-bench` and the examples are `publish = false`.

Several crates use `siderite-testkit` (and `siderite-cli` uses `siderite-web`)
as a path-only dev-dependency while those crates depend on them. Cargo strips
path-only dev-dependencies from published manifests when packaging.

## Publishing an existing tag

If the release went out but publishing failed, run **Actions → Release →
Run workflow** on `master` with **publish_tag** checked. It waits for CI on
`master`, then publishes the existing tag's sources with `master`'s publish
script, skipping crates already uploaded.

## See also

- [Development](/siderite/contributing/development/)
- [Crate map](/siderite/reference/crates/)

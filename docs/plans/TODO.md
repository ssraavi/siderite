# Pending work

Updated: 2026-12-09. Every open item the repository documents name, with
its source. Tick an item here when its source document is updated too.

## Verification

- [ ] **bson 3 breaking change (#57).** Confirm `Backend::mongo_query` and
  `mongo_command` callers build against bson 3 (`mongodb::bson`
  re-export or `bson = "3"`), run the live MongoDB suites, and confirm
  the CHANGELOG entry covers the migration. Also confirm the explicit
  `serde_json` `preserve_order` (JSON objects keep declaration order in
  every build) is intended. Source: CHANGELOG.md, Unreleased.

## Release and distribution

- [ ] **Distribution:** signed and notarized macOS builds, Windows
  binaries, and an advertised list of supported operating systems.
  Source: README.md, Roadmap, "Still open".
- [ ] **README status is stale:** it still says the tagged release and
  crates.io publishing are pending and lists only Apple silicon binaries
  (v0.1.0 shipped Linux musl and macOS binaries), and lists durable
  queues as deferred although #41 added them. CHANGELOG.md has no entry
  for #41 either. Source: README.md, Status and Roadmap.
- [ ] **Installing the CLI** still needs `cargo install siderite-cli`
  where no prebuilt binary exists. Source: docs/JOURNEY.md, Product gaps.

## ORM and backends

Source: docs/BACKENDS.md, Deferred.

- [ ] Reverse foreign-key and many-to-many `prefetch_related`.
- [ ] Multi-hop `prefetch_related`.
- [ ] Window frames (`ROWS BETWEEN ..`).
- [ ] `INNER JOIN` for non-null foreign keys.
- [ ] `ArrayAgg` on MySQL.
- [ ] Unbounded scalar subqueries and grouped windows on MongoDB.

## Validation and serialization

Source: docs/VALIDATION.md, Deferred; docs/PYDANTIC_EQUIVALENCE.md.

- [ ] `exclude_unset`.
- [ ] `wrap` and `plain` validator modes.
- [ ] MessagePack output.
- [x] Different validation and serialization aliases on one field.

## Reliability and benchmarks

Source: docs/OPTIMIZATION_PROGRESS.md.

- [ ] G14 migration recovery: generated-DDL/history boundaries.
- [ ] Benchmark acceptance: pool warm-up coverage, correctness sampling
  across the full database/workload matrix, physical-pool settings
  coverage, fairness/provenance matrix, reset/cancellation/count checks
  on PostgreSQL, MySQL and MongoDB, and the full workload/durability
  matrix.
- [ ] Fix the links to `INSERT_OPTIMIZATION_PLAN_2.md`,
  `INSERT_OPTIMIZATION_PLAN_3.md` and `FRAMEWORK_GAP_CLOSURE_PLAN.md`,
  which are not in the repository (also linked from docs/MIGRATIONS.md).

## Deferred design scope

Not release commitments; each needs its own design first. Source:
docs/plans/CLI_AI_ROADMAP.md, section 5; README.md, Roadmap.

- [ ] YAML export.
- [ ] Client SDK generation.
- [ ] MCP write tools.
- [ ] Studio.
- [ ] Storage adapters.
- [ ] Multi-tenancy.

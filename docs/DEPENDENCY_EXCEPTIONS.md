# Dependency exposure decisions

## RUSTSEC-2026-0543: chrono (unmaintained)

Last reviewed 2026-12-06. Backend and release maintainers review this
exception on relevant lockfile or call-path changes and before each release.

[RustSec](https://rustsec.org/advisories/RUSTSEC-2026-0543.html) marks
chrono unmaintained; all versions are affected and no patched release is
listed. The advisory reports no vulnerability. It means future defects,
security defects included, may go unfixed. It suggests jiff or time.

Exposure: chrono is public API. `siderite::orm` re-exports `chrono`, the
prelude exports `DateTime` and `Utc`, and ORM date, time and timestamp
fields are chrono types. tokio-postgres encodes and decodes them through
its `with-chrono-0_4` feature; the MongoDB and MySQL codecs and the
migration recorder use them as well. Chrono handles untrusted
input: serde deserialization of request date fields, ORM text-to-date
conversion, and pagination cursor tokens, whose timestamp and date values
`cursor/token.rs` range-checks through chrono's checked constructors.

Keep the cargo-deny exception for this advisory ID during the migration.
A Chrono vulnerability advisory still fails cargo-deny and requires its
own review. Revisit the exception if a new call path accepts untrusted
input through Chrono.

### Pre-1.0 migration

Target the next 0.x release that can change the ORM's public types. The
backend and release maintainers own the cutover and require its completion
before tagging 1.0.

1. Prototype `time` 0.3 as the replacement. It is already in the lockfile
   and the locked tokio-postgres 0.7.18 and postgres-types 0.2.14 expose
   `with-time-0_3`. Map UTC instants to `OffsetDateTime` normalized to
   UTC, dates to `Date`, and clock times to `Time`. With only `serde`,
   these types serialize as tuples. Compare `serde-human-readable` and
   explicit serializers against the existing ISO date and time strings and
   RFC 3339 timestamps emitted by `Value` and public structs. `Date`
   defaults to years −9999 through 9999, a narrower range than Chrono.
   Evaluate `large-dates` using the ORM's existing date range and the
   PostgreSQL driver conversions. If compatibility tests fail, evaluate
   Jiff with the locked driver's `with-jiff-0_2` feature or coordinate a
   driver upgrade for the Jiff 1.x version already used by rmcp.
   [time feature flags](https://docs.rs/crate/time/0.3.55/features) ·
   [time date range](https://docs.rs/time/0.3.55/time/struct.Date.html)
2. Change the ORM re-export, prelude, `Value`, field conversions and SQL
   macro output together in one 0.x release. Migrate the native SQL and
   MongoDB codecs, migration recorder, examples and fixtures, and document
   the old-to-new type and constructor mappings in the release notes.
3. Verify compatibility against existing serialized payloads, persisted
   database values and pagination cursor tokens. Preserve UTC semantics,
   cursor tags and units, and each backend's precision. Test pre-epoch
   values, fractional seconds, and nulls. Include golden JSON and cursor
   fixtures from Chrono and round-trip PostgreSQL dates beyond years ±9999.
   Check cursor date and timestamp bounds so previously valid cursors
   still decode and out-of-range values still return a checked error.
   Document deliberate compatibility breaks and the required data or client
   migration before releasing.
4. Switch tokio-postgres off `with-chrono-0_4` and remove workspace Chrono
   dependencies as the callers move. The current lock resolves Chrono
   0.4.45 through workspace dependencies and postgres-types. Locked rmcp
   3.12.1 with default features disabled and schemars 1.2.2 already resolve
   without Chrono. Keep MCP enabled in the audit and recheck rmcp and
   schemars feature unification on upgrades.
   [tokio-postgres 0.7.18](https://docs.rs/crate/tokio-postgres/0.7.18/features) ·
   [rmcp Chrono features](https://docs.rs/rmcp/3.12.1/rmcp/#building-without-chrono)
5. Regenerate the lockfile. Verify that
   `cargo tree --locked --workspace --all-features --target all -i chrono`
   reports no matching package and that `Cargo.lock` has no Chrono entry.
   Run the workspace tests, including typed SQL and live backend tests,
   with MCP and the native database features covered. Remove the ignore
   and run the same cargo-deny check used by CI before tagging 1.0.

If the advisory is withdrawn or Chrono maintenance resumes earlier,
review the exception for removal immediately.

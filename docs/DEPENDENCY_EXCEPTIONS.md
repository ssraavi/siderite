# Dependency exposure decisions

## RUSTSEC-2026-0543: chrono (unmaintained)

Reviewed: 2026-11-29. Locked packages: chrono 0.4.45, sqlx-core 0.9.1,
sqlx-mysql 0.9.1, sqlx-postgres 0.9.1, sqlx-sqlite 0.9.1, rmcp 3.10.0,
schemars 1.2.2. Responsible role: backend/release maintainers; no named
assignee is recorded. Review on every relevant lockfile/callpath change and
before a release.

[RustSec](https://rustsec.org/advisories/RUSTSEC-2026-0543.html) marks
chrono unmaintained; all versions are affected and no patched release is
listed. The advisory reports no vulnerability. It means future defects,
security defects included, may go unfixed. It suggests jiff or time.

Exposure: chrono is public API. `siderite::orm` re-exports `chrono`, the
prelude exports `DateTime` and `Utc`, and ORM date, time and timestamp
fields are chrono types. SQLx encodes and decodes them through its `chrono`
feature; the MongoDB and native MySQL codecs and the migration recorder use
them as well. rmcp, behind the CLI `mcp` feature, and its schemars
dependency require chrono independently. Chrono does handle untrusted
input: serde deserialization of request date fields, ORM text-to-date
conversion, and pagination cursor tokens, whose timestamp and date values
`cursor/token.rs` range-checks through chrono's checked constructors.

Decision: retain the narrow cargo-deny exception. Replacing chrono changes
the public ORM and prelude API, and would not remove it from the graph
while the locked SQLx, rmcp and schemars require it. The ignore covers this
advisory ID only: a chrono vulnerability advisory still fails cargo-deny
and needs its own review instead of broadening this exception.

Exit condition: remove the exception if the advisory is withdrawn or
chrono is maintained again, or once Siderite's public time types move to a
maintained crate and no locked dependency requires chrono. An untrusted
input callpath beyond those listed above invalidates this rationale.

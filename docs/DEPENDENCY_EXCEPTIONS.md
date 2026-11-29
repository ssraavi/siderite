# Dependency exposure decisions

## RUSTSEC-2026-0459: libsqlite3-sys (bundled SQLite)

Reviewed: 2026-11-29. Locked packages: libsqlite3-sys 0.30.1, sqlx-sqlite
0.9.1, rusqlite 0.32.1. Responsible role: backend/release maintainers; no named assignee is
recorded. Review on every relevant lockfile/callpath change and before a
release.

[RustSec](https://rustsec.org/advisories/RUSTSEC-2026-0459.html): SQLite
before 3.54.0 can return uninitialized page-cache memory when a process
opens a database file together with a `-wal` file whose page size differs.
The fix is libsqlite3-sys 0.39 (SQLite 3.54). sqlx-sqlite 0.9.1 accepts
`libsqlite3-sys >=0.30.1, <0.41`, but rusqlite 0.32 (feature
`sqlite-native`) pins 0.30, and `links = "sqlite3"` allows one version.

Exposure: the attack needs the victim process to open a database file and
its `-wal` that a less trusted party wrote. Siderite opens SQLite only at
URLs the application developer configures (settings, `DATABASE_URL`,
`--database`); `siderite doctor --live` opens the project's own database
read-only. No callpath opens database files supplied by end users or other
untrusted parties.

Decision: retain the narrow cargo-deny exception. Applications must not
open SQLite files (or their `-wal`) from untrusted sources while it
stands. This rationale does not cover application code that does.

Exit condition: remove the exception once rusqlite is upgraded to a
release on libsqlite3-sys 0.39 or later. A callpath that opens
untrusted database files invalidates this rationale.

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

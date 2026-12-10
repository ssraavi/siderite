# Benchmarks

> Generated from the website pages ([contributing/benchmarks](https://ssraavi.github.io/siderite/contributing/benchmarks/)),
> followed by reference detail that is only kept here.

Criterion benchmarks live in the `siderite-bench` crate (not published). Its
README, `crates/siderite-bench/README.md`, lists what each benchmark
measures and the latest snapshot with the machine they were taken on.

```bash
cargo bench -p siderite-bench -- --warm-up-time 1 --measurement-time 2
```

Run a single target, for example `cargo bench -p siderite-bench --bench routing`.
The targets are `routing`, `extract`, `orm`, `cache`, `drivers`, `mongo`,
`validation`, `formats`, `migrations`, and `orm_features`. Criterion writes HTML
reports with SVG charts to `target/criterion/report/index.html`.

Numbers are machine-specific. Compare runs only on the same machine, and
treat the README’s table as a snapshot, not a guarantee.

| Group | Measures |
|---|---|
| `routing` | dispatch through siderite’s `RouterService` versus a raw axum `Router` |
| `extract` | validating `Json<T>` versus raw `axum::Json`; `Dump` versus `serde_json::to_vec` |
| `orm` | QuerySet → QueryPlan, SQL compilation (SQLite and PostgreSQL), fetching 100 SQLite rows on `NativeSqliteBackend`, primary-key lookup (`get_by_pk`) versus synchronous `rusqlite`, and model decoding without a driver (`borrowed`, `moved`, `planned`) |
| `drivers` | the same ORM workloads on `NativeSqliteBackend`, plus `NativePgBackend`, `NativeMySqlBackend` and `MongoBackend` when `DATABASE_URL`, `MYSQL_URL` and `MONGODB_URL` are set |
| `cache` | route cache hits, refreshes and write invalidation on `MemoryCache` |
| `mongo` | MongoDB reads and inserts through the ORM, the raw driver and a hand-rolled `OP_MSG` floor |
| `validation` | parsing a nested model with field rules (valid and 20 errors) and dumping it to a value tree or JSON bytes |
| `formats` | MessagePack versus JSON bodies, and `exclude_unset` dumps with a `fields_set` tracker |
| `migrations` | project state from ten models, the autodetector, DDL per backend, graph build, applying the initial migration to SQLite |
| `orm_features` | `prefetch_related` (reverse FK, many-to-many, multi-hop) next to the N+1 loop, `select_related`, window frames and `ArrayAgg` on every reachable backend |

## Comparing releases

Run the benches in a worktree of the previous tag and on the candidate, then
diff the two Criterion trees:

```bash
python3 scripts/bench_compare.py ../base/target/criterion target/criterion
```

A change is flagged when it exceeds `--threshold` percent (10 by default) and
the confidence intervals do not overlap; the script exits non-zero on a
regression. Re-run flagged ids with a longer `--measurement-time` first.

## 0.2.0 release check (2026-12-09)

Master at 0.2.0 against the `v0.1.0` tag on a 4 vCPU Intel Xeon @ 2.30 GHz Linux container, Rust 1.100.1, PostgreSQL 17.12, MySQL 8.4.13 and MongoDB 8 in local Docker containers. Full tables
are in the [0.2.0 release report](https://github.com/ssraavi/siderite/blob/master/benchmarks/evidence/release-0.2.0-20261209/README.md).

- No Siderite regression against 0.1.0 on any Criterion benchmark. The
  one persistent flag, plain `serde_json::to_vec` (+15 %), has no
  Siderite code in the loop and follows the serde / serde_json bump.
- Faster than 0.1.0: native SQLite `get_by_pk` and `fetch_100` about
  96 %, PostgreSQL and MySQL `fetch_100` about 46 %, routing about 48 %,
  MongoDB `insert_one` and `transaction` about 50 %, applying an initial
  migration 33 %, validated JSON extraction 26 %.
- `prefetch_related` replaces a 101-query N+1 loop at 3.5x (SQLite),
  13x (PostgreSQL, MySQL) and 30x (MongoDB) less time.
- CLI startup is unchanged (1.76 ms for `--version`); the release binary
  grew 3.6 %.
- Known hotspots: `select_related` on MongoDB (22 ms per 100 rows) and
  the streaming `exclude_none` dump (6x the default dump).

HTTP versus FastAPI on the same machine (3 paired runs of at least 5 s;
SQLite with `--fast`; diagnostic, not a published claim):

| DB / route | Test | Siderite (req/s) | FastAPI (req/s) | Speedup | Latency p99 (S / F) |
|---|---|---|---|---|---|
| plain | `GET /` | 35,491 | 7,203 | 4.93x | 5.2 ms / 27.5 ms |
| plain | `GET /hello/world` | 35,568 | 6,131 | 5.80x | 5.2 ms / 28.6 ms |
| plain | `POST /echo` | 32,546 | 5,975 | 5.45x | 3.0 ms / 15.2 ms |
| SQLite (native, smoke) | list 20 | 21,870 | 694 | 31.5x | 1.4 ms / 85.6 ms |
| SQLite (native, smoke) | get one | 21,703 | 1,970 | 11.0x | 1.5 ms / 18.6 ms |
| SQLite (native, smoke) | insert | 1,466 | 808 | 1.81x | 12.7 ms / 184.6 ms |
| PostgreSQL 17 | list 20 | 13,694 | 3,058 | 4.48x | 6.8 ms / 33.3 ms |
| PostgreSQL 17 | get one | 15,097 | 3,151 | 4.79x | 6.5 ms / 31.5 ms |
| PostgreSQL 17 | insert | 11,231 | 2,378 | 4.72x | 4.1 ms / 15.0 ms |
| MySQL 8.4 | list 20 | 12,800 | 2,806 | 4.56x | 8.0 ms / 32.3 ms |
| MySQL 8.4 | get one | 13,003 | 3,576 | 3.64x | 8.6 ms / 28.0 ms |
| MySQL 8.4 | insert | 6,649 | 3,510 | 1.89x | 6.1 ms / 10.9 ms |
| MongoDB 8 (native) | list 20 | 11,708 | 1,022 | 11.5x | 8.3 ms / 71.2 ms |
| MongoDB 8 (native) | get one | 13,574 | 1,052 | 12.9x | 7.7 ms / 69.3 ms |
| MongoDB 8 (native) | insert | 6,083 | 1,032 | 5.89x | 8.4 ms / 34.4 ms |

## HTTP benchmarks versus FastAPI

End-to-end throughput measured with ApacheBench (`ab -l`) on the same
machine, one server at a time (DB rounds) or side by side on different ports
(plain-HTTP round). Siderite runs a `--release` build; FastAPI runs under
Uvicorn with a single worker, no reload, and warning log level. Automated benchmark harnesses
live in `benchmarks/`.

Machine: Darwin arm64 (Apple M3 Pro), rustc 1.99.0, Python 3.13.14,
FastAPI 0.142.1, Uvicorn 0.54.0. Databases run in local containers: PostgreSQL 17,
MySQL 8.4, MongoDB 8 (single-node replica set).

### Plain HTTP (`examples/hello_world`)

Direct streaming response serialization without intermediate JSON tree construction:

| Test | Siderite (req/s) | FastAPI (req/s) | Speedup | Latency p99 (S / F) |
|---|---|---|---|---|
| `GET /` | 36,701 | 18,441 | 1.99x | 3.5 ms / 3.6 ms |
| `GET /hello/{name}` | 37,884 | 12,692 | 2.98x | 3.3 ms / 5.8 ms |
| `POST /echo` (JSON) | 24,084 | 13,510 | 1.78x | 3.2 ms / 3.3 ms |

`Speedup` is the Siderite throughput divided by the FastAPI throughput of the same row; below 1.00x FastAPI is faster. These runs predate the workspace release profile (fat LTO, one codegen unit) and the shared-header row decoding; rerun the harness before comparing against them.

### Database-backed Todo API

A minimal Todo API (`id`, `title`, `done`) with `GET /todos` (latest 20),
`GET /todos/{id}`, and `POST /todos` → 201, implemented once with the
siderite ORM (`NativeSqliteBackend`, `NativePgBackend`, `NativeMySqlBackend`, `MongoBackend`, matching pool of 10) and
once with FastAPI (`sqlite3`, `asyncpg`, `aiomysql`, `motor`, matching pool of 10). Tables are
truncated and reseeded with 100 rows before each phase.

| DB | Test | Siderite (req/s) | FastAPI (req/s) | Speedup | Latency p99 (S / F) | Notes |
|---|---|---|---|---|---|---|
| SQLite (default) | list 20 | 18,108 | 1,709 | 10.60x | 2.3 ms / 28.1 ms | Rollback journal, pool 10 |
| SQLite (default) | get one | 23,592 | 5,598 | 4.21x | 2.7 ms / 11.4 ms | Single row lookup |
| SQLite (default) | insert | 2,715 | 1,286 | 2.11x | 5.4 ms / 150.3 ms | In-process `WriteGate` eliminates busy-sleep |
| SQLite (group commit) | insert | 8,589 | 1,457 | 5.89x | 3.7 ms / 120.1 ms | `--siderite-group-commit` shares commit sync |
| SQLite (WAL) | list 20 | 17,406 | 1,705 | 10.21x | 2.8 ms / 24.4 ms | `--sqlite-wal` |
| SQLite (WAL) | get one | 20,818 | 6,052 | 3.44x | 3.2 ms / 8.2 ms | |
| SQLite (WAL) | insert | 14,508 | 4,414 | 3.29x | 1.9 ms / 27.7 ms | |
| SQLite (native WAL) | list 20 | 20,359 | 789 | 25.89x | 1.8 ms / 73.2 ms | `--sqlite-driver native`, pool 10 |
| SQLite (native WAL) | get one | 19,301 | 2,303 | 9.13x | 1.7 ms / 13.8 ms | Direct driver row decode |
| SQLite (native WAL) | insert | 9,945 | 1,959 | 5.20x | 22.9 ms / 19.4 ms | Dedicated writer task |
| PostgreSQL 17 | list 20 | 9,583 | 7,606 | 1.26x | 6.1 ms / 9.0 ms | Pool 10 |
| PostgreSQL 17 | get one | 10,723 | 8,422 | 1.27x | 3.5 ms / 8.0 ms | |
| PostgreSQL 17 | insert | 8,546 | 5,957 | 1.43x | 1.7 ms / 2.7 ms | |
| MySQL 8.4 | list 20 | 10,473 | 5,089 | 2.06x | 3.7 ms / 15.6 ms | Pool 10 |
| MySQL 8.4 | get one | 9,886 | 7,386 | 1.34x | 3.7 ms / 4.7 ms | |
| MySQL 8.4 | insert | 3,371 | 3,433 | 0.98x | 6.5 ms / 5.9 ms | |
| MongoDB 8 | list 20 | 10,729 | 3,825 | 2.80x | 5.5 ms / 10.2 ms | Replica set |
| MongoDB 8 | get one | 13,049 | 4,116 | 3.17x | 3.5 ms / 11.5 ms | |
| MongoDB 8 | insert | 2,970 | 2,580 | 1.15x | 6.8 ms / 7.2 ms | |

### Optimization Highlights

- **SQLite write gate:** Siderite's `WriteGate` serializes write requests across pool connections in-process via a FIFO queue. This avoids SQLite file lock races where losing connections sleep in SQLite's busy handler (exponential backoff up to 100 ms), dropping p99 tail latency from ~150 ms to **5.4 ms**.
- **SQLite group commit:** The opt-in `NativeSqliteBackend::group_commit` batches concurrent autocommit writes into a single transaction and commit sync, driving insert throughput to **8,589 req/s** (**5.89x** speedup).
- **SQLite WAL mode:** In write-ahead log mode, readers and writers operate concurrently without blocking, reaching **14,508 req/s** (**3.29x** speedup) at **1.9 ms** p99.
- **Native SQLite backend & direct row decoding:** `NativeSqliteBackend` (`sqlite-native`, now the default SQLite backend) uses dedicated reader connections and an asynchronous `WriteGate`. Combined with direct row-to-model decoding (`QuerySet::all` row sink) that skips intermediary `Row` and `Vec<Value>` allocations, 20-row listing throughput reached **20,359 req/s** (**25.89x** speedup over FastAPI) with **1.8 ms** p99 latency in the snapshot above.

## See also

- [Development](https://ssraavi.github.io/siderite/contributing/development/)
- [Architecture](https://ssraavi.github.io/siderite/internals/architecture/)

## Further detail

### Incremental route-cache rebuild

Measured on 2026-12-07 on an Apple M2 (arm64, macOS 26.6.2) with Rust
1.100.1. Each checkout had a separate warm target directory. Seven timed
rebuilds per checkout alternated the order of the checkouts and toggled
the TTL clamp between `remaining.min(policy.generation_ttl)` and
`std::cmp::min(remaining, policy.generation_ttl)`. The edit was in
`route.rs` before the split and `route/policy.rs` after it.

```bash
CARGO_INCREMENTAL=1 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_DEV_STRIP=none \
  cargo build --locked -p siderite-cache --features redis
```

| Source | Median wall time | Observed range |
|---|---:|---:|
| `master` at `5796edb` | 0.51 s | 0.49–1.86 s |
| After splitting the modules | 0.52 s | 0.50–1.02 s |

The medians were similar on this workload. Each timing includes Cargo
startup and the rebuild of `siderite-cache` with cached dependencies.

#### Analysis

- **SQLite write serialization:** In standard rollback journal mode with concurrent pooled connections, uncoordinated writers previously collided on SQLite's file lock, causing connection threads to sleep in SQLite's busy handler (1, 2, 5 … 100 ms backoff) and inflating tail latency to ~150 ms. Siderite's `WriteGate` serializes write acquisition in-process via a FIFO queue, cutting p99 latency to **5.4 ms** and delivering **2.11x** speedup over FastAPI.
- **SQLite group commit:** `--siderite-group-commit` batches concurrent autocommit writes into a single transaction and shared `fsync`, boosting write throughput to **8,589 req/s** (**5.89x** speedup) at **3.7 ms** p99.
- **SQLite WAL mode:** WAL journal mode allows readers and writers to execute concurrently without blocking, pushing insert throughput to **14,508 req/s** (**3.29x** speedup) at **1.9 ms** p99.
- **Native SQLite backend & direct row decoding:** The opt-in native driver (`--sqlite-driver native`, `--features sqlite-native`) executes queries via in-process SQLite bindings with dedicated reader connections and an asynchronous `WriteGate`. Direct row-to-model decoding (`QuerySet::all` row sink) decodes driver cells straight into models without allocating intermediary `Row` or `Vec<Value>` structures, reaching **20,359 req/s** (**25.89x** speedup over FastAPI) on 20-row listing with sub-2 ms p99 latency.
- **Network databases:** On the Darwin host, network-bound writes range from parity to a clear lead (0.98x on MySQL, where FastAPI is marginally ahead, to 1.43x on PostgreSQL), and reads favor Siderite on every engine (2.06x on MySQL, 1.27x on PostgreSQL and 10.60x on SQLite).
- **MongoDB (Linux host):** The MongoDB rows come from a different machine (4 vCPU Linux, MongoDB 8.0.15 single-node replica set, one Rust scheduler worker and one Uvicorn worker with uvloop/httptools, pool 10, no keep-alive, five alternating pairs of at least 10 s; [`benchmarks/evidence/mongodb-final-push-20261117`](../benchmarks/evidence/mongodb-final-push-20261117/)). There FastAPI's single process is CPU-bound at about 1,000-1,250 req/s for every operation, so the ratios are not comparable with the other engines' rows. The FastAPI baseline reserves keys in blocks of 64 like Siderite, so both inserts cost one `insert` per request plus one counter `$inc` per 64. Against the code before the MongoDB work (interleaved runs on the same host, `ab -k`), the driver path serves 1.04x / 1.21x `GET /todos/1`, 1.26x / 1.34x `GET /todos` and 2.31x / 2.35x `POST /todos` at 1 / 4 workers; the native path 1.74x / 2.36x, 1.89x / 2.24x and 2.69x / 2.76x. With native reads at four workers `mongod` uses more CPU per request than Siderite (57 vs 43 µs for `GET /todos/1`), and inserts are bound by `mongod` (75-80 % of the CPU per request).

### Driver comparison (`drivers`)

`cargo bench -p siderite-bench --bench drivers` runs the same ORM
workloads on every SQL backend the environment reaches, SQLx-based and
native side by side in one Criterion group per workload: `get_by_pk`,
`fetch_100`, `insert_one`, `bulk_insert_100` and `transaction`. SQLite
always runs on temporary WAL file databases; MySQL and PostgreSQL run when
`MYSQL_URL` and `DATABASE_URL` are set (start them with
`docker compose up -d --wait`).

Baseline, 2026-11-29: 4 vCPU container, Rust 1.100.1, SQLx 0.9.1,
MySQL 8.4 and PostgreSQL 17 in local Docker containers, warm-up 1 s,
measurement 3 s. Mean time per operation (Criterion's middle estimate).

| Workload | SQLite SQLx | SQLite native | MySQL SQLx | MySQL native | PostgreSQL SQLx |
|---|---:|---:|---:|---:|---:|
| `get_by_pk` | 65.4 µs | 2.72 µs | 141 µs | 118 µs | 153 µs |
| `fetch_100` | 377 µs | 20.9 µs | 240 µs | 195 µs | 283 µs |
| `insert_one` | 265 µs | 201 µs | 718 µs | 602 µs | 352 µs |
| `bulk_insert_100` | 723 µs | 477 µs | 2.38 ms | 2.58 ms | 1.26 ms |
| `transaction` | 328 µs | 279 µs | 1.01 ms | 900 µs | 559 µs |

In this first run native MySQL was slower only on `bulk_insert_100`.

After native MySQL began sharing one column header per result set
(2026-11-29, same machine and settings), MySQL means were: `get_by_pk`
156 µs (SQLx) / 109 µs (native), `fetch_100` 234 / 172 µs, `insert_one`
679 / 610 µs, `bulk_insert_100` 2.33 / 2.25 ms, `transaction` 972 /
937 µs. Native MySQL now leads on every workload.

PostgreSQL with the native backend (2026-11-29, same machine and settings),
SQLx / native means: `get_by_pk` 146 / 106 µs, `fetch_100` 235 / 152 µs,
`insert_one` 290 / 250 µs, `bulk_insert_100` 1.11 / 0.96 ms, `transaction`
532 / 423 µs.

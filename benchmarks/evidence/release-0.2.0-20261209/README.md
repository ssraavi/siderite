# 0.2.0 release benchmarks (2026-12-09)

Pre-release check of master (`16c7c01`, 0.2.0) against the `v0.1.0` tag.

## Environment

- 4 vCPU Intel Xeon @ 2.30 GHz container, Linux 6.18, Rust 1.100.1,
  Criterion 0.8, workspace release profile.
- PostgreSQL 17.12, MySQL 8.4.13, MongoDB 8 (single-node replica set),
  all local Docker containers from `docker-compose.yml`.
- Criterion: `--warm-up-time 2 --measurement-time 4`; flagged ids re-run
  interleaved (base, master, base, master) with 8-15 s measurement.
- Baseline: a `v0.1.0` worktree running its own `routing`, `extract`,
  `orm` and `cache` benches plus copies of `validation`, `migrations` and
  `drivers` with 0.1.0's SQLx backends swapped in (0.1.0's default
  drivers; 0.2.0 has only the native ones). MongoDB uses the driver path
  on both.
- Compared with `python3 scripts/bench_compare.py`: flagged only when the
  mean moved more than 10 % and the 95 % intervals do not overlap.

## Verdict

- No Siderite regression. One flagged id, `serialization/json_bytes/
  serde_floor` (+15 %), is plain `serde_json::to_vec` on a derived
  struct with no Siderite code in the loop; it follows the serde
  1.0.229 -> 1.0.230 / serde_json 1.0.151 -> 1.0.157 bump. Siderite's
  own JSON dump moved +5-8 % in step with it.
- `drivers/bulk_insert_100/mongodb` flagged once (+23 %) and was noise:
  three interleaved 15 s rounds gave master 2.37 / 2.37 / 2.79 ms
  against 0.1.0's 2.52 / 2.76 / 2.64 ms.
- `migrations/ddl_initial_10/sqlite` flagged once (+12 %); two
  interleaved re-runs were within 2 %.

Hotspots found (not regressions):

- `orm_features/select_related/mongodb`: 22 ms for 100 books against
  0.3 ms on PostgreSQL and 1.8 ms for the equivalent prefetch on MongoDB.
  The `$lookup` uses a `let: {outer: $$ROOT}` pipeline; likely cause is
  that it runs for every book before `$limit` and/or cannot use the
  `_id` index. Not yet profiled.
- `serialization/json_bytes/exclude_none`: 6.0 us against 0.98 us for the
  default dump of the same model (also 6.2 us in 0.1.0), so the
  streaming `exclude_none` path falls back to something much slower.

## 0.1.0 -> 0.2.0 (Criterion means)

| benchmark | baseline | candidate | change | verdict |
|---|---:|---:|---:|---|
| `drivers/bulk_insert_100/mongodb/driver` | 2.54 ms | 2.76 ms | +8.7% |  |
| `drivers/bulk_insert_100/mysql/native` | 2.67 ms | 2.39 ms | -10.4% | improvement |
| `drivers/bulk_insert_100/postgres/native` | 1.28 ms | 943.61 µs | -26.5% | improvement |
| `drivers/bulk_insert_100/sqlite/native` | 891.16 µs | 399.42 µs | -55.2% | improvement |
| `drivers/fetch_100/mongodb/driver` | 484.32 µs | 291.78 µs | -39.8% | improvement |
| `drivers/fetch_100/mysql/native` | 391.77 µs | 211.86 µs | -45.9% | improvement |
| `drivers/fetch_100/postgres/native` | 357.87 µs | 191.11 µs | -46.6% | improvement |
| `drivers/fetch_100/sqlite/native` | 575.61 µs | 21.66 µs | -96.2% | improvement |
| `drivers/get_by_pk/mongodb/driver` | 207.13 µs | 133.93 µs | -35.3% | improvement |
| `drivers/get_by_pk/mysql/native` | 208.94 µs | 138.53 µs | -33.7% | improvement |
| `drivers/get_by_pk/postgres/native` | 182.29 µs | 161.44 µs | -11.4% | improvement |
| `drivers/get_by_pk/sqlite/native` | 77.91 µs | 2.56 µs | -96.7% | improvement |
| `drivers/insert_one/mongodb/driver` | 1.06 ms | 572.75 µs | -46.2% | improvement |
| `drivers/insert_one/mysql/native` | 572.21 µs | 464.29 µs | -18.9% | improvement |
| `drivers/insert_one/postgres/native` | 293.14 µs | 253.34 µs | -13.6% | improvement |
| `drivers/insert_one/sqlite/native` | 248.09 µs | 106.41 µs | -57.1% | improvement |
| `drivers/transaction/mongodb/driver` | 1.42 ms | 601.54 µs | -57.6% | improvement |
| `drivers/transaction/mysql/native` | 920.76 µs | 733.01 µs | -20.4% | improvement |
| `drivers/transaction/postgres/native` | 544.82 µs | 464.23 µs | -14.8% | improvement |
| `drivers/transaction/sqlite/native` | 302.10 µs | 192.27 µs | -36.4% | improvement |
| `extract/axum/json_respond` | 1.41 µs | 1.34 µs | -5.4% |  |
| `extract/siderite/json_validate_respond` | 3.63 µs | 2.68 µs | -26.2% | improvement |
| `migrations/apply_initial_10/sqlite_memory` | 3.60 ms | 2.42 ms | -32.7% | improvement |
| `migrations/autodetect/add_field` | 15.15 µs | 15.57 µs | +2.8% |  |
| `migrations/autodetect/initial_10` | 8.43 µs | 8.88 µs | +5.3% |  |
| `migrations/connect/sqlite_memory` | 143.83 µs | 71.61 µs | -50.2% | improvement |
| `migrations/ddl_initial_10/mysql` | 28.03 µs | 27.98 µs | -0.2% |  |
| `migrations/ddl_initial_10/postgres` | 25.41 µs | 25.22 µs | -0.7% |  |
| `migrations/ddl_initial_10/sqlite` | 24.72 µs | 24.49 µs | -0.9% |  |
| `migrations/graph_build` | 29.80 µs | 28.69 µs | -3.7% |  |
| `migrations/state/from_metas_10` | 6.09 µs | 5.88 µs | -3.5% |  |
| `orm/compile/postgres` | 374.0 ns | 361.3 ns | -3.4% |  |
| `orm/compile/sqlite` | 328.5 ns | 323.5 ns | -1.5% |  |
| `orm/decode_100_rows/borrowed` | 11.85 µs | 11.42 µs | -3.6% |  |
| `orm/decode_100_rows/moved` | 5.53 µs | 5.61 µs | +1.6% |  |
| `orm/queryset_build` | 928.1 ns | 911.4 ns | -1.8% |  |
| `orm/sqlite_fetch_100_rows` | 480.54 µs | 19.94 µs | -95.9% | improvement |
| `response_serialization/axum/response` | 268.4 ns | 221.0 ns | -17.6% | improvement |
| `response_serialization/serde_json/to_vec` | 77.2 ns | 70.1 ns | -9.2% |  |
| `response_serialization/siderite/dump` | 183.5 ns | 174.4 ns | -5.0% |  |
| `response_serialization/siderite/value_tree_reference` | 732.1 ns | 647.1 ns | -11.6% | improvement |
| `route_cache/hit` | 2.91 µs | 2.81 µs | -3.7% |  |
| `route_cache/refresh_fill` | 4.70 µs | 3.95 µs | -15.9% | improvement |
| `route_cache/write_then_fill` | 4.68 µs | 3.27 µs | -30.1% | improvement |
| `routing/axum/path_param` | 556.8 ns | 537.8 ns | -3.4% |  |
| `routing/axum/static` | 466.8 ns | 420.9 ns | -9.8% |  |
| `routing/siderite/path_param` | 1.60 µs | 846.2 ns | -47.2% | improvement |
| `routing/siderite/static` | 1.36 µs | 692.6 ns | -49.2% | improvement |
| `serialization/dump_value/default` | 6.73 µs | 5.02 µs | -25.4% | improvement |
| `serialization/dump_value/exclude_none` | 5.81 µs | 5.55 µs | -4.4% |  |
| `serialization/json_bytes/default` | 917.4 ns | 1.00 µs | +9.1% |  |
| `serialization/json_bytes/exclude_none` | 6.71 µs | 7.25 µs | +8.0% |  |
| `serialization/json_bytes/serde_floor` | 873.5 ns | 1.01 µs | +15.4% | regression |
| `validation/parse_json/valid` | 12.77 µs | 12.09 µs | -5.4% |  |
| `validation/parse_value/invalid_20_errors` | 7.89 µs | 7.86 µs | -0.4% |  |
| `validation/parse_value/valid` | 9.74 µs | 8.44 µs | -13.3% | improvement |
| `validation/serde_json/from_str_floor` | 1.70 µs | 1.81 µs | +6.2% |  |

1 regression(s) above 10.0%

`drivers/*` rows compare 0.1.0's SQLx backends with 0.2.0's native ones
for SQLite, PostgreSQL and MySQL. The `bulk_insert_100/mongodb` row
shows the last of the noisy runs described above.

## New in 0.2.0 (no baseline)

`orm_features`: 100 authors x 5 books, 20 tags, 2 tags per book. Prefetch
workloads load 100 rows at the top level (20 for `multi_hop`); windows
annotate all 500 books. SQLite has no `ArrayAgg`.

| workload | SQLite | PostgreSQL | MySQL | MongoDB |
|---|---:|---:|---:|---:|
| `prefetch_reverse_fk` | 273.80 µs | 1.01 ms | 1.08 ms | 1.83 ms |
| `n_plus_one_reverse_fk` | 958.32 µs | 13.34 ms | 13.75 ms | 55.41 ms |
| `prefetch_m2m` | 170.78 µs | 680.43 µs | 1.32 ms | 1.76 ms |
| `prefetch_multi_hop` | 201.14 µs | 963.42 µs | 1.70 ms | 2.12 ms |
| `select_related` | 70.80 µs | 304.64 µs | 304.55 µs | 22.00 ms |
| `window_rows_frame` | 469.84 µs | 1.02 ms | 1.21 ms | 4.16 ms |
| `window_range_frame` | 495.36 µs | 1.17 ms | 1.54 ms | 4.08 ms |
| `array_agg` | n/a | 123.52 µs | 153.58 µs | 771.11 µs |

| benchmark | mean |
|---|---:|
| `formats/patch/json_default` | 108.2 ns |
| `formats/patch/json_exclude_unset` | 189.7 ns |
| `formats/patch/msgpack_exclude_unset` | 222.3 ns |
| `formats/patch/parse_tracking_set` | 693.8 ns |
| `formats/report_100/json` | 9.46 µs |
| `formats/report_100/msgpack` | 4.98 µs |
| `mongo_get_pk/compile` | 1.06 µs |
| `mongo_get_pk/driver_aggregate` | 181.18 µs |
| `mongo_get_pk/driver_compiled` | 156.52 µs |
| `mongo_get_pk/driver_find_one` | 133.10 µs |
| `mongo_get_pk/opmsg_find` | 103.02 µs |
| `mongo_get_pk/opmsg_find_as_driver` | 104.97 µs |
| `mongo_get_pk/opmsg_find_orm_shape` | 92.43 µs |
| `mongo_get_pk/orm` | 158.40 µs |
| `mongo_get_pk/orm_native` | 126.89 µs |
| `mongo_insert/w1/driver_counter_insert` | 564.13 µs |
| `mongo_insert/w1/driver_insert_client_key` | 224.74 µs |
| `mongo_insert/w1/opmsg_insert` | 145.47 µs |
| `mongo_insert/w1/orm` | 266.28 µs |
| `mongo_insert/w1/orm_native` | 147.03 µs |
| `mongo_insert/w_default/driver_counter_insert` | 1.02 ms |
| `mongo_insert/w_default/driver_insert_client_key` | 502.55 µs |
| `mongo_insert/w_default/opmsg_insert` | 334.05 µs |
| `mongo_insert/w_default/orm` | 571.91 µs |
| `mongo_insert/w_default/orm_native` | 419.10 µs |
| `mongo_list/driver_compiled` | 231.51 µs |
| `mongo_list/driver_raw` | 239.56 µs |
| `mongo_list/orm` | 184.45 µs |
| `mongo_list/orm_native` | 154.81 µs |
| `orm/decode_100_rows/planned` | 7.90 µs |
| `orm/get_by_pk/build_compile` | 668.6 ns |
| `orm/get_by_pk/rusqlite` | 336.0 ns |
| `orm/get_by_pk/siderite` | 2.03 µs |
| `orm_features/compile_window/mysql` | 438.0 ns |
| `orm_features/compile_window/postgres` | 508.7 ns |
| `orm_features/compile_window/sqlite` | 460.0 ns |

## End-to-end HTTP vs FastAPI (master only)

`benchmarks/run_benchmarks.py`, 3 paired runs, `--min-seconds 5`
(SQLite: `--fast`, since FastAPI's ~600 req/s could not finish the
calibrated count within the timeout). Medians; ratios are diagnostic,
not publishable (the runner wants >= 5 pairs of >= 10 s).

| Test | Median req/s (S / F) | Paired ratio (95% CI) | p99 ms (S / F) | Adoption / Strong lead |
|---|---|---|---|---|
| `GET /` | 35,491 / 7,203 | 5.099x (insufficient pairs) | 5.217 / 27.533 | not met / not met |
| `GET /hello/world` | 35,568 / 6,131 | 5.941x (insufficient pairs) | 5.193 / 28.618 | not met / not met |
| `POST /echo` | 32,546 / 5,975 | 5.391x (insufficient pairs) | 3.026 / 15.214 | not met / not met |
| `sqlite-default-pool10-fastapi-pooled-siderite-native: list 20` | 21,870 / 694 | 32.593x (insufficient pairs) | 1.418 / 85.571 | not met / not met |
| `sqlite-default-pool10-fastapi-pooled-siderite-native: get one` | 21,703 / 1,970 | 10.814x (insufficient pairs) | 1.461 / 18.610 | not met / not met |
| `sqlite-default-pool10-fastapi-pooled-siderite-native: insert` | 1,466 / 808 | 1.820x (insufficient pairs) | 12.665 / 184.580 | not met / not met |
| `postgres: list 20` | 13,694 / 3,058 | 4.422x (insufficient pairs) | 6.837 / 33.297 | not met / not met |
| `postgres: get one` | 15,097 / 3,151 | 4.679x (insufficient pairs) | 6.457 / 31.471 | not met / not met |
| `postgres: insert` | 11,231 / 2,378 | 4.652x (insufficient pairs) | 4.133 / 14.991 | not met / not met |
| `mysql-native: list 20` | 12,800 / 2,806 | 4.433x (insufficient pairs) | 8.025 / 32.260 | not met / not met |
| `mysql-native: get one` | 13,003 / 3,576 | 3.620x (insufficient pairs) | 8.592 / 28.043 | not met / not met |
| `mysql-native: insert` | 6,649 / 3,510 | 1.929x (insufficient pairs) | 6.066 / 10.931 | not met / not met |
| `mongodb-siderite-native: list 20` | 11,708 / 1,022 | 10.917x (insufficient pairs) | 8.285 / 71.240 | not met / not met |
| `mongodb-siderite-native: get one` | 13,574 / 1,052 | 12.702x (insufficient pairs) | 7.730 / 69.328 | not met / not met |
| `mongodb-siderite-native: insert` | 6,083 / 1,032 | 6.040x (insufficient pairs) | 8.414 / 34.438 | not met / not met |

## CLI startup (`siderite` release binary)

Median of 300 interleaved runs each.

| command | 0.1.0 | 0.2.0 | change |
|---|---:|---:|---:|
| `--version` | 1.813 ms | 1.756 ms | -3.2% |
| `--help` | 1.802 ms | 1.757 ms | -2.5% |
| `new demo --dry-run` | 22.56 ms | 22.45 ms | -0.5% |

Binary size: 7.92 MB (0.1.0) -> 8.20 MB (0.2.0), +3.6 %.

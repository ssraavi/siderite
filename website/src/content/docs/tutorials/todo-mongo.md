---
title: Todo on MongoDB
description: The todo API on MongoDB — supported QuerySet subset and capability errors.
---

Package: `examples/todo_mongo`. The todo CRUD API from `todo_sqlite`,
backed by MongoDB through the same ORM models and handlers. The todo
example uses a single collection.

## Run

```bash
export MONGODB_URL='mongodb://127.0.0.1:57017/siderite?directConnection=true'
MONGODB_DATABASE=todos ADDR=127.0.0.1:18080 cargo run -p todo_mongo
curl -XPOST localhost:18080/todos -H 'content-type: application/json' -d '{"title":"try mongo"}'
curl 'localhost:18080/todos?done=false&limit=10&offset=0'
curl localhost:18080/todos/stats
```

Start MongoDB from the root `docker-compose.yml` (single-node replica set).
`cargo test -p todo_mongo` uses `MONGODB_URL` and a throw-away database per
test; without the variable the tests print a notice and pass.

## What works

Single-collection CRUD, `filter` / `exclude`, ordering, `limit` / `offset`,
`count`, `save` (update by key). The `id` column is stored as `_id`; when
it is omitted the backend generates `i64` keys from `siderite_counters`,
reserving 64 at a time (keys from one process increase; a restart skips
the unused rest of a block).

## What the backend rejects

The MongoDB backend returns capability errors for row locking, scalar
subqueries without an explicit one-row limit, and write subqueries. See the backend matrix for the supported query shapes.
MongoDB does not enforce foreign keys or apply cascades.

Other differences:

- Collections can appear on first write. Enable MongoDB migrations to
  manage collections, validators, and indexes, or create individual unique
  indexes with `MongoBackend::create_unique_index`.
- Transactions need a replica set and are flat (no savepoints), so nested
  `Db::transaction` and `bulk_create` on a transactional handle are
  rejected.
- Timestamps have millisecond precision.

## See also

- [Backends](/siderite/guides/data/backends/)
- [Backend matrix](/siderite/reference/backend-matrix/)
- [Todo on SQLite](/siderite/tutorials/todo-sqlite/)

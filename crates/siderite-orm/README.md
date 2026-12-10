# siderite-orm

The backend-neutral, Django-inspired ORM core of [siderite]: models,
lazy `QuerySet`s, a typed expression DSL, relations, transactions,
signals, database routing and the `QueryPlan` IR that backends compile.

Queries are values. Builder methods never perform I/O; a terminal method
(`all`, `get`, `count`, `update`, ...) compiles the queryset into a
`QueryPlan`, checks it against the backend's capabilities **before any
I/O**, and runs it. Anything a backend cannot run is a typed error, never
silently ignored. This crate has no HTTP dependencies.

> Applications use it through the facade crate
> [`siderite-web`][facade] (`siderite::orm` and the prelude), because
> `#[derive(Model)]` generates `::siderite::...` paths. Database
> adapters live in [`siderite-backends`][backends].

## Example

```rust
use siderite::prelude::*;

#[derive(Model, Serialize, Deserialize, Schema, Debug, Clone)]
#[model(table = "users", ordering = ["name"])]
pub struct User {
    #[field(primary_key, auto)]
    pub id: i64,
    #[field(max_length = 100, index)]
    pub name: String,
    #[field(max_length = 255, unique)]
    pub email: String,
    pub age: Option<i32>,
    #[field(auto_now_add)]
    pub created_at: DateTime<Utc>,
}

// Lazy, typed queries: `User::age` is a `Field<User, Option<i32>>`, and
// lookups exist only where they make sense for the type.
let adults = User::objects(&db)
    .filter(User::age.ge(18).and(User::name.icontains("ann")))
    .exclude(User::name.eq("admin"))
    .order_by([User::created_at.desc()])
    .limit(20)
    .all()
    .await?;

// Persistence.
let mut user = User { id: 0, name: "Ann".into(), /* .. */ };
user.save(&db).await?; // INSERT, fills user.id
user.name = "Annabel".into();
user.save(&db).await?; // UPDATE

// Transactions: `Ok` commits, `Err` rolls back.
db.transaction(|tx| async move {
    let mut user = User::objects(&tx).get(User::id.eq(1)).await?;
    user.age = Some(30);
    user.save(&tx).await?;
    Ok::<_, OrmError>(())
})
.await?;
```

## What is included

**Models.** `#[derive(Model)]` generates typed field constants, static
`ModelMeta`, `objects(&db)` and persistence (`save`, `delete`,
`refresh`). Table options cover ordering, multi-column and unique
indexes, `unique_together`, `CHECK` constraints, unmanaged tables and
many-to-many relations.

**QuerySets.** `filter`, `exclude`, `order_by`, `reverse`, `distinct`,
`distinct_on`, `limit`, `offset`, `none`, `using`; reads `all`, `get`,
`first`, `last`, `earliest`, `latest`, `count`, `exists`, `in_bulk`,
`values`, `values_list`, `rows`; offset (`paginate`) and keyset
(`cursor_page`, `after`, `before`) pagination; writes `create`,
`get_or_create`, `update_or_create`, `bulk_create`, `bulk_update`,
`update`, `delete`; set operations `union`, `intersection`,
`difference`.

**Expressions.** Lookups (`eq`, `lt`, `in_iter`, `in_subquery`,
`is_null`, `contains`, `icontains`, `startswith`, `regex`, `range`, ...),
column arithmetic, `CASE` expressions, database functions, annotations,
aggregates (`Count`, `Sum`, `Avg`, `Min`, `Max`, `StdDev`, `Variance`,
`StringAgg`, `ArrayAgg`), grouping with `HAVING`, subqueries, `EXISTS`,
and window functions (`RowNumber`, `Rank`, `Lag`, `Lead`, ...) with
`ROWS` / `RANGE` frames.

**Relations.** `ForeignKey<T>`, `OneToOne<T>` and many-to-many with
generated accessors (`book.fetch_author(&db)`, `author.books(&db)`,
`post.tags(&db)`); joins through `Post::author.join(Author::name)`;
`select_related` and batched `prefetch_related` (forward, reverse,
many-to-many and multi-hop). `on_delete` supports `cascade`, `protect`,
`set_null`, `set_default` and `do_nothing`.

**Transactions.** `Db::transaction` with nested savepoints, `on_commit`
hooks and row locking (`select_for_update`, `nowait`, `skip_locked`).

**Signals and routing.** `pre_save`, `post_save`, `pre_delete`,
`post_delete` and `m2m_changed` receivers, and a `DatabaseRouter` for
read replicas and multiple databases.

**Raw SQL and typed rows.** `Db::raw_sql` / `raw_execute` with bound
parameters, `QueryResult::decode`, and the `typed` module behind the
compile-time checked `query!` macros.

**Backend contract.** `Backend`, `Executor`, `Transaction`,
`BackendCapabilities` and `Feature` are what
[`siderite-backends`][backends] implements; third-party backends can
implement them too.

## Features

| Feature | Enables |
|---|---|
| `mongodb` | BSON value conversions used by the MongoDB backend |

## Documentation

- Guides: [models], [querysets], [relations], [transactions],
  [signals], [database routing][routing]
- [QuerySet reference][qs-ref], [backend matrix][matrix],
  [QueryPlan IR][plan]
- [API documentation][docs]
- [Changelog][changelog]

## License

Licensed under either of [Apache License, Version 2.0][apache] or
[MIT license][mit] at your option.

[siderite]: https://github.com/ssraavi/siderite
[facade]: https://crates.io/crates/siderite-web
[backends]: https://crates.io/crates/siderite-backends
[models]: https://ssraavi.github.io/siderite/guides/data/models/
[querysets]: https://ssraavi.github.io/siderite/guides/data/querysets/
[relations]: https://ssraavi.github.io/siderite/guides/data/relations/
[transactions]: https://ssraavi.github.io/siderite/guides/data/transactions/
[signals]: https://ssraavi.github.io/siderite/guides/data/signals/
[routing]: https://ssraavi.github.io/siderite/guides/data/database-routing/
[qs-ref]: https://ssraavi.github.io/siderite/reference/queryset/
[matrix]: https://ssraavi.github.io/siderite/reference/backend-matrix/
[plan]: https://ssraavi.github.io/siderite/internals/query-plan/
[docs]: https://docs.rs/siderite-orm
[changelog]: https://github.com/ssraavi/siderite/blob/master/CHANGELOG.md
[apache]: https://github.com/ssraavi/siderite/blob/master/LICENSE-APACHE
[mit]: https://github.com/ssraavi/siderite/blob/master/LICENSE-MIT

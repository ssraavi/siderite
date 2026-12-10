# ORM

> Generated from the website pages ([guides/data/models](https://ssraavi.github.io/siderite/guides/data/models/), [guides/data/querysets](https://ssraavi.github.io/siderite/guides/data/querysets/), [guides/data/relations](https://ssraavi.github.io/siderite/guides/data/relations/), [guides/data/transactions](https://ssraavi.github.io/siderite/guides/data/transactions/), [reference/queryset](https://ssraavi.github.io/siderite/reference/queryset/)),
> followed by reference detail that is only kept here.

## Models

Models are structs with `#[derive(Model)]`. The derive generates typed field
constants, static metadata, and persistence helpers. Queries are lazy
`QuerySet`s; see [QuerySets](https://ssraavi.github.io/siderite/guides/data/querysets/).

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
    pub team: Option<ForeignKey<Team>>,
}

let user = User::objects(&db).get(User::id.eq(1)).await?;
let team = user.fetch_team(&db).await?; // Option<Arc<Team>>
```

One struct can derive `Model, Validate, Schema, Serialize, Deserialize`.
The column types `DateTime<Utc>`, `NaiveDateTime`, `NaiveDate`,
`NaiveTime`, `Uuid` and `Decimal` validate and document themselves as
formatted strings (`date-time`, `date`, `time`, `uuid`, `decimal`).
`Validate` and `Schema` ignore ORM keys; `Model` ignores validation keys
except `max_length`, `max_digits`, and `decimal_places`, which become
column metadata. Unknown keys are compile errors.

### `#[model(...)]`

| Key | Meaning |
|---|---|
| `table = "users"` | Table name. Default: `snake_case(TypeName)` (`BlogPost` → `blog_post`). No app prefix, no pluralisation |
| `ordering = ["name", "-created_at"]` | Default ordering. `-` means descending. Entries are field names; an unknown name is a compile error |
| `indexes(idx(columns = ["a", "b"], unique))` | Named multi-column indexes. Relation fields become `{field}_id` |
| `unique_together(["a", "b"], ..)` | Unique constraints, named `{table}_{columns}_uniq` |
| `checks(age_positive = "age >= 0")` | Named `CHECK` constraints. The SQL is written by the author |
| `managed = false` | Migrations skip the table |
| `many_to_many(tags(Tag, through_table = "..", source_column = "..", target_column = "..", related_name = ".."))` | Many-to-many. Defaults: `through_table = {table}_{name}`, `source_column = {snake(Model)}_id`, `target_column = {snake(Target)}_id`. Set both columns for a self-referential relation. `through = ThroughModel` uses an explicit through model and then `through_table` must be omitted |

### `#[field(...)]` ORM keys

| Key | Meaning |
|---|---|
| `primary_key` | Exactly one field |
| `auto` | Database-generated integer primary key (`i16`, `i32`, `i64`). A model is unsaved while the key equals its default. A primary key without `auto` is never unsaved |
| `unique`, `index` | Constraint and single-column index |
| `column = "name"` | Column name. Default: the field name, or `{field}_id` for relations |
| `db_default = 7 \| 1.25 \| true \| "text"` | Server-side default |
| `auto_now_add`, `auto_now` | `DbDefault::Now` at insert, and refresh on every save |
| `on_delete = "cascade" \| "protect" \| "set_null" \| "set_default" \| "do_nothing"` | Relations only. Default: `cascade`. `set_null` requires `Option<ForeignKey<..>>` |
| `related_name = ".."` | Reverse accessor on the target |
| `skip` | Not a column. Loaded as `Default::default()` |
| `max_length`, `max_digits`, `decimal_places` | Column metadata |

`#[field(default = ..)]` is the *validation* default (a Rust expression).
Timestamps use `auto_now_add` / `auto_now`, Django’s names.

### Generated API

- `User::name` is a typed `Field<User, String>` constant per column.
  `Book::author` is a `Field<Book, ForeignKey<Author>>` over `author_id`.
- Lookups exist only on suitable types, so `User::age.icontains(..)` does
  not compile. Why: [Typed field constants](https://ssraavi.github.io/siderite/internals/typed-fields/).
- Foreign keys get `book.fetch_author(&db)` returning `Arc<Author>`, or
  `Option<Arc<Author>>` for a nullable key. It is not named `author`
  because an associated constant and a method cannot share a name.
- Foreign keys are indexed unless they are unique. A `OneToOne` is unique.
- `related_name` on a foreign key adds `author.books(&db)`, a
  `QuerySet<Book>`. For a `OneToOne`, it adds an async `profile(&db)`
  returning `Option<Profile>`. The target model must be in the same crate
  (Rust’s orphan rule). Across crates, filter:
  `Book::objects(&db).filter(Book::author.eq(id))`.
- Each many-to-many adds `book.tags(&db)`, a `ManyToManyManager`. With
  `related_name`, it also adds a reverse queryset (a correlated `EXISTS`
  over the join table).
- Generic structs are not supported.
- `ForeignKey<T>` implements `Validate`, `Schema`, and `Dump` by delegating
  to `T::Pk`. OpenAPI shows the key type.

### Persistence

An `auto` primary key that still holds its default (`0`) means the object
is unsaved, so `save()` `INSERT`s. For a manual primary key, `save()` tries
an `UPDATE` and falls back to an `INSERT`, as Django does.

```rust
let mut user = User { id: 0, name: "Ann".into(), /* .. */ };
user.save(&db).await?;          // INSERT, fills user.id
user.name = "Annabel".into();
user.save(&db).await?;          // UPDATE
user.delete(&db).await?;
user.refresh(&db).await?;       // reload columns
```

`QuerySet::create`, `get_or_create`, `update_or_create`, `bulk_create`, and
`bulk_update` are on the queryset. Bulk writes send no signals. See
[QuerySets](https://ssraavi.github.io/siderite/guides/data/querysets/) and [Signals](https://ssraavi.github.io/siderite/guides/data/signals/).

### Column types

`DbType` maps a Rust type to SQL: integers and floats, `bool`, `String`,
`Vec<u8>`, `Decimal`, `Uuid`, `NaiveDate`, `NaiveTime`, `DateTime<Utc>`,
`TimeDelta`, `IpAddr`, JSON, and `Option<T>`. Canonical storage forms per
backend are in [Backends](https://ssraavi.github.io/siderite/guides/data/backends/).

### See also

- [Relations](https://ssraavi.github.io/siderite/guides/data/relations/)
- [Migrations](https://ssraavi.github.io/siderite/guides/data/migrations/)
- [Field attributes](https://ssraavi.github.io/siderite/reference/field-attributes/)

## QuerySets

A `QuerySet<M>` is a lazy, immutable query over one model. Builder methods
consume and return the queryset and never perform I/O. Terminal methods
(`all`, `get`, `count`, `update`, …) run the compiled `QueryPlan` on the
queryset’s `Db`. Clone a queryset to branch from a common base.

```rust
let adults = User::objects(&db)
    .filter(User::age.ge(18).and(User::name.icontains("ann")))
    .order_by([User::created_at.desc()])
    .limit(20)
    .all()
    .await?;
```

Mistakes that can only be detected while building (an unknown annotation
name, a filter on a window function) are remembered and returned by the
next terminal method, so builder chains stay infallible.

The method list with signatures is in [QuerySet API](https://ssraavi.github.io/siderite/reference/queryset/).

### Lookups

`#[derive(Model)]` generates `User::name: Field<User, String>`. Lookups are
inherent methods that exist only where they make sense:

| Method | Typical types |
|---|---|
| `eq`, `ne`, `lt`, `le`, `gt`, `ge` | comparable |
| `in_iter`, `in_subquery` | any |
| `is_null` | any (or `eq(None::<T>)`, which compiles to `IS NULL`) |
| `contains`, `startswith`, `endswith` | strings |
| `icontains`, `istartswith`, `iendswith`, `iexact` | strings, case-insensitive |
| `regex` | strings; capability `Regex` |
| `range` | comparable |

Boolean combination is `.and()` / `.or()` on `Expr`. Related traversal is
`Post::author.join(Author::name)` — a field of `Post` typed `String`,
resolved into a `JOIN` when compiled. See [Relations](https://ssraavi.github.io/siderite/guides/data/relations/).

### Reads

| Method | Result |
|---|---|
| `all()` | `Vec<M>` |
| `all_annotated()` | `Vec<(M, Row)>` when annotations are present |
| `first()` / `last()` | `Option<M>` |
| `earliest(field)` / `latest(field)` | `M` |
| `get(predicate)` | `M`; `DoesNotExist` or `MultipleObjectsReturned` |
| `count()` | `u64` |
| `exists()` | `bool` |
| `contains(&object)` | `bool` (by primary key) |
| `paginate(page, per_page)` | `Page<M>` with `total_pages()` |
| `after(token)` / `before(token)` + `cursor_page(n)` | `CursorPage<M>` (`next`, `previous`) |
| `in_bulk(keys)` | map of primary key → model |
| `rows()` | `Vec<Row>` |
| `values(fields)` | `Vec<Row>` of named columns |
| `values_list::<T>(fields)` | decoded tuples |
| `aggregate(fields)` | a single `Row` of aggregates |

`count`, `exists`, and `aggregate` drop ordering and row locks (PostgreSQL
rejects `ORDER BY` next to a bare aggregate). A plan with limit, offset,
distinct, grouping, or set operations is wrapped:
`SELECT COUNT(*) FROM (..) AS "counted"`.

### Filtering, ordering, paging

```rust
User::objects(&db)
    .filter(User::age.ge(18))
    .exclude(User::name.eq("admin"))
    .order_by([User::name.asc()])
    .reverse()
    .limit(10)
    .offset(20)
    .distinct()
```

- `none()` makes every terminal return empty without touching the database.
- `using(&db)` rebinds the queryset to a handle you already hold.
- `distinct_on([User::name])` needs `Feature::DistinctOn` (PostgreSQL).
- `select_for_update()`, `nowait()`, `skip_locked()` need row locking and
  belong inside `Db::transaction`. See [Transactions](https://ssraavi.github.io/siderite/guides/data/transactions/).

### Cursor pagination

`paginate` counts and uses `OFFSET`. For long or fast-changing lists use
`cursor_page`, which seeks past the last row of the previous page:

```rust
let qs = Book::objects(&db).order_by([Book::likes.desc()]);
let page = qs.clone().cursor_page(20).await?;
let more = qs.clone().after(&page.next.unwrap()).cursor_page(20).await?;
let back = qs.before(&more.previous.unwrap()).cursor_page(20).await?;
```

- One statement per page (`LIMIT n + 1`, no count). `CursorPage` has
  `items`, `next` and `previous`; `None` marks the last and first page.
- The primary key is appended to the ordering, so every row has a distinct
  position. Ordering terms must be plain model columns; `distinct`,
  grouping, set operations, `limit`/`offset` and row locks are rejected.
- Nulls sort last ascending and first descending on every backend.
- A token is bound to the table, filters and ordering that issued it. A bad
  or foreign token is `OrmError::Cursor` with code `cursor.E001` to
  `cursor.E004` (HTTP 400). Tokens are validated but not signed.
- PostgreSQL, MySQL and SQLite are supported; MongoDB pages non-null
  ordering columns only; Redis fails with a capability error.
- Rows that exist for the whole iteration are returned exactly once, however
  rows are inserted or deleted meanwhile.

For the HTTP side see [Extractors](https://ssraavi.github.io/siderite/guides/http/extractors/#cursor-pagination).

### Annotations and grouping

`annotate("n", expr)` / `alias("n", expr)` name an expression. Later
`filter`, `order_by`, and `project` calls refer to it with `Expr::col("n")`.
The expression is inlined, because PostgreSQL does not allow output aliases
in `WHERE` or `HAVING`.

A predicate containing an aggregate becomes `HAVING`. When the projection
contains aggregates, the other projected expressions become `GROUP BY` and
the model’s default ordering is dropped. Group with
`project([..]).annotate(..)`. A filter on a window function is an error.

Windows use the database default frame unless `rows` or `range` sets one.
Frames apply to aggregates, `FirstValue` and `LastValue`; `RANGE` offsets
need exactly one ordering term.

```rust
use siderite::orm::{FrameBound, Sum, Window, WindowFunc};

let moving = Window::over(WindowFunc::Aggregate(Sum::of(Sale::amount)))
    .order_by([Sale::day.asc()])
    .rows(FrameBound::Preceding(6), FrameBound::CurrentRow);
let rows = Sale::objects(&db).annotate("week", moving).all_annotated().await?;
```

```rust
use siderite::orm::expr::Aggregate;

let row = User::objects(&db)
    .aggregate([Aggregate::Count.star().alias("n")])
    .await?;
```

### Set operations

`union`, `union_all`, `intersection`, and `difference` take another
`QuerySet<M>` and return `Result`. Combining querysets bound to different
databases is `QueryError::InvalidPlan` before any SQL is sent. A
transaction handle counts as its pool.

### Writes

| Method | Result |
|---|---|
| `create(object)` | insert and return `M` (fills an `auto` pk) |
| `get_or_create(defaults, object)` | `(M, created)` |
| `update_or_create(...)` | update or insert |
| `update([(field, value), ...])` | `u64` rows |
| `delete()` | `u64` rows |
| `bulk_create(objects)` | `Vec<M>` |
| `bulk_update(objects, fields)` | `u64` |

A queryset with joins, a limit, or distinct becomes
`WHERE pk IN (SELECT pk ..)` for `update` / `delete`. Bulk operations and
queryset `update` / `delete` send **no signals** — they never load
instances. See [Signals](https://ssraavi.github.io/siderite/guides/data/signals/).

### Subqueries

`QuerySet::subquery(field)` and `exists_expr()` stamp the plan with the
database they were built on. Running a query or bulk write that contains a
subquery from another database fails with `QueryError::InvalidPlan` before
any SQL is sent.

### See also

- [QuerySet API](https://ssraavi.github.io/siderite/reference/queryset/)
- [QueryPlan IR](https://ssraavi.github.io/siderite/internals/query-plan/)
- [Backends](https://ssraavi.github.io/siderite/guides/data/backends/)

## Relations

Relations are typed on the model. `ForeignKey<T>` and `OneToOne<T>` store
the primary key, optionally cache the loaded object, and serialize as the
key. Validation and JSON Schema follow `T::Pk`.

### Foreign keys and one-to-one

```rust
#[derive(Model, Serialize, Deserialize, Schema, Debug, Clone)]
#[model(table = "todos")]
pub struct Todo {
    #[field(primary_key, auto)]
    pub id: i64,
    pub title: String,
    #[field(related_name = "todos")]
    pub owner: ForeignKey<User>,
}
```

- Column default: `{field}_id`.
- `on_delete` default: `cascade`. `set_null` requires
  `Option<ForeignKey<..>>`.
- Fetch: `todo.fetch_owner(&db).await?` → `Arc<User>` (or `Option<Arc<User>>`
  when the field is optional).
- Reverse: `user.todos(&db)` is a `QuerySet<Todo>` because of
  `related_name`. The target must be in the same crate.
- A `OneToOne` is unique. Reverse accessor is an async method returning
  `Option<Profile>`.

Join a related field in a filter or projection:

```rust
Todo::objects(&db)
    .filter(Todo::owner.join(User::name).eq("ann"))
    .all()
    .await?;
```

`Todo::owner.join(User::name)` is a field of `Todo` typed `String`. Further
hops compose (`author.join(Author::team).join(Team::name)`). Joins get a
stable alias (`owner`, `owner__team`). A non-null `ForeignKey<T>` compiles
to `INNER JOIN`, which lets the database reorder joins; from the first
`Option<ForeignKey<T>>` hop on, the path uses `LEFT JOIN`, so rows with an
unset key are kept. A non-null key that points at a missing row (possible
without a constraint, as on MongoDB) drops the row.

### Many-to-many

Declared on the model, not as a struct field (there is no column and no
serialized form):

```rust
#[model(
    table = "posts",
    many_to_many(tags(Tag, through_table = "post_tags", related_name = "posts"))
)]
pub struct Post { /* .. */ }

let tags = post.tags(&db);
tags.add([&tag], &db).await?;
tags.remove([&tag], &db).await?;
tags.set([&tag], &db).await?;
tags.clear(&db).await?;
let names = tags.queryset().all().await?;
```

Defaults: `through_table = {table}_{name}`, `source_column =
{snake(Model)}_id`, `target_column = {snake(Target)}_id`. Set both columns
explicitly for a self-referential relation. `through = ThroughModel` uses
an explicit through model whose table is the join table; omit
`through_table` then.

`related_name` adds a reverse queryset on the target (a correlated `EXISTS`
over the join table).

### `select_related` and `prefetch_related`

```rust
let todos = Todo::objects(&db)
    .select_related(Relation::new(Todo::owner, |t| &mut t.owner))
    .all()
    .await?;
```

`select_related` adds a `JOIN` and fills the cached object on each
`ForeignKey` / `OneToOne` so later `fetch_*` does not hit the database.

`prefetch_related` issues one follow-up query per relation and batch
(`WHERE key IN (..)`, sized to the backend's bind budget) and attaches the
rows, never one query per parent.

- **Forward keys:** pass a `Relation`. Chains such as
  `Relation::new(Book::author, |b| &mut b.author).then(..)` cost one query
  per hop.
- **Reverse keys and many-to-many:** declare a `RelatedSet<T>` field with
  `#[field(skip)]` (add `#[serde(skip)]` if the model derives `Validate`
  or `Schema`) and prefetch it. A many-to-many costs two queries: the
  join table, then the targets.
- **Nesting:** `Prefetch::then` prefetches from the loaded targets, and
  `Prefetch::queryset` filters or orders them.

```rust
#[derive(Model)]
struct User {
    #[field(primary_key, auto)]
    id: i64,
    #[field(skip)]
    todos: RelatedSet<Todo>,
}

let users = User::objects(&db)
    .prefetch_related(
        Prefetch::reverse(Relation::new(Todo::owner, |t| &mut t.owner), |u| {
            &mut u.todos
        })
            .queryset(Todo::objects(&db).order_by([Todo::id.asc()]))
            .then(Prefetch::many_to_many("tags", |t| &mut t.tag_set)),
    )
    .all()
    .await?;
for todo in users[0].todos.iter() { /* todo.tag_set is loaded too */ }
```

`Prefetch::many_to_many_reverse("tags", slot)` loads the same relation from
the target side (`tag.todos`). A `RelatedSet` compares equal regardless of
contents, serializes as the loaded list (`null` when unloaded), and
deserializes as unloaded.

MongoDB compiles relation traversals and `select_related` to
`$lookup` and `$unwind` stages.

### Across crates

Reverse accessors are inherent methods generated by the *declaring* model’s
derive. When the target is in another crate, filter by key:

```rust
Book::objects(&db).filter(Book::author.eq(id)).all().await?;
```

### See also

- [Models](https://ssraavi.github.io/siderite/guides/data/models/)
- [Signals](https://ssraavi.github.io/siderite/guides/data/signals/) — `m2m_changed`
- [Backends](https://ssraavi.github.io/siderite/guides/data/backends/) — join support

## Transactions

Transactions are scoped closures. The closure receives a `Db` bound to the
open transaction — the same type as the pool handle.

```rust
db.transaction(|tx| async move {
    let mut user = User::objects(&tx).get(User::id.eq(1)).await?;
    user.name = "Ann".into();
    user.save(&tx).await?;
    tx.on_commit(|| tracing::info!("committed"));
    Ok::<_, OrmError>(())
}).await?;
```

- Returning `Ok` commits; `Err` rolls back.
- Cancelling a closure, child savepoint or statement makes the whole
  transaction unusable. The outer scope cannot commit its writes, even if
  application code catches the cancellation or panic and returns success.
- Overlapping statements and sibling scopes return `TransactionBusy`.
  While a child is active, use its handle; the parent is temporarily inactive.
  Recursive nesting through the child remains supported.
- Handles retained after a completed scope cannot execute or register
  commit hooks. Hooks of cancelled or rolled-back scopes are discarded.
- Cancellation during COMMIT can leave the database outcome unknown;
  resolve the operation outcome before retrying an insert.
- Calling `transaction` on a transaction handle creates a savepoint.
  `on_commit` hooks registered inside a savepoint that rolls back are
  discarded.
- `transaction_with(IsolationLevel::..)` accepts only the levels the
  backend lists. SQLite lists only `Serializable`. Any other level is a
  capability error raised before any I/O.
- Inside the closure, use `tx` and not the outer `db`. On a one-connection
  pool such as `sqlite::memory:`, the outer handle would wait forever for a
  second connection.

`on_commit` is the place for mail, webhooks, and cache invalidation. Outside
a transaction the hook runs immediately.

### Isolation and locking

| Backend | Isolation levels | Savepoints | `select_for_update` |
|---|---|---|---|
| PostgreSQL | read committed, repeatable read, serializable | yes | yes, plus `nowait`, `skip_locked` |
| SQLite | serializable only | yes | capability error |
| MySQL | all three | yes | yes, plus `nowait`, `skip_locked` |
| MongoDB | none requestable | no (flat transactions) | capability error |

`select_for_update()` keeps locks until the surrounding transaction ends.
Use it inside `Db::transaction`. Outside one, PostgreSQL releases the locks
immediately. PostgreSQL refuses `FOR UPDATE` on the nullable side of an
outer join: do not combine it with `select_related` or filters through
nullable foreign keys.

MongoDB transactions need a replica set. Nested `Db::transaction` and
`bulk_create` on a transactional MongoDB handle are capability errors (no
savepoints).

### See also

- [Signals](https://ssraavi.github.io/siderite/guides/data/signals/) — receivers run on the operation’s `Db`
- [Backends](https://ssraavi.github.io/siderite/guides/data/backends/)
- [Testing](https://ssraavi.github.io/siderite/guides/production/testing/) — `TestDatabase::isolated`

## QuerySet API

`QuerySet<M>` is a lazy query over one model. Builders consume `self` and
return `Self` (or `Result<Self, QueryError>` for set operations). Terminals
are `async` and talk to the queryset’s `Db`. Clone to branch.

Narrative guide: [QuerySets](https://ssraavi.github.io/siderite/guides/data/querysets/).

### Construction

| Method | Returns | Notes |
|---|---|---|
| `M::objects(&db)` | `QuerySet<M>` | default ordering from `ModelMeta` |
| `using(&Db)` | `Self` | rebind to a handle you already hold |
| `db()` | `&Db` | |
| `plan()` | `&QueryPlan` | |

### Builders

| Method | Notes |
|---|---|
| `filter(Expr)` | AND with the existing predicate |
| `exclude(Expr)` | AND NOT |
| `order_by([OrderExpr])` | replaces default ordering |
| `reverse()` | flip direction |
| `limit(u64)` / `offset(u64)` | |
| `distinct()` | `DISTINCT` |
| `distinct_on([Expr])` | PostgreSQL; capability `DistinctOn` |
| `none()` | terminals return empty without I/O |
| `aliased(name)` | name the source for correlated subqueries |
| `select_for_update()` / `nowait()` / `skip_locked()` | row locking |
| `annotate(name, Expr)` / `alias(name, Expr)` | named expressions; later `Expr::col("name")` |
| `project([SelectExpr])` | restrict / reshape the SELECT list |
| `select_related(Relation)` | JOIN and fill FK cache |
| `prefetch_related(Prefetch)` | follow-up query |
| `union` / `union_all` / `intersection` / `difference` | `Result<Self, QueryError>`; same database only |

### Read terminals

| Method | Returns |
|---|---|
| `all()` | `Vec<M>` |
| `all_annotated()` | `Vec<(M, Row)>` |
| `first()` / `last()` | `Option<M>` |
| `earliest(field)` / `latest(field)` | `M` |
| `get(Expr)` | `M` (`DoesNotExist` / `MultipleObjectsReturned`) |
| `count()` | `u64` |
| `exists()` | `bool` |
| `contains(&M)` | `bool` |
| `paginate(page, per_page)` | `Page<M>` (`total_pages()`) |
| `cursor_page(limit)` after `after(token)` / `before(token)` | `CursorPage<M>` (`items`, `next`, `previous`) |
| `in_bulk(keys)` | map pk → model |
| `rows()` | `Vec<Row>` |
| `values([SelectExpr])` | `Vec<Row>` |
| `values_list::<T>([SelectExpr])` | decoded tuples |
| `aggregate([SelectExpr])` | `Row` |

### Write terminals

| Method | Returns |
|---|---|
| `create(M)` | `M` (fills `auto` pk) |
| `get_or_create(...)` | `(M, bool)` |
| `update_or_create(...)` | `M` |
| `update([(field, value), ...])` | `u64` |
| `delete()` | `u64` |
| `bulk_create(Vec<M>)` | `Vec<M>` |
| `bulk_update(objects, fields)` | `u64` |

Bulk writes and queryset `update` / `delete` send no signals.

### Subqueries

| Method | Returns |
|---|---|
| `subquery(field)` | `QueryPlan` stamped with this queryset’s database |
| `exists_expr()` | `Expr` (`EXISTS`) |

A plan whose nested subquery was built against another database is
`QueryError::InvalidPlan` before any SQL is sent.

### See also

- [QuerySets](https://ssraavi.github.io/siderite/guides/data/querysets/)
- [Relations](https://ssraavi.github.io/siderite/guides/data/relations/)
- [QueryPlan IR](https://ssraavi.github.io/siderite/internals/query-plan/)

## Further detail

### Decisions

| Topic | Decision | Why |
|---|---|---|
| Where the database comes from | `User::objects(&db)` captures a `Db` handle, and terminal methods take no argument (`.all().await`). `Db` is a cheap clone that points either at a pool or at an open transaction. | There is no global connection registry. The same code runs inside and outside transactions. Tests get isolated databases. |
| Field references | The derive generates associated constants `User::name: Field<User, String>`. Lookups exist only on suitable types, so `User::age.icontains(..)` does not compile. | This is ADR decision A. Rust has no keyword arguments, so Django's `name__icontains=` is not possible. |
| Related traversal | `Post::author.join(Author::name)` returns a field of `Post` typed `String`. It is resolved into a JOIN when the query is compiled. | Typed, and composable across several hops. |
| Model metadata | A `&'static ModelMeta` built at compile time: fields, relations, indexes, constraints and ordering. | One source of truth for querysets, the migration autodetector and the DDL. |
| `default = "now"` (spec §23) | `#[field(auto_now_add)]` and `#[field(auto_now)]`, Django's names. | `#[field(default = ..)]` is already the *validation* default, a Rust expression, in the shared `#[field]` attribute. |
| Many-to-many | Declared on the model with `#[model(many_to_many(tags(Tag, through_table = "post_tags", related_name = "posts")))]`. Accessed through the generated `post.tags(&db)`, which returns a `ManyToManyManager`. | There is no column and no serialized form, so a struct field would have to be skipped or built everywhere. |
| Unsaved objects | An `auto` primary key that still holds its default (`0`) means the object is unsaved, so `save()` INSERTs. For a manual primary key, `save()` tries an UPDATE and falls back to an INSERT, as Django does. | Spec §23 uses `id: i64`, not `Option<i64>`. |
| Relations across crates | Reverse accessors (`author.books(&db)`) are inherent methods generated by the *declaring* model's derive. The target must therefore be in the same crate. | This is Rust's orphan rule. When the target is in another crate, use `Book::objects(&db).filter(Book::author.eq(id))`. |

### Contract (committed before implementation)

* `siderite_orm::Model`: `type Pk`, `META`, `pk`, `set_pk`, `is_unsaved`, `to_values`, `from_row(row, prefix)`, a provided `from_row_mut(&mut row, prefix)` (overridden by the derive to move values out of the row), a provided `from_cells(&mut dyn Cells, &ColumnPlan)` (overridden by the derive to read the column positions resolved once per result; the default forwards to `from_row_mut`), and a provided `objects(&Db)`.
* `ModelMeta`, `FieldMeta`, `RelationMeta`, `ManyToManyMeta`, `IndexMeta`, `ConstraintMeta`, `OnDelete`, `DbDefault`.
* `DbType`: maps a Rust type to its `SqlType`, nullability and `Value`. It is implemented for the integer and float families, `bool`, `String`, `Vec<u8>`, `Decimal`, `Uuid`, `NaiveDate`, `NaiveTime`, `DateTime<Utc>`, `TimeDelta`, `IpAddr`, JSON and `Option<T>`. Each type has a canonical text fallback, listed in `types.rs`.
* `ForeignKey<T>` and `OneToOne<T>`: store the primary key, optionally cache the loaded object, and serialize as the key. Validation and JSON Schema follow `T::Pk`.
* `WritePlan`: `Insert`, `Update` or `Delete`, with optional `RETURNING`. Checked against backend capabilities.
* `Executor`, `Backend` and `Transaction`: adapter traits. `Db` handles `transaction`, `transaction_with(isolation)`, savepoints, `on_commit`, `raw_sql` and `raw_execute`. `Databases` maps aliases to handles; a `DatabaseRouter` picks the alias per model ([DATABASE_ROUTING.md](DATABASE_ROUTING.md)).
* Subquery plans remember their database. `QuerySet::subquery` and `exists_expr` stamp a `PlanOrigin` on the plan; `Db` rejects a query or bulk write whose nested subquery was built against another database (`QueryError::InvalidPlan`) before any SQL is sent. A transaction handle counts as its pool.
* Model signals (`pre_save`, `post_save`, `pre_delete`, `post_delete`, `m2m_changed`) attach with `Db::with_signals` ([SIGNALS.md](SIGNALS.md)).
* `crates/siderite-backends/tests/reference_model.rs` contains hand-written `Author`/`Book` implementations. This is exactly the shape the derive must generate.

#### Native SQLite

`sqlite-native`, the default feature of `siderite-backends`, provides
`sqlite::native::{NativeSqliteBackend, NativeSqliteOptions}` on rusqlite,
the only SQLite backend. It accepts SQLx's SQLite URL forms and keeps the
former SQLx backend's binding, decoding, multi-statement and schema
transaction behaviour. `any::connect(url)` picks it for `sqlite:` URLs.

```rust
use siderite_backends::sqlite::native::{
    JournalMode, NativeSqliteBackend, NativeSqliteOptions,
};
use siderite_orm::Db;

let backend = NativeSqliteBackend::connect_with(
    "sqlite://app.db?mode=rwc",
    NativeSqliteOptions {
        journal_mode: Some(JournalMode::Wal),
        ..NativeSqliteOptions::default()
    },
)
.await?;
let db = Db::new(backend);
```

Reads run inline on `readers` connections (default 10); writes,
transactions and schema changes queue for one writer connection behind the
write gate and run on Tokio's blocking pool. `Dispatch` changes either
side. Group commit is not available on the native backend yet.

`single_process: true` opens the file through SQLite's `unix-excl` VFS:
the process takes one exclusive lock on the database and keeps the WAL
index in memory, so a read no longer makes `fcntl` locking calls. The
backend's own connections behave as before, and durability is unchanged.
The price is that **no other process can use the database while the app
has it open** (a second server, a CLI migration, a `sqlite3` shell): it
fails with "database is locked" after its busy timeout, and connecting
fails the same way if another process already has the file open. Off by
default; Unix and read-write file databases only.

#### Native MySQL

Enable `mysql-native` on `siderite-backends` for
`mysql::native::{NativeMySqlBackend, NativeMySqlOptions}`, the only MySQL
backend.

```rust
use siderite_backends::mysql::native::NativeMySqlBackend;
use siderite_orm::Db;

let backend = NativeMySqlBackend::connect(&database_url).await?;
let db = Db::new(backend.clone());
// Release all transaction handles before closing the pool.
backend.close().await?;
```

`connect_with` accepts a connection count, maximum waiting callers and
checkout deadline. Defaults are 10 connections, 100 waiters and 10 seconds.
Startup warms every configured slot. `warm` can repeat this after schema
setup, provided application traffic has not started. Excess admission and
expired checkout fail explicitly; application-level retries require their
own policy.

Clean compiled ORM operations reuse configured prepared-statement sessions.
Raw SQL invalidates cached table metadata and retires its connection after
use; raw operations inside a transaction retain that session until the
transaction finishes. Schema scopes likewise pin and then retire a session,
releasing session locks. An interrupted exchange or unfinished transaction
retires its socket, and an escaped interrupted handle becomes unusable.
Writes are never automatically retried after a transport failure or an
unknown commit outcome.

The adapter keeps the RETURNING engine and canonical value contract of the
former SQLx backend. Native URL options follow mysql_async's syntax. It
passes the live MySQL, TLS and migration crash/lock/recovery suites.

### Model attributes

`#[derive(Model)]` reads `#[model(...)]` on the struct and the ORM keys of `#[field(...)]`. One struct can derive `Model, Validate, Schema, Serialize, Deserialize`: `Validate` and `Schema` ignore the ORM keys, and `Model` ignores the validation keys except `max_length`, `max_digits` and `decimal_places`, which become column metadata. Unknown keys are compile errors.

### Cursor pagination

`QuerySet::paginate` counts and uses `OFFSET`, which gets slow on long lists
and shifts rows between pages that change. `cursor_page` (keyset
pagination) seeks past the last row of the previous page instead:

```rust
let qs = Book::objects(&db).order_by([Book::likes.desc()]);
let page = qs.clone().cursor_page(20).await?;          // CursorPage<Book>
let more = qs.clone().after(&page.next.unwrap()).cursor_page(20).await?;
let back = qs.before(&more.previous.unwrap()).cursor_page(20).await?;
```

* `CursorPage<M>` has `items`, `next` and `previous`: opaque strings, `None`
  at the last and first page. There is no total; count separately if needed.
  Pass `next` to `after` and `previous` to `before` (an `after` token given
  to `before` is rejected). Using both on one queryset is an error.
* **One statement per page**: the seek predicate plus `LIMIT n + 1`; the
  extra row only says whether `next` (or `previous`) exists. Related rows
  follow `select_related` / `prefetch_related` as for `all()`.
* **Ordering is total.** The `order_by` terms (or the model's `ordering`) are
  used in order and the primary key is appended ascending unless present.
  Terms must be plain columns of the model: no expressions, annotations,
  related columns or JSON columns. A queryset with `distinct`, grouping,
  `having`, set operations, `limit`/`offset` or row locks is an
  `InvalidPlan` error, as is `limit == 0`.
* **Nulls sort last ascending and first descending**, on every backend (a
  nullable term adds an `IS NULL` sort key; non-null columns add none, so
  indexes keep serving the order). Mixed directions are supported: the seek
  predicate is the expanded `(a > v1) OR (a = v1 AND b > v2) ...` form, not
  a row-value comparison.
* **A token belongs to its list.** It stores the ordering values of one row
  and a 64-bit fingerprint (SHA-256) of the table, the filter with its bound
  values and the ordering; `limit`, related-object loading and the seek
  itself are not part of it. The client repeats its filters with each
  request. The fingerprint hashes the filter's `Debug` form, so a siderite
  upgrade can turn old tokens into `cursor.E003`; clients restart from the
  first page.
* **Tokens are validated, not trusted**: unpadded base64url of version `1`,
  fingerprint, direction (`a`/`b`) and one tagged value per term (null, i64,
  text, f64, bool, bytes, timestamp, date, uuid, decimal, time), at most
  1 KiB. A bad token is `OrmError::Cursor(CursorError)` with a stable code:
  `cursor.E001` malformed (not base64url, too long, truncated, bad value
  encoding or wrong direction), `E002` unknown version, `E003` another
  query's token, `E004` values that do not fit the ordering (count or type;
  a null for a non-null term). `ApiError` answers `400` with that code.
  Tokens are not signed.
* **Empty pages keep their place.** A forward page that comes back empty
  still returns `previous` (the position of the cursor row); going back
  from it lists the rows before that position.
* **Consistency**: rows that exist for the whole iteration and whose
  ordering values do not change are returned exactly once, whatever is
  inserted or deleted meanwhile. A row whose ordering values change can be
  skipped or repeated. Rows inserted behind the cursor are not seen.

| Backend | Status |
|---|---|
| PostgreSQL, MySQL, SQLite | supported, nullable terms included |
| MongoDB | supported for non-null ordering columns; a nullable term fails with `Feature::NullableKeyset` |
| Redis | `Feature::KeysetPagination` capability error |

Unsupported combinations fail with a capability error before any query. Back
the order with an index on the ordering columns plus the primary key so a
page is a range scan. The semantics are specified in
[plans/CURSOR_PAGINATION.md](plans/CURSOR_PAGINATION.md) and held to the
fixtures in `crates/siderite-orm/tests/cursor_contract.json`.

### Prefetch parameter admission

Prefetch constructs each source key's canonical identity once and uses a
hash set to deduplicate keys. Repeated references share loaded objects;
target queries are batched, without one query per source object. An explicit
prefetch queryset uses its own database's capabilities. SQL adapters count
its full compiled bind parameters before allocating the remaining IN-list
budget; NULL literals do not consume placeholders. Exhausted budgets fail
before target I/O. Empty target querysets skip parameter counting and I/O.

`Backend::read_parameter_count` returns an exact compiled read bind count;
SQL extension backends must implement it to support bounded prefetch.
`Db::read_parameter_count` exposes the same no-I/O diagnostic. Unknown SQL
counts fail explicitly. MongoDB batching uses its document batch capacity.
Sliced target querysets spanning multiple bind batches are rejected because
repeating a limit/offset per batch would change the queryset's meaning.

### Session setup

The native backends configure every new connection themselves: UTC on
PostgreSQL and MySQL, plus MySQL's SQL mode and `GROUP_CONCAT` length.
Native PostgreSQL runs extra statements first with
`NativePgOptions::session_setup`:

```rust
use siderite_backends::postgres::native::{NativePgBackend, NativePgOptions};

let backend = NativePgBackend::connect_with(
    &database_url,
    NativePgOptions {
        session_setup: vec!["SET application_name = 'my-app'".into()],
        ..NativePgOptions::default()
    },
)
.await?;
```

A setup statement must leave no transaction or lock open; its failure fails
the connection. Native MySQL takes its options through
`connect_options(Opts, limits)` (see the TLS guide).

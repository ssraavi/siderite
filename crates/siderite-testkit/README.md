# siderite-testkit

In-process testing helpers for [siderite] applications: a `TestClient`
that drives an `App` without opening a socket, and `TestDatabase`
fixtures with per-test isolation.

## Installation

```toml
[dev-dependencies]
siderite-testkit = "0.2"
```

## `TestClient`

```rust
use siderite_testkit::TestClient;

#[tokio::test]
async fn creates_and_reads_users() -> Result<(), Box<dyn std::error::Error>> {
    let client = TestClient::new(app());

    let created = client
        .post_json("/users", &NewUser { name: "ann".into() })
        .await?;
    assert_eq!(created.status, 201);

    let response = client.get("/users/1").await?;
    assert_eq!(response.status, 200);
    let user: User = response.json()?;
    assert_eq!(user.name, "ann");
    Ok(())
}
```

- Requests: `get`, `delete`, `post_json`, `post_raw(path, content_type,
  body)`, and `send(Request<Body>)` for anything else (`http` is
  re-exported).
- A `TestResponse` has `status`, `headers`, `body`, `json::<T>()`,
  `text()` and `content_type()`.
- `TestClient::new` panics on a misconfigured app (duplicate routes, bad
  paths, OpenAPI errors); `try_new` returns the error.
- `TestClient::start(app)` also runs startup hooks, like `App::run`
  without a socket; `shutdown()` runs the shutdown hooks.

Test-only configuration goes on the builder:

```rust
let client = TestClient::builder(app())
    .override_value(FakeMailer::default())
    .override_dependency::<CurrentUser, _, _>(|_head| async {
        Ok(CurrentUser::admin())
    })
    .with_database("default", test_db.db().clone())
    .build();
```

## `TestDatabase`

```rust
use siderite_testkit::TestDatabase;

let db = TestDatabase::sqlite_memory()
    .await?
    .with_models(&[Author::META, Post::META])
    .await?;

// Everything inside `isolated` is rolled back afterwards.
db.isolated(|tx| async move {
    Author { id: 0, name: "ann".into() }.save(&tx).await.unwrap();
    assert_eq!(Author::objects(&tx).count().await.unwrap(), 1);
})
.await?;
assert_eq!(Author::objects(db.db()).count().await?, 0);
```

| Method | Does |
|---|---|
| `sqlite_memory()` | A fresh in-memory SQLite database (feature `sqlite`, on by default) |
| `from_db(db)` | Wraps any `Db`, for PostgreSQL, MySQL or MongoDB tests |
| `with_models(&[..])` | Creates tables, indexes, constraints and join tables |
| `with_migrations(dir)` | Applies every migration file in `dir` |
| `with_signals(signals)` | Attaches a signal registry |
| `db()`, `into_db()` | The `Db` |
| `isolated(f)` | Runs `f(Db)` in a transaction that is always rolled back |

Inside `isolated`, use only the `Db` passed to the closure: an in-memory
SQLite database has one connection and the transaction holds it. Because
every isolated test rolls back, tests can share one database. Tests that
need real commits (for example `on_commit` hooks) should use a fresh
`sqlite_memory()` each.

## Features

| Feature | Enables |
|---|---|
| `sqlite` (default) | `TestDatabase::sqlite_memory` |

## Documentation

- [Testing guide][guide]: also covers running the PostgreSQL, MySQL,
  MongoDB and Redis suites with Docker
- [API documentation][docs]
- [Changelog][changelog]

## License

Licensed under either of [Apache License, Version 2.0][apache] or
[MIT license][mit] at your option.

[siderite]: https://github.com/ssraavi/siderite
[guide]: https://ssraavi.github.io/siderite/guides/production/testing/
[docs]: https://docs.rs/siderite-testkit
[changelog]: https://github.com/ssraavi/siderite/blob/master/CHANGELOG.md
[apache]: https://github.com/ssraavi/siderite/blob/master/LICENSE-APACHE
[mit]: https://github.com/ssraavi/siderite/blob/master/LICENSE-MIT

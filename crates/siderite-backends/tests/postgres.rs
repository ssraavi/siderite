//! PostgreSQL end-to-end tests.
//!
//! These tests are explicitly ignored in offline runs. Select --ignored
//! with the documented service URL to run them; missing configuration fails.
//! Each test owns a disposable schema/database or a unique Redis namespace.
//! Shared application data and Redis FLUSH commands are not used.
#![cfg(feature = "postgres-native")]
#![allow(clippy::unwrap_used)]

mod common;

use common::{Author, Book, Event, Tag, seed, titles};
use siderite_backends::postgres::native::{NativePgBackend, NativePgOptions};
use siderite_backends::postgres::scope::{Scope, scoped};
use siderite_orm::Executor as _;
use siderite_orm::functions::case;
use siderite_orm::{
    ArrayAgg, BackendError, Count, Db, Expr, IsolationLevel, Model, ModelOps, OrmError, Relation,
    RowNumber, StdDev, Sum, Value, params,
};

const SCHEMA: &str = "
    CREATE TABLE teams (id BIGSERIAL PRIMARY KEY, name TEXT NOT NULL);
    CREATE TABLE authors (
        id BIGSERIAL PRIMARY KEY, name VARCHAR(100) NOT NULL, age INTEGER,
        team_id BIGINT REFERENCES teams(id) ON DELETE SET NULL);
    CREATE TABLE tags (slug TEXT PRIMARY KEY, label TEXT NOT NULL);
    CREATE TABLE books (
        id BIGSERIAL PRIMARY KEY, title TEXT NOT NULL,
        author_id BIGINT NOT NULL REFERENCES authors(id) ON DELETE CASCADE,
        pages INTEGER, price NUMERIC(8,2) NOT NULL, likes BIGINT NOT NULL,
        dislikes BIGINT NOT NULL, published DATE NOT NULL);
    CREATE TABLE book_tags (
        book_id BIGINT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
        tag_slug TEXT NOT NULL REFERENCES tags(slug) ON DELETE CASCADE,
        PRIMARY KEY (book_id, tag_slug));
    CREATE TABLE notes (
        id BIGSERIAL PRIMARY KEY, body TEXT NOT NULL,
        created_at TIMESTAMPTZ NOT NULL, updated_at TIMESTAMPTZ NOT NULL);
    CREATE TABLE events (
        id UUID PRIMARY KEY, at TIMESTAMPTZ NOT NULL, day DATE NOT NULL, clock TIME NOT NULL,
        payload JSONB NOT NULL, blob BYTEA NOT NULL, score DOUBLE PRECISION);
    CREATE TABLE nullables (
        id BIGSERIAL PRIMARY KEY, t TEXT, u UUID, ts TIMESTAMPTZ, j JSONB, n NUMERIC, d DATE);
";

/// A database handle on a private schema, dropped by [`cleanup`](Self::cleanup).
struct TestDb {
    db: Db,
    admin: NativePgBackend,
    schema: String,
}

impl TestDb {
    async fn open() -> Option<Self> {
        let Some(url) = std::env::var("DATABASE_URL")
            .ok()
            .filter(|u| u.starts_with("postgres"))
        else {
            panic!("live postgres tests require DATABASE_URL");
        };
        let schema = format!("siderite_test_{}", uuid::Uuid::new_v4().simple());
        let admin = NativePgBackend::connect(&url).await.unwrap();
        admin
            .execute_script(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let db = Self::pool(&url, &schema, admin.transaction_mode()).await;
        db.execute_script(SCHEMA).await.unwrap();
        Some(Self { db, admin, schema })
    }

    /// The test pool on `schema`.
    async fn pool(url: &str, schema: &str, transaction_mode: bool) -> Db {
        if transaction_mode {
            // Behind a transaction-mode pooler a session `SET` would not
            // stick: scope every transaction instead.
            let options = NativePgOptions {
                max_connections: 4,
                ..NativePgOptions::default()
            };
            let backend = NativePgBackend::connect_with(url, options);
            let pool = Db::new(backend.await.unwrap());
            let path = Scope::new().setting("search_path", schema);
            return scoped(&pool, path).unwrap();
        }
        let options = NativePgOptions {
            max_connections: 4,
            session_setup: vec![format!("SET search_path TO {schema}")],
            ..NativePgOptions::default()
        };
        let backend = NativePgBackend::connect_with(url, options);
        Db::new(backend.await.unwrap())
    }

    /// Reconnect after creating types: behind a transaction-mode pooler
    /// a connection learns user-defined types when it opens.
    async fn reconnect(&mut self) {
        if self.admin.transaction_mode() {
            let url = std::env::var("DATABASE_URL").unwrap();
            self.db = Self::pool(&url, &self.schema, true).await;
        }
    }

    async fn cleanup(self) {
        self.admin
            .execute_script(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .await
            .unwrap();
    }
}

#[tokio::test]
#[ignore = "requires explicit DATABASE_URL and an isolated live service"]
async fn instance_operations_and_timestamps() {
    let Some(t) = TestDb::open().await else {
        return;
    };
    let db = &t.db;
    let mut note = common::Note::new("hello");
    note.save(db).await.unwrap();
    assert!(note.id > 0 && note.created_at > chrono::DateTime::UNIX_EPOCH);
    note.body = "edited".into();
    note.save(db).await.unwrap();
    let mut copy = common::Note::new("stale");
    copy.id = note.id;
    copy.refresh(db).await.unwrap();
    assert_eq!(copy.body, "edited");
    assert_eq!(note.delete(db).await.unwrap(), 1);

    // Prepared statements are cached per connection: a NULL first, a value
    // later, must not reuse a statement whose parameter type was inferred
    // from NULL.
    let mut without_age = Author::new("first", None);
    without_age.save(db).await.unwrap();
    let mut with_age = Author::new("second", Some(3));
    with_age.save(db).await.unwrap();
    without_age.age = Some(4);
    without_age.save(db).await.unwrap();
    with_age.age = None;
    with_age.save(db).await.unwrap();
    let ages: Vec<Option<i32>> = Author::objects(db).values_list(["age"]).await.unwrap();
    assert_eq!(ages, [Some(4), None]);
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit DATABASE_URL and an isolated live service"]
async fn null_parameters_fit_any_column_type() {
    let Some(t) = TestDb::open().await else {
        return;
    };
    let inserted =
        t.db.raw_execute(
            "INSERT INTO nullables (t, u, ts, j, n, d) VALUES ($1, $2, $3, $4, $5, $6)",
            params![
                Value::Null,
                Value::Null,
                Value::Null,
                Value::Null,
                Value::Null,
                Value::Null
            ],
        )
        .await
        .unwrap();
    assert_eq!(inserted, 1);
    let rows =
        t.db.raw_sql("SELECT t, u, ts, j, n, d FROM nullables", vec![])
            .await
            .unwrap();
    assert!(rows.rows[0].iter().all(|(_, v)| v.is_null()));
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit DATABASE_URL and an isolated live service"]
async fn scalar_types_round_trip_natively() {
    let Some(t) = TestDb::open().await else {
        return;
    };
    let db = &t.db;
    let mut event = Event {
        id: uuid::Uuid::from_u128(0xfeed),
        at: chrono::DateTime::from_timestamp_micros(1_715_953_530_123_456).unwrap(),
        day: chrono::NaiveDate::from_ymd_opt(2024, 5, 17).unwrap(),
        clock: chrono::NaiveTime::from_hms_micro_opt(13, 45, 30, 123_456).unwrap(),
        payload: serde_json::json!({"k": [1, 2]}),
        blob: vec![0, 1, 255],
        score: None,
    };
    event.save(db).await.unwrap();
    assert_eq!(
        Event::objects(db)
            .get(Event::id.eq(event.id))
            .await
            .unwrap(),
        event
    );
    let rows = Event::objects(db)
        .project([
            ("year", Event::at.year()),
            ("week", Event::at.week()),
            ("hour", Event::at.hour()),
        ])
        .rows()
        .await
        .unwrap();
    assert_eq!(rows[0].get_as::<i64>("year").unwrap(), 2024);
    assert_eq!(rows[0].get_as::<i64>("week").unwrap(), 20);
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit DATABASE_URL and an isolated live service"]
async fn queries_aggregates_windows_and_sets() {
    let Some(t) = TestDb::open().await else {
        return;
    };
    let db = &t.db;
    let s = seed(db).await;
    let liked = Book::objects(db)
        .filter(Book::likes.ge(5_i64))
        .order_by([Book::id.asc()]);
    assert_eq!(
        titles(&liked.clone().all().await.unwrap()),
        ["Rust", "Async", "SQL"]
    );
    assert_eq!(Book::objects(db).limit(2).count().await.unwrap(), 2);
    assert!(
        Book::objects(db)
            .filter(Book::likes.gt(9_i64))
            .exists()
            .await
            .unwrap()
    );
    assert_eq!(
        Book::objects(db).paginate(2, 2).await.unwrap().items.len(),
        2
    );

    let row = Book::objects(db)
        .aggregate([("likes", Sum::of(Book::likes)), ("n", Sum::of(Book::price))])
        .await
        .unwrap();
    assert_eq!(
        row.get_as::<i64>("likes").unwrap(),
        27,
        "numeric sums decode as integers"
    );
    let sd = Book::objects(db)
        .aggregate([("sd", StdDev::population(Book::likes))])
        .await
        .unwrap();
    assert!(sd.get_as::<f64>("sd").unwrap() > 0.0);

    let grouped = Book::objects(db)
        .project([Book::author.select()])
        .annotate("books", Count::all())
        .filter(Expr::col("books").gt(1_i64))
        .order_by([Book::author.asc()])
        .values_list::<(i64, i64), _>(["author_id", "books"])
        .await
        .unwrap();
    assert_eq!(grouped, [(s.ann.id, 2), (s.dee.id, 2)]);

    let ranked = Book::objects(db)
        .annotate(
            "rn",
            RowNumber::new()
                .partition_by([Book::author])
                .order_by([Book::likes.desc()]),
        )
        .annotate(
            "heat",
            case().when(Book::likes.ge(8_i64), "hot").otherwise("cold"),
        )
        .order_by([Book::id.asc()])
        .all_annotated()
        .await
        .unwrap();
    assert_eq!(ranked[1].1.get_as::<i64>("rn").unwrap(), 2);
    assert_eq!(ranked[2].1.get_as::<String>("heat").unwrap(), "hot");

    let union = liked
        .clone()
        .union(Book::objects(db).filter(Book::title.eq("Go")))
        .unwrap();
    assert_eq!(union.count().await.unwrap(), 4);
    let per_author = Book::objects(db)
        .order_by([Book::author.asc(), Book::likes.desc()])
        .distinct_on([Book::author])
        .all()
        .await
        .unwrap();
    assert_eq!(titles(&per_author), ["Rust", "SQL", "Zig"]);
    assert_eq!(
        Book::objects(db)
            .filter(Book::title.regex("^R"))
            .count()
            .await
            .unwrap(),
        1
    );
    let agg = Book::objects(db)
        .aggregate([("titles", ArrayAgg::of(Book::title))])
        .await
        .unwrap();
    assert!(
        matches!(agg.get("titles"), Some(Value::Json(serde_json::Value::Array(a))) if a.len() == 5)
    );
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit DATABASE_URL and an isolated live service"]
async fn writes_bulk_operations_and_relations() {
    let Some(t) = TestDb::open().await else {
        return;
    };
    let db = &t.db;
    let s = seed(db).await;
    let many: Vec<Book> = (0..10_000)
        .map(|i| Book::new(&format!("b{i}"), s.ann.id))
        .collect();
    let stored = Book::objects(db).bulk_create(many).await.unwrap();
    assert_eq!(
        stored[9_999].title, "b9999",
        "65535 parameters allow two statements"
    );
    let changed = Book::objects(db)
        .bulk_update(&stored[..3], &["likes"])
        .await
        .unwrap();
    assert_eq!(changed, 3);
    Book::objects(db)
        .filter(Book::title.starts_with("b"))
        .delete()
        .await
        .unwrap();

    let books = Book::objects(db)
        .select_related(Relation::new(Book::author, |b| &mut b.author))
        .filter(Book::author.join(Author::name).eq("Ann"))
        .all()
        .await
        .unwrap();
    assert!(books.iter().all(|b| b.author.cached().is_some()));

    Tag::new("rust", "Rust").save(db).await.unwrap();
    let book = s.book("Rust");
    book.tags(db).add_pks(["rust".to_owned()]).await.unwrap();
    assert_eq!(book.tags(db).count().await.unwrap(), 1);
    let (_, created) = Tag::objects(db)
        .get_or_create(Tag::slug.eq("db"), || Tag::new("db", "DB"))
        .await
        .unwrap();
    assert!(created);
    let orphan = Book::new("Orphan", 999_999).save(db).await;
    assert!(matches!(
        orphan,
        Err(OrmError::Backend(BackendError::Constraint(_)))
    ));
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit DATABASE_URL and an isolated live service"]
async fn transactions_isolation_and_row_locks() {
    let Some(t) = TestDb::open().await else {
        return;
    };
    let db = &t.db;
    let s = seed(db).await;
    for (level, name) in [
        (IsolationLevel::ReadCommitted, "read committed"),
        (IsolationLevel::RepeatableRead, "repeatable read"),
        (IsolationLevel::Serializable, "serializable"),
    ] {
        let seen = db
            .transaction_with(level, |tx| async move {
                let rows = tx.raw_sql("SHOW transaction_isolation", vec![]).await?;
                Ok::<_, OrmError>(
                    rows.rows[0]
                        .get_as::<String>("transaction_isolation")
                        .unwrap(),
                )
            })
            .await
            .unwrap();
        assert_eq!(seen, name);
    }

    let locked = db
        .transaction(|tx| async move {
            let rows = Author::objects(&tx)
                .filter(Author::id.eq(s.ann.id))
                .select_for_update()
                .all()
                .await?;
            // Another connection cannot lock the same row without waiting.
            let contender = Author::objects(db)
                .filter(Author::id.eq(s.ann.id))
                .select_for_update()
                .nowait()
                .all()
                .await;
            let skipped = Author::objects(db)
                .filter(Author::id.eq(s.ann.id))
                .select_for_update()
                .skip_locked()
                .all()
                .await?;
            Ok::<_, OrmError>((rows.len(), contender.is_err(), skipped.len()))
        })
        .await
        .unwrap();
    assert_eq!(locked, (1, true, 0));

    let failed: Result<(), OrmError> = db
        .transaction(|tx| async move {
            Author::new("temp", None).save(&tx).await?;
            Err(siderite_orm::QueryError::InvalidPlan("abort".into()).into())
        })
        .await;
    assert!(failed.is_err());
    assert_eq!(
        Author::objects(db)
            .filter(Author::name.eq("temp"))
            .count()
            .await
            .unwrap(),
        0
    );
    t.cleanup().await;
}

/// `update_or_create` locks its lookup (`FOR UPDATE`), and retries as an
/// update when a concurrent insert of the missing row wins.
#[tokio::test]
#[ignore = "requires explicit DATABASE_URL and an isolated live service"]
async fn update_or_create_serializes_with_concurrent_writers() {
    use std::time::Duration;

    let Some(t) = TestDb::open().await else {
        return;
    };
    let db = &t.db;
    let bump = |t: &mut Tag| t.label = (t.label.parse::<i32>().unwrap() + 1).to_string();
    // Runs `sql` in a transaction held open while `update_or_create` starts,
    // then bumps the `slug` row.
    let race = |sql: &'static str, slug: &'static str| async move {
        let holder = db.transaction(|tx| async move {
            tx.raw_execute(sql, vec![]).await?;
            tokio::time::sleep(Duration::from_millis(300)).await;
            Ok::<_, OrmError>(())
        });
        let waiter = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            Tag::objects(db)
                .update_or_create(Tag::slug.eq(slug), || Tag::new(slug, "unused"), bump)
                .await
        };
        let (held, outcome) = tokio::join!(holder, waiter);
        held.unwrap();
        outcome.unwrap()
    };

    // Without the lock the lookup would read "0" and overwrite the held "1".
    Tag::new("c", "0").save(db).await.unwrap();
    let (tag, created) = race("UPDATE tags SET label = '1' WHERE slug = 'c'", "c").await;
    assert!(!created);
    assert_eq!(tag.label, "2");

    // The row is missing; the held insert wins and the loser updates it.
    let (tag, created) = race("INSERT INTO tags (slug, label) VALUES ('r', '1')", "r").await;
    assert!(!created);
    assert_eq!(tag.label, "2");
    let stored = Tag::objects(db).get(Tag::slug.eq("r")).await.unwrap();
    assert_eq!(stored.label, "2");
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit DATABASE_URL and an isolated live service"]
async fn cursor_pages_follow_the_contract_and_join_cleanly() {
    let Some(t) = TestDb::open().await else {
        return;
    };
    let db = &t.db;
    db.execute_script(common::cursor::PG_DDL).await.unwrap();
    common::cursor::run_contract(db, true).await;

    // Ordering columns shared with a joined table are qualified.
    seed(db).await;
    let joined = || {
        Book::objects(db)
            .select_related(Book::author_relation())
            .order_by([Book::likes.desc()])
    };
    let first = joined().cursor_page(3).await.unwrap();
    assert!(first.items.iter().all(|b| b.author.cached().is_some()));
    let rest = joined().after(&first.next.unwrap()).cursor_page(3);
    let rest = rest.await.unwrap();
    let all = joined().all().await.unwrap();
    assert_eq!([first.items, rest.items].concat(), all);
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit DATABASE_URL and an isolated live service"]
async fn arrays_keep_null_elements() {
    let Some(t) = TestDb::open().await else {
        return;
    };
    let sql = "SELECT ARRAY[1, NULL, 3]::int4[] AS ints, \
               ARRAY['a', NULL]::text[] AS texts";
    let rows = t.db.raw_sql(sql, vec![]).await.unwrap();
    let row = &rows.rows[0];
    let json = |name: &str| row.get(name).cloned();
    assert_eq!(
        json("ints"),
        Some(Value::Json(serde_json::json!([1, null, 3])))
    );
    assert_eq!(
        json("texts"),
        Some(Value::Json(serde_json::json!(["a", null])))
    );
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit DATABASE_URL and an isolated live service"]
async fn network_interval_enum_and_opaque_cells() {
    use serde_json::json;
    use siderite_orm::typed::{Introspect, Kind};

    let mut t = TestDb::open().await.unwrap();
    let ddl = "CREATE TYPE mood AS ENUM ('déjà vu'); \
               CREATE DOMAIN ip_network AS inet";
    t.db.execute_script(ddl).await.unwrap();
    t.reconnect().await;
    let sql = "SELECT '192.0.2.123/24'::ip_network AS host, \
               '2001:db8::/32'::cidr AS net, \
               interval '2 mons -3 days 00:00:00.000004' AS span, \
               'déjà vu'::mood AS label, NULL::mood AS missing, \
               point(2, 3) AS opaque, \
               ARRAY['192.0.2.123', NULL]::ip_network[] AS hosts, \
               ARRAY['2001:db8::/32']::cidr[] AS nets, \
               ARRAY[interval '1 mon', NULL] AS spans, \
               ARRAY['déjà vu', NULL]::mood[] AS labels";
    let result = t.db.raw_sql(sql, vec![]).await.unwrap();
    let row = &result.rows[0];
    assert_eq!(row.get("host"), Some(&Value::Text("192.0.2.123/24".into())));
    let host = std::net::IpAddr::from([192, 0, 2, 123]);
    assert_eq!(row.get_as::<std::net::IpAddr>("host").unwrap(), host);
    assert_eq!(row.get("net"), Some(&Value::Text("2001:db8::/32".into())));
    let span = json!({"months": 2, "days": -3, "microseconds": 4});
    assert_eq!(row.get("span"), Some(&Value::Json(span)));
    assert_eq!(row.get("label"), Some(&Value::Text("déjà vu".into())));
    assert_eq!(row.get("missing"), Some(&Value::Null));
    let bytes = [2.0_f64.to_be_bytes(), 3.0_f64.to_be_bytes()].concat();
    assert_eq!(row.get("opaque"), Some(&Value::Bytes(bytes)));
    for (column, expected) in [
        ("hosts", json!(["192.0.2.123/32", null])),
        ("nets", json!(["2001:db8::/32"])),
        (
            "spans",
            json!([{"months": 1, "days": 0, "microseconds": 0}, null]),
        ),
        ("labels", json!(["déjà vu", null])),
    ] {
        assert_eq!(row.get(column), Some(&Value::Json(expected)));
    }
    let describe_sql = format!(
        "SELECT $1::inet AS host, NULL::{}.ip_network[] AS hosts",
        t.schema,
    );
    let described = t.admin.describe(&describe_sql).await.unwrap();
    assert_eq!(described.params, [Kind::Unknown]);
    assert_eq!(described.columns[0].kind, Kind::Text);
    assert_eq!(described.columns[1].kind, Kind::Json);
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit DATABASE_URL and an isolated live service"]
async fn window_frames() {
    let t = TestDb::open().await.unwrap();
    seed(&t.db).await;
    common::frames::window_frames(&t.db).await;
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit DATABASE_URL and an isolated live service"]
async fn grouped_windows_and_scalar_subqueries() {
    let t = TestDb::open().await.unwrap();
    seed(&t.db).await;
    common::grouped::grouped_windows(&t.db).await;
    common::grouped::unbounded_scalar_subqueries(&t.db).await;
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit DATABASE_URL and an isolated live service"]
async fn join_kinds() {
    let t = TestDb::open().await.unwrap();
    let s = seed(&t.db).await;
    common::joins::join_kinds(&t.db, &s).await;
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit DATABASE_URL and an isolated live service"]
async fn array_agg_contract() {
    let t = TestDb::open().await.unwrap();
    let s = seed(&t.db).await;
    common::array_agg::array_agg(&t.db, &s).await;
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit DATABASE_URL and an isolated live service"]
async fn prefetch_relations() {
    let t = TestDb::open().await.unwrap();
    let s = seed(&t.db).await;
    common::prefetch::prefetch_relations(&t.db, &s).await;
    t.cleanup().await;
}

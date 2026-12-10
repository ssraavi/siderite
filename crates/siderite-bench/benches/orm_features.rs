//! ORM features new in 0.2.0 on every SQL backend the environment reaches:
//! `prefetch_related` (reverse foreign key, many-to-many, multi-hop) next to
//! the N+1 loop it replaces, `select_related` (INNER JOIN), window frames
//! and `ArrayAgg`.
//!
//! Tables come from the migrations schema editor, so each backend gets its
//! own DDL. SQLite always runs; MySQL runs when `MYSQL_URL` is set,
//! PostgreSQL when `DATABASE_URL` is set and MongoDB (seeded through the
//! ORM in the dropped `siderite_bench_features` database) when
//! `MONGODB_URL` is set (see `docker-compose.yml`).
#![allow(clippy::unwrap_used, missing_docs)]

use criterion::{Criterion, criterion_group, criterion_main};
use siderite::orm::{ArrayAgg, BackendKind, Db, FrameBound, Model};
use siderite::orm::{ModelOps, WindowFunc};
use siderite::orm::{Prefetch, RelatedSet, Relation, Sum, Window};
use siderite::prelude::*;
use siderite_backends::mongodb::MongoBackend;
use siderite_backends::mysql::native::NativeMySqlBackend;
use siderite_backends::postgres::native::NativePgBackend;
use siderite_backends::sql::{MySql, Postgres, Sqlite, compile};
use siderite_backends::sqlite::native::NativeSqliteBackend;
use siderite_migrations::schema_editor::statements;
use siderite_migrations::{ProjectState, diff};
use std::fmt::Write as _;
use std::hint::black_box;
use tokio::runtime::Runtime;

#[derive(Debug, Clone, Model)]
#[model(table = "bench_authors", ordering = ["id"])]
struct Author {
    #[field(primary_key, auto)]
    id: i64,
    #[field(max_length = 100)]
    name: String,
    #[field(skip)]
    books: RelatedSet<Book>,
}

#[derive(Debug, Clone, Model)]
#[model(
    table = "bench_books",
    ordering = ["id"],
    many_to_many(tags(Tag)),
)]
struct Book {
    #[field(primary_key, auto)]
    id: i64,
    #[field(max_length = 100)]
    title: String,
    author: ForeignKey<Author>,
    likes: i64,
    #[field(skip)]
    tag_set: RelatedSet<Tag>,
}

#[derive(Debug, Clone, Model)]
#[model(table = "bench_tags", ordering = ["id"])]
struct Tag {
    #[field(primary_key, auto)]
    id: i64,
    #[field(max_length = 100)]
    name: String,
}

/// Seeded authors; each has [`BOOKS_PER_AUTHOR`] books.
const AUTHORS: i64 = 100;
const BOOKS_PER_AUTHOR: i64 = 5;
/// Seeded tags; each book links to two of them.
const TAGS: i64 = 20;
/// Rows each prefetch workload loads at the top level.
const PAGE: u64 = 100;

/// One backend under test.
struct Target {
    name: &'static str,
    db: Db,
}

fn books_prefetch() -> Prefetch<Author, Book> {
    let author = Relation::new(Book::author, |b: &mut Book| &mut b.author);
    Prefetch::reverse(author, |a: &mut Author| &mut a.books)
}

fn tags_prefetch() -> Prefetch<Book, Tag> {
    Prefetch::many_to_many("tags", |b: &mut Book| &mut b.tag_set)
}

/// `CREATE TABLE` statements for the three models and the link table.
fn ddl(kind: BackendKind) -> Vec<String> {
    let metas = [Author::META, Book::META, Tag::META];
    let to = ProjectState::from_metas(&metas);
    let empty = ProjectState::new();
    let ops = diff(&empty, &to).unwrap();
    statements(kind, &empty, &ops).unwrap()
}

/// Rows for every table, as one multi-row `INSERT` each.
fn seed_sql() -> Vec<String> {
    let rows = |n: i64, row: &dyn Fn(i64) -> String| {
        let mut out = String::new();
        for i in 1..=n {
            let sep = if i == 1 { "" } else { ", " };
            write!(out, "{sep}{}", row(i)).unwrap();
        }
        out
    };
    let books = AUTHORS * BOOKS_PER_AUTHOR;
    let authors = rows(AUTHORS, &|i| format!("({i}, 'author-{i}')"));
    let tags = rows(TAGS, &|i| format!("({i}, 'tag-{i}')"));
    let book_rows = rows(books, &|i| {
        let author = (i - 1) / BOOKS_PER_AUTHOR + 1;
        format!("({i}, 'book-{i}', {author}, {})", i * 7 % 101)
    });
    let link = |i: i64| {
        let (a, b) = ((i % TAGS) + 1, ((i + 7) % TAGS) + 1);
        format!("({i}, {a}), ({i}, {b})")
    };
    let links = rows(books, &link);
    vec![
        format!("INSERT INTO bench_authors (id, name) VALUES {authors}"),
        format!("INSERT INTO bench_tags (id, name) VALUES {tags}"),
        format!(
            "INSERT INTO bench_books (id, title, author_id, likes) \
             VALUES {book_rows}"
        ),
        format!(
            "INSERT INTO bench_books_tags (book_id, tag_id) \
             VALUES {links}"
        ),
    ]
}

/// Drop and recreate the tables on `db`, then seed them.
async fn prepare(db: &Db, kind: BackendKind, cascade: &str) {
    let tables = ["bench_books_tags", "bench_books", "bench_tags"];
    for table in tables.into_iter().chain(["bench_authors"]) {
        let sql = format!("DROP TABLE IF EXISTS {table}{cascade}");
        db.execute_script(&sql).await.unwrap();
    }
    for sql in ddl(kind).into_iter().chain(seed_sql()) {
        db.execute_script(&sql).await.unwrap();
    }
}

/// MongoDB database the Mongo target works in.
const MONGO_DB: &str = "siderite_bench_features";

/// The same rows as [`seed_sql`], saved through the ORM.
async fn seed_orm(db: &Db) {
    let tags: Vec<Tag> = (1..=TAGS)
        .map(|i| Tag {
            id: 0,
            name: format!("tag-{i}"),
        })
        .collect();
    Tag::objects(db).bulk_create(tags).await.unwrap();
    let tag_ids: Vec<i64> = Tag::objects(db)
        .all()
        .await
        .unwrap()
        .iter()
        .map(|t| t.id)
        .collect();
    let mut book_no = 0;
    for a in 1..=AUTHORS {
        let mut author = Author {
            id: 0,
            name: format!("author-{a}"),
            books: RelatedSet::default(),
        };
        author.save(db).await.unwrap();
        for _ in 0..BOOKS_PER_AUTHOR {
            book_no += 1;
            let mut book = Book {
                id: 0,
                title: format!("book-{book_no}"),
                author: ForeignKey::new(author.id),
                likes: book_no * 7 % 101,
                tag_set: RelatedSet::default(),
            };
            book.save(db).await.unwrap();
            let pick = |n: i64| tag_ids[n.unsigned_abs() as usize];
            let tags = [pick(book_no % TAGS), pick((book_no + 7) % TAGS)];
            book.tags(db).add_pks(tags).await.unwrap();
        }
    }
}

/// MongoDB when `MONGODB_URL` is set.
async fn mongo_target() -> Option<Target> {
    let url = std::env::var("MONGODB_URL").ok()?;
    let client = mongodb::Client::with_uri_str(&url).await.unwrap();
    client.database(MONGO_DB).drop().await.unwrap();
    let db = Db::new(MongoBackend::connect(&url, MONGO_DB).await.unwrap());
    seed_orm(&db).await;
    Some(Target {
        name: "mongodb",
        db,
    })
}

async fn connect_targets() -> Vec<Target> {
    let sqlite = NativeSqliteBackend::connect("sqlite::memory:").await;
    let db = Db::new(sqlite.unwrap());
    prepare(&db, BackendKind::Sqlite, "").await;
    let mut all = vec![Target { name: "sqlite", db }];
    if let Ok(url) = std::env::var("MYSQL_URL") {
        let db = Db::new(NativeMySqlBackend::connect(&url).await.unwrap());
        prepare(&db, BackendKind::MySql, "").await;
        all.push(Target { name: "mysql", db });
    }
    if let Ok(url) = std::env::var("DATABASE_URL") {
        let db = Db::new(NativePgBackend::connect(&url).await.unwrap());
        prepare(&db, BackendKind::Postgres, " CASCADE").await;
        all.push(Target {
            name: "postgres",
            db,
        });
    }
    all.extend(mongo_target().await);
    all
}

async fn prefetch_reverse(db: &Db) -> Vec<Author> {
    let page = Author::objects(db).limit(PAGE);
    page.prefetch_related(books_prefetch()).all().await.unwrap()
}

/// The loop `prefetch_reverse` replaces: one query per author.
async fn n_plus_one(db: &Db) -> Vec<(Author, Vec<Book>)> {
    let authors = Author::objects(db).limit(PAGE).all().await.unwrap();
    let mut out = Vec::with_capacity(authors.len());
    for author in authors {
        let mine = Book::objects(db).filter(Book::author.eq(author.id));
        out.push((author, mine.all().await.unwrap()));
    }
    out
}

async fn prefetch_m2m(db: &Db) -> Vec<Book> {
    let page = Book::objects(db).limit(PAGE);
    page.prefetch_related(tags_prefetch()).all().await.unwrap()
}

async fn prefetch_multi_hop(db: &Db) -> Vec<Author> {
    let nested = books_prefetch().then(tags_prefetch());
    let page = Author::objects(db).limit(PAGE / 5);
    page.prefetch_related(nested).all().await.unwrap()
}

async fn select_related(db: &Db) -> Vec<Book> {
    let author = Relation::new(Book::author, |b: &mut Book| &mut b.author);
    let page = Book::objects(db).select_related(author).limit(PAGE);
    page.all().await.unwrap()
}

fn moving_sum() -> Window {
    use FrameBound::{CurrentRow, Preceding};
    Window::over(WindowFunc::Aggregate(Sum::of(Book::likes)))
        .partition_by([Book::author])
        .order_by([Book::id.asc()])
        .rows(Preceding(2), CurrentRow)
}

fn range_sum() -> Window {
    use FrameBound::{Following, Preceding};
    Window::over(WindowFunc::Aggregate(Sum::of(Book::likes)))
        .order_by([Book::likes.asc()])
        .range(Preceding(5), Following(5))
}

async fn window(db: &Db, window: Window) -> usize {
    let rows = Book::objects(db)
        .annotate("w", window)
        .order_by([Book::id.asc()])
        .all_annotated()
        .await
        .unwrap();
    rows.len()
}

async fn array_agg(db: &Db) -> Result<usize, siderite::orm::OrmError> {
    let agg = Book::objects(db)
        .filter(Book::author.eq(1_i64))
        .aggregate([("titles", ArrayAgg::of(Book::title))])
        .await?;
    Ok(agg.len())
}

/// Every workload once per target, checking the results agree.
fn check(runtime: &Runtime, targets: &[Target]) {
    for t in targets {
        let db = &t.db;
        let authors = runtime.block_on(prefetch_reverse(db));
        assert_eq!(authors.len(), 100, "{}", t.name);
        let count = |a: &Author| a.books.iter().count();
        let books: usize = authors.iter().map(count).sum();
        assert_eq!(books, 500, "{}", t.name);
        let loop_books: usize = runtime
            .block_on(n_plus_one(db))
            .iter()
            .map(|(_, b)| b.len())
            .sum();
        assert_eq!(loop_books, 500, "{}", t.name);
        let tagged = runtime.block_on(prefetch_m2m(db));
        let count = |b: &Book| b.tag_set.iter().count();
        let links: usize = tagged.iter().map(count).sum();
        assert_eq!(links, 200, "{}", t.name);
        assert_eq!(runtime.block_on(prefetch_multi_hop(db)).len(), 20);
        assert_eq!(runtime.block_on(select_related(db)).len(), 100);
        assert_eq!(runtime.block_on(window(db, moving_sum())), 500);
        assert_eq!(runtime.block_on(window(db, range_sum())), 500);
    }
}

fn bench_compile(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let sqlite = NativeSqliteBackend::connect("sqlite::memory:");
    let db = Db::new(runtime.block_on(sqlite).unwrap());
    let plan = Book::objects(&db)
        .annotate("w", moving_sum())
        .plan()
        .clone();
    let mut group = c.benchmark_group("orm_features/compile_window");
    group.bench_function("sqlite", |b| {
        b.iter(|| compile(black_box(&plan), &Sqlite).unwrap());
    });
    group.bench_function("postgres", |b| {
        b.iter(|| compile(black_box(&plan), &Postgres).unwrap());
    });
    group.bench_function("mysql", |b| {
        b.iter(|| compile(black_box(&plan), &MySql).unwrap());
    });
    group.finish();
}

/// Register `workload` once per target in group `name`.
fn paired<F, Fut, T>(
    c: &mut Criterion,
    runtime: &Runtime,
    targets: &[Target],
    name: &str,
    workload: F,
) where
    F: Fn(Db) -> Fut,
    Fut: Future<Output = T>,
{
    let mut group = c.benchmark_group(format!("orm_features/{name}"));
    for target in targets {
        group.bench_function(target.name, |b| {
            b.to_async(runtime).iter(|| workload(target.db.clone()));
        });
    }
    group.finish();
}

fn bench_features(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let targets = runtime.block_on(connect_targets());
    check(&runtime, &targets);

    paired(
        c,
        &runtime,
        &targets,
        "prefetch_reverse_fk",
        |db| async move { prefetch_reverse(&db).await },
    );
    paired(
        c,
        &runtime,
        &targets,
        "n_plus_one_reverse_fk",
        |db| async move { n_plus_one(&db).await },
    );
    paired(c, &runtime, &targets, "prefetch_m2m", |db| async move {
        prefetch_m2m(&db).await
    });
    paired(
        c,
        &runtime,
        &targets,
        "prefetch_multi_hop",
        |db| async move { prefetch_multi_hop(&db).await },
    );
    paired(c, &runtime, &targets, "select_related", |db| async move {
        select_related(&db).await
    });
    paired(
        c,
        &runtime,
        &targets,
        "window_rows_frame",
        |db| async move { window(&db, moving_sum()).await },
    );
    paired(
        c,
        &runtime,
        &targets,
        "window_range_frame",
        |db| async move { window(&db, range_sum()).await },
    );
    let with_agg: Vec<Target> = targets
        .into_iter()
        .filter(|t| runtime.block_on(array_agg(&t.db)).is_ok())
        .collect();
    paired(c, &runtime, &with_agg, "array_agg", |db| async move {
        array_agg(&db).await.unwrap()
    });
}

criterion_group!(benches, bench_compile, bench_features);
criterion_main!(benches);

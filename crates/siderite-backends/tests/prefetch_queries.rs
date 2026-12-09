//! `prefetch_related` costs one query per relation and batch, never one
//! per row: the reads are counted by a wrapping backend.
#![cfg(feature = "sqlite-native")]

mod common;

use async_trait::async_trait;
use common::{Author, Book, SCHEMA, TestSqlite, seed};
use siderite_orm::{Backend, BackendCapabilities, Db, ExecResult, Executor};
use siderite_orm::{IsolationLevel, Model, ModelOps, OrmError, QuerySet};
use siderite_orm::{QueryPlan, QueryResult, Transaction, Value, WritePlan};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

type Reply<T> = Result<T, OrmError>;
type Args = Vec<Value>;
type Scope = Box<dyn Transaction>;
type TestResult = Result<(), Box<dyn std::error::Error>>;

/// SQLite that counts `fetch` calls and may shrink the bind budget.
#[derive(Clone)]
struct Counting {
    inner: TestSqlite,
    reads: Arc<AtomicUsize>,
    max_params: Option<usize>,
}

impl Counting {
    /// Reads since the last call.
    fn take(&self) -> usize {
        self.reads.swap(0, Ordering::SeqCst)
    }
}

#[async_trait]
impl Executor for Counting {
    fn capabilities(&self) -> BackendCapabilities {
        let mut caps = self.inner.capabilities();
        caps.max_params = self.max_params.unwrap_or(caps.max_params);
        caps
    }

    async fn fetch(&self, plan: &QueryPlan) -> Reply<QueryResult> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.inner.fetch(plan).await
    }

    async fn execute(&self, plan: &WritePlan) -> Reply<ExecResult> {
        self.inner.execute(plan).await
    }

    async fn fetch_raw(&self, sql: &str, args: Args) -> Reply<QueryResult> {
        self.inner.fetch_raw(sql, args).await
    }

    async fn execute_raw(&self, sql: &str, args: Args) -> Reply<u64> {
        self.inner.execute_raw(sql, args).await
    }

    async fn execute_script(&self, sql: &str) -> Reply<()> {
        self.inner.execute_script(sql).await
    }
}

#[async_trait]
impl Backend for Counting {
    fn read_parameter_count(&self, plan: &QueryPlan) -> Reply<Option<usize>> {
        self.inner.read_parameter_count(plan)
    }

    async fn begin(&self, level: Option<IsolationLevel>) -> Reply<Scope> {
        self.inner.begin(level).await
    }
}

/// A seeded database with 20 extra authors of two books each.
async fn fixture(max_params: Option<usize>) -> Reply<(Db, Counting)> {
    let backend = Counting {
        inner: TestSqlite::connect("sqlite::memory:").await?,
        reads: Arc::default(),
        max_params,
    };
    let db = Db::new(backend.clone());
    db.execute_script(SCHEMA).await?;
    let s = seed(&db).await;
    for i in 0..20 {
        let mut author = Author::new(&format!("extra{i}"), None);
        author.save(&db).await?;
        for title in ["one", "two"] {
            Book::new(title, author.id).save(&db).await?;
        }
    }
    let rust = s.book("Rust").tags(&db);
    common::Tag::new("rust", "Rust").save(&db).await?;
    rust.add_pks(["rust".to_owned()]).await?;
    backend.take();
    Ok((db, backend))
}

fn authors(db: &Db) -> QuerySet<Author> {
    Author::objects(db).order_by([Author::id.asc()])
}

#[tokio::test]
async fn each_relation_costs_one_query_per_batch() -> TestResult {
    let (db, backend) = fixture(None).await?;

    let loaded = authors(&db)
        .prefetch_related(Author::books_prefetch())
        .all()
        .await?;
    assert_eq!(loaded.len(), 24);
    assert_eq!(loaded[4].books.iter().count(), 2);
    assert_eq!(backend.take(), 2, "authors, then all their books");

    let books = Book::objects(&db)
        .prefetch_related(Book::tags_prefetch())
        .all()
        .await?;
    assert_eq!(books.len(), 45);
    assert_eq!(backend.take(), 3, "books, links, tags");

    let deep = Book::author_relation().then(Author::team_relation());
    Book::objects(&db).prefetch_related(deep).all().await?;
    assert_eq!(backend.take(), 3, "books, authors, teams");

    let nested = Author::books_prefetch().then(Book::tags_prefetch());
    authors(&db).prefetch_related(nested).all().await?;
    assert_eq!(backend.take(), 4, "authors, books, links, tags");
    Ok(())
}

#[tokio::test]
async fn batches_follow_the_bind_budget() -> TestResult {
    let (db, backend) = fixture(Some(10)).await?;
    let loaded = authors(&db)
        .prefetch_related(Author::books_prefetch())
        .all()
        .await?;
    let books: usize = loaded.iter().map(|a| a.books.iter().count()).sum();
    assert_eq!(books, 45);
    // 24 authors in batches of 10 keys.
    assert_eq!(backend.take(), 1 + 3);
    Ok(())
}

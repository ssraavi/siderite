//! Join-kind contract shared by every backend suite: non-null foreign keys
//! are traversed with `INNER JOIN`, a path turns `LEFT` at its first
//! nullable hop, and both return the same root rows.

use super::{Author, Book, Seed, Team, titles};
use siderite_orm::{Db, JoinKind, Model, ModelOps};

fn kinds(plan: &siderite_orm::QueryPlan) -> Vec<JoinKind> {
    plan.joins.iter().map(|j| j.kind).collect()
}

/// Assert join kinds and rows; `seed` must be fresh.
pub async fn join_kinds(db: &Db, seed: &Seed) {
    let books = Book::objects(db)
        .select_related(Book::author_relation())
        .order_by([Book::id.asc()]);
    assert_eq!(kinds(books.plan()), [JoinKind::Inner]);
    let loaded = books.all().await.unwrap();
    assert_eq!(titles(&loaded), ["Rust", "Async", "SQL", "Go", "Zig"]);
    assert!(loaded.iter().all(|b| b.author.cached().is_some()));

    // Book -> author is non-null, author -> team is nullable.
    let deep = Book::author_relation().then(Author::team_relation());
    let mut teamless = Book::new("Teamless", seed.cy.id);
    teamless.save(db).await.unwrap();
    let books = Book::objects(db)
        .select_related(deep)
        .order_by([Book::id.asc()]);
    assert_eq!(kinds(books.plan()), [JoinKind::Inner, JoinKind::Left]);
    let loaded = books.all().await.unwrap();
    assert_eq!(loaded.len(), 6, "LEFT keeps the author without a team");
    let last = loaded.last().unwrap().author.cached().unwrap();
    assert_eq!(last.name, "Cy");
    assert!(last.team.is_none());

    let red = Author::objects(db)
        .filter(Author::team.join(Team::name).eq("Red"))
        .order_by([Author::id.asc()]);
    assert_eq!(kinds(red.plan()), [JoinKind::Left]);
    let names: Vec<_> = red.all().await.unwrap();
    let names: Vec<_> = names.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Ann", "Dee"]);
}

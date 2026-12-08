//! QuerySet plans keep their own placeholders when raw SQL is rewritten.
#![cfg(feature = "sqlite-native")]
#![allow(clippy::unwrap_used)]

mod common;

use common::{Author, SCHEMA};
use siderite_backends::any::{AnyOptions, connect_with};
use siderite_orm::{Model, ModelOps};

#[tokio::test]
async fn queryset_plans_are_not_rewritten() {
    let options = AnyOptions {
        rewrite_placeholders: true,
    };
    let db = connect_with("sqlite::memory:", options).await.unwrap();
    db.execute_script(SCHEMA).await.unwrap();
    let mut author = Author::new("Ann", Some(30));
    author.save(&db).await.unwrap();
    let found = Author::objects(&db)
        .get(Author::name.eq("Ann"))
        .await
        .unwrap();
    assert_eq!(found.id, author.id);
    assert_eq!(found.name, "Ann");
}

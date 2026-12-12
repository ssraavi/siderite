use crate::common::{Author, Book, titles};
use crate::fixtures::TestDb;
use siderite_orm::Model as _;
use siderite_orm::{Avg, Count, Expr, Max, Min, StdDev, StringAgg, Sum, Variance};

#[tokio::test]
#[ignore = "requires explicit MONGODB_URL and an isolated live service"]
async fn join_optimizations_preserve_paging_and_predicate_results() {
    use mongodb::bson::{Document, doc};
    use siderite_orm::expr::Column;
    use siderite_orm::{JoinKind, OrderDirection, QueryPlan, QuerySource};

    let t = TestDb::open().await.unwrap();
    let database = t.backend.database();
    database
        .collection::<Document>("join_roots")
        .insert_many([
            doc! { "_id": 1_i64, "team": 1_i64, "a": [1], "b": [1] },
            doc! { "_id": 2_i64 },
            doc! { "_id": 3_i64, "team": 2_i64, "a": [3], "b": 3 },
            doc! { "_id": 4_i64, "team": 2_i64, "a": [4], "b": 4 },
        ])
        .await
        .unwrap();
    database
        .collection::<Document>("join_teams")
        .insert_many([
            doc! { "_id": 1_i64, "name": "discard" },
            doc! { "_id": 2_i64, "name": "keep" },
        ])
        .await
        .unwrap();

    let field = |source, name| Expr::Column(Column::qualified(source, name));
    let equality = field("join_roots", "team").eq(field("join_teams", "id"));
    let join = |on| {
        QueryPlan::from_table("join_roots")
            .join(JoinKind::Inner, QuerySource::table("join_teams"), on)
            .select(field("join_roots", "id"), None)
    };
    let filtered = join(equality.clone()).filter(field("join_teams", "name").eq("keep"));
    let primary_key_page = filtered
        .clone()
        .order_by(Expr::col("id"), OrderDirection::Asc)
        .offset(1)
        .limit(1);
    // The discarded row's two array sort keys must never reach the sort.
    let compound_order_page = filtered
        .order_by(Expr::col("a"), OrderDirection::Asc)
        .order_by(Expr::col("b"), OrderDirection::Asc)
        .limit(1);

    for (plan, expected) in [
        (primary_key_page, vec![4]),
        (compound_order_page, vec![3]),
        (
            join(equality.clone().and(Expr::val(0_i64)))
                .order_by(Expr::col("id"), OrderDirection::Asc),
            vec![1, 3, 4],
        ),
        (
            join(equality.or(Expr::val(1_i64))).order_by(Expr::col("id"), OrderDirection::Asc),
            vec![1, 3, 4],
        ),
    ] {
        let result = t.db.fetch(&plan).await.unwrap();
        let ids: Vec<i64> = result
            .rows
            .iter()
            .map(|row| row.get_as("id").unwrap())
            .collect();
        assert_eq!(ids, expected, "{plan:?}");
    }
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit MONGODB_URL and an isolated live service"]
async fn ordering_paging_distinct_count_exists() {
    let Some((t, _)) = TestDb::seeded().await else {
        return;
    };
    let db = &t.db;
    let page = Book::objects(db)
        .order_by([Book::likes.desc()])
        .offset(1)
        .limit(2)
        .all()
        .await
        .unwrap();
    assert_eq!(titles(&page), ["SQL", "Async"]);
    assert_eq!(Book::objects(db).count().await.unwrap(), 5);
    assert_eq!(Book::objects(db).limit(2).count().await.unwrap(), 2);
    assert_eq!(
        Book::objects(db)
            .filter(Book::likes.gt(100))
            .count()
            .await
            .unwrap(),
        0
    );
    assert!(Book::objects(db).exists().await.unwrap());
    assert!(
        !Book::objects(db)
            .filter(Book::likes.gt(100))
            .exists()
            .await
            .unwrap()
    );
    assert!(Book::objects(db).none().all().await.unwrap().is_empty());
    let authors: Vec<i64> = {
        let mut v = Book::objects(db)
            .distinct()
            .values_list(["author_id"])
            .await
            .unwrap();
        v.sort_unstable();
        v
    };
    assert_eq!(authors.len(), 3);
    assert_eq!(
        Book::objects(db)
            .distinct()
            .values_list::<i64, _>(["author_id"])
            .await
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        Book::objects(db)
            .project(["author_id"])
            .distinct()
            .count()
            .await
            .unwrap(),
        3
    );
    let first = Book::objects(db)
        .order_by([Book::pages.asc()])
        .first()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.title, "Async", "NULLs sort first ascending");
    let last = Book::objects(db)
        .order_by([Book::likes.asc()])
        .last()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(last.title, "Rust");
    let p = Book::objects(db)
        .order_by([Book::title.asc()])
        .paginate(2, 2)
        .await
        .unwrap();
    assert_eq!((p.total, titles(&p.items)), (5, vec!["Rust", "SQL"]));
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit MONGODB_URL and an isolated live service"]
async fn aggregates_grouping_and_having() {
    let Some((t, s)) = TestDb::seeded().await else {
        return;
    };
    let db = &t.db;
    let row = Book::objects(db)
        .aggregate([
            ("n", Count::all()),
            ("with_pages", Count::of(Book::pages)),
            ("likes", Sum::of(Book::likes)),
            ("mean", Avg::of(Book::likes)),
            ("lo", Min::of(Book::likes)),
            ("hi", Max::of(Book::likes)),
            ("sd", StdDev::sample(Book::likes)),
            ("sdp", StdDev::population(Book::likes)),
            ("var", Variance::sample(Book::likes)),
            ("authors", Count::of(Book::author).distinct()),
            ("big", Sum::of(Book::likes).filter(Book::likes.gt(4))),
            ("titles", Count::all().filter(Book::title.starts_with("S"))),
        ])
        .await
        .unwrap();
    assert_eq!(row.get_as::<i64>("n").unwrap(), 5);
    assert_eq!(row.get_as::<i64>("with_pages").unwrap(), 4);
    assert_eq!(row.get_as::<i64>("likes").unwrap(), 27);
    assert!((row.get_as::<f64>("mean").unwrap() - 5.4).abs() < 1e-9);
    assert_eq!(
        (
            row.get_as::<i64>("lo").unwrap(),
            row.get_as::<i64>("hi").unwrap()
        ),
        (1, 10)
    );
    let var = row.get_as::<f64>("var").unwrap();
    assert!((row.get_as::<f64>("sd").unwrap() - var.sqrt()).abs() < 1e-9);
    assert!((var - 13.3).abs() < 1e-9, "{var}");
    assert!((row.get_as::<f64>("sdp").unwrap().powi(2) - 10.64).abs() < 1e-9);
    assert_eq!(row.get_as::<i64>("authors").unwrap(), 3);
    assert_eq!(row.get_as::<i64>("big").unwrap(), 23);
    assert_eq!(row.get_as::<i64>("titles").unwrap(), 1);

    // Aggregates over an empty queryset still produce one row.
    let empty = Book::objects(db)
        .filter(Book::likes.gt(1000))
        .aggregate([
            ("n", Count::all()),
            ("total", Sum::of(Book::likes)),
            ("avg", Avg::of(Book::likes)),
        ])
        .await
        .unwrap();
    assert_eq!(empty.get_as::<i64>("n").unwrap(), 0);
    assert_eq!(empty.get_as::<Option<i64>>("total").unwrap(), None);
    assert_eq!(empty.get_as::<Option<f64>>("avg").unwrap(), None);
    let none = Book::objects(db)
        .none()
        .aggregate([("n", Count::all())])
        .await
        .unwrap();
    assert_eq!(none.get_as::<i64>("n").unwrap(), 0);
    // SUM of only-NULL values is NULL, not 0.
    let nulls = Author::objects(db)
        .filter(Author::age.is_null())
        .aggregate([("total", Sum::of(Author::age))])
        .await
        .unwrap();
    assert_eq!(nulls.get_as::<Option<i64>>("total").unwrap(), None);

    // Aggregate over a limited (derived) queryset.
    let limited = Book::objects(db)
        .order_by([Book::likes.desc()])
        .limit(2)
        .aggregate([("total", Sum::of(Book::likes))])
        .await
        .unwrap();
    assert_eq!(limited.get_as::<i64>("total").unwrap(), 18);

    // GROUP BY with HAVING and ordering by an aggregate.
    let grouped = Book::objects(db)
        .project([Book::author.select()])
        .annotate("n", Count::all())
        .annotate("total", Sum::of(Book::likes))
        .filter(Expr::from(Count::all()).gt(1_i64))
        .order_by([Expr::col("total").desc()])
        .rows()
        .await
        .unwrap();
    let got: Vec<(i64, i64, i64)> = grouped
        .iter()
        .map(|r| {
            (
                r.get_as("author_id").unwrap(),
                r.get_as("n").unwrap(),
                r.get_as("total").unwrap(),
            )
        })
        .collect();
    assert_eq!(got, [(s.ann.id, 2, 15), (s.dee.id, 2, 4)]);

    let joined = Book::objects(db)
        .filter(Book::author.eq(s.ann.id))
        .aggregate([("titles", StringAgg::of(Book::title, ", "))])
        .await
        .unwrap();
    let mut parts: Vec<String> = joined
        .get_as::<String>("titles")
        .unwrap()
        .split(", ")
        .map(str::to_owned)
        .collect();
    parts.sort();
    assert_eq!(parts, ["Async", "Rust"]);
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit MONGODB_URL and an isolated live service"]
async fn joins_windows_and_distinct_on() {
    use siderite_orm::RowNumber;

    let (t, _) = TestDb::seeded().await.unwrap();
    let books = || Book::objects(&t.db);
    let joined = books()
        .filter(Book::author.join(Author::name).eq("Ann"))
        .select_related(Book::author_relation())
        .order_by([Book::id.asc()])
        .all()
        .await
        .unwrap();
    assert_eq!(titles(&joined), ["Rust", "Async"]);

    let winners = books()
        .distinct_on([Book::author.expr()])
        .order_by([Book::author.asc(), Book::likes.desc()])
        .all()
        .await
        .unwrap();
    assert_eq!(titles(&winners), ["Rust", "SQL", "Zig"]);

    let ranked = books()
        .annotate(
            "row_number",
            RowNumber::new()
                .partition_by([Book::author.expr()])
                .order_by([Book::likes.desc()]),
        )
        .order_by([Book::id.asc()])
        .all_annotated()
        .await
        .unwrap();
    let numbers: Vec<i64> = ranked
        .iter()
        .map(|(_, row)| row.get_as("row_number").unwrap())
        .collect();
    assert_eq!(numbers, [1, 2, 1, 2, 1]);
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit MONGODB_URL and an isolated live service"]
async fn array_aggregate_preserves_nulls_and_applies_filter() {
    use siderite_orm::ArrayAgg;

    let (t, _) = TestDb::seeded().await.unwrap();
    let row = Book::objects(&t.db)
        .aggregate([
            ("pages", ArrayAgg::of(Book::pages).filter(Book::likes.ge(5))),
            (
                "empty",
                ArrayAgg::of(Book::pages).filter(Book::likes.gt(100)),
            ),
        ])
        .await
        .unwrap();
    let mut values: Vec<Option<i32>> =
        serde_json::from_value(row.get_as("pages").unwrap()).unwrap();
    values.sort_unstable();
    assert_eq!(values, [None, Some(150), Some(300)]);
    assert_eq!(
        row.get_as::<Option<serde_json::Value>>("empty").unwrap(),
        None
    );
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit MONGODB_URL and an isolated live service"]
async fn correlated_subqueries_and_set_operations() {
    let (t, _) = TestDb::seeded().await.unwrap();
    let books = || Book::objects(&t.db);
    let authors = || Author::objects(&t.db);
    let has_book = books()
        .filter(Book::author.expr().eq(Expr::outer("id")))
        .exists_expr();
    assert_eq!(authors().filter(has_book).count().await.unwrap(), 3);
    let over_25 = authors()
        .filter(Author::age.gt(Some(25)))
        .subquery(Author::id.select());
    assert_eq!(
        books()
            .filter(Book::author.in_subquery(over_25))
            .count()
            .await
            .unwrap(),
        4
    );
    let ages = authors().subquery(Author::age.select());
    assert_eq!(
        books()
            .filter(!Book::pages.in_subquery(ages))
            .count()
            .await
            .unwrap(),
        0
    );

    let top_book = books()
        .filter(Book::author.expr().eq(Expr::outer("id")))
        .order_by([Book::likes.desc()])
        .limit(1)
        .subquery(Book::title.select());
    let names = authors()
        .order_by([Author::id.asc()])
        .values_list::<Option<String>, _>([("top_book", Expr::Subquery(Box::new(top_book)))])
        .await
        .unwrap();
    assert_eq!(
        names,
        [
            Some("Rust".into()),
            Some("SQL".into()),
            None,
            Some("Zig".into())
        ]
    );

    let popular = || books().filter(Book::likes.ge(5));
    let long = || books().filter(Book::pages.gt(Some(175)));
    assert_eq!(
        popular()
            .clone()
            .union(long())
            .unwrap()
            .count()
            .await
            .unwrap(),
        4
    );
    assert_eq!(
        popular()
            .clone()
            .union_all(long())
            .unwrap()
            .count()
            .await
            .unwrap(),
        5
    );
    let both = popular().intersection(long()).unwrap().all().await.unwrap();
    assert_eq!(titles(&both), ["Rust"]);
    let diff = popular()
        .difference(long())
        .unwrap()
        .order_by([Book::id.asc()])
        .all()
        .await
        .unwrap();
    assert_eq!(titles(&diff), ["Async", "SQL"]);
    t.cleanup().await;
}

#[tokio::test]
#[ignore = "requires explicit MONGODB_URL and an isolated live service"]
async fn distinct_set_members_keep_their_own_ordering() {
    let (t, _) = TestDb::seeded().await.unwrap();
    let books = || Book::objects(&t.db);
    let winners = || {
        books()
            .distinct_on([Book::author.expr()])
            .order_by([Book::likes.desc()])
    };
    let other = || books().filter(Book::title.eq("Async"));
    use siderite_orm::expr::Column;

    let left = winners()
        .union(other())
        .unwrap()
        .order_by([Expr::Column(Column::qualified("books", "title")).asc()])
        .all()
        .await
        .unwrap();
    let right = other()
        .union(winners())
        .unwrap()
        .order_by([Book::title.asc()])
        .all()
        .await
        .unwrap();
    assert_eq!(titles(&left), ["Async", "Rust", "SQL", "Zig"]);
    assert_eq!(titles(&right), titles(&left));
    t.cleanup().await;
}

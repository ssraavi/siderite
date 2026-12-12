//! Unit tests of the pure compiler (no server).
#![allow(clippy::unwrap_used)]

use super::compile::{CompiledQuery, CompiledWrite, FindQuery, Keys, Read};
use super::compile::{UpdateSpec, compile_query, compile_write};
use ::mongodb::bson::{Bson, Document, Regex, doc};
use siderite_orm::BackendCapabilityError as CapError;
use siderite_orm::WritePlan;
use siderite_orm::expr::{Column, DatePart, Field};
use siderite_orm::functions::{lower, substr};
use siderite_orm::{Count, DeletePlan, DistinctMode, Expr, Feature, InsertPlan};
use siderite_orm::{LockMode, Max, OrderDirection, OrmError, QueryPlan};
use siderite_orm::{Sum, UpdatePlan, Value};

struct T;
#[allow(non_upper_case_globals)]
impl T {
    const name: Field<T, String> = Field::new("name");
    const age: Field<T, Option<i32>> = Field::new("age");
    const team: Field<T, Option<i32>> = Field::new("team");
}

fn q(plan: &QueryPlan) -> CompiledQuery {
    compile_query(plan, &Keys::default()).unwrap()
}

/// The pipeline of a plan that must stay a pipeline.
fn pipeline(plan: &QueryPlan) -> Vec<Document> {
    match q(plan).read {
        Read::Pipeline(p) => p,
        Read::Find(f) => panic!("expected a pipeline, got {f:?}"),
    }
}

/// The `find` of a plan that must become one.
fn found(plan: &QueryPlan) -> FindQuery {
    match q(plan).read {
        Read::Find(f) => *f,
        Read::Pipeline(p) => panic!("expected a find, got {p:?}"),
    }
}

/// The filter of a plan, from its `find` or its leading `$match`.
fn matched(plan: &QueryPlan) -> Document {
    match q(plan).read {
        Read::Find(f) => f.filter,
        Read::Pipeline(p) => p[0].get_document("$match").unwrap().clone(),
    }
}

fn base() -> QueryPlan {
    QueryPlan::from_table("users")
}

#[test]
fn key_column_maps_to_id_everywhere() {
    let plan = base()
        .filter(Expr::col("id").gt(5_i64))
        .order_by(Expr::col("id"), OrderDirection::Desc)
        .select(Expr::col("id"), None);
    let f = found(&plan);
    assert_eq!(f.filter, doc! { "_id": { "$gt": 5_i64 } });
    assert_eq!(f.sort, Some(doc! { "_id": -1 }));
    assert_eq!(f.projection, Some(doc! { "_id": 1 }));
    // The same through a pipeline.
    let p = pipeline(&plan.clone().select(lower(T::name.expr()), Some("l")));
    assert_eq!(p[0], doc! { "$match": { "_id": { "$gt": 5_i64 } } });
    assert_eq!(p[1], doc! { "$sort": { "_id": -1 } });
    let custom = compile_query(
        &base().filter(Expr::col("slug").eq("a")),
        &Keys::default().with("users", "slug"),
    )
    .unwrap();
    let Read::Find(f) = custom.read else {
        panic!("not a find");
    };
    // A single key equality is the bare form the server answers fastest.
    assert_eq!(f.filter, doc! { "_id": "a" });
    assert_eq!(custom.pk, "slug");
}

#[test]
fn comparisons_use_query_operators_with_sql_null_semantics() {
    assert_eq!(
        matched(&base().filter(T::age.ge(3))),
        doc! { "age": { "$gte": 3_i64 } }
    );
    assert_eq!(
        matched(&base().filter(T::age.ne(3))),
        doc! { "age": { "$nin": [3_i64, Bson::Null] } }
    );
    assert_eq!(
        matched(&base().filter(T::age.eq(None::<i32>))),
        doc! { "age": Bson::Null }
    );
    assert_eq!(
        matched(&base().filter(T::age.ne(None::<i32>))),
        doc! { "age": { "$ne": Bson::Null } }
    );
    // `3 < age` flips to `age > 3`.
    assert_eq!(
        matched(&base().filter(Expr::val(3_i64).lt(Expr::col("age")))),
        doc! { "age": { "$gt": 3_i64 } }
    );
    // exclude(age > 3) is age <= 3 (NULL stays out), not `$not`.
    assert_eq!(
        matched(&base().exclude(T::age.gt(3))),
        doc! { "age": { "$lte": 3_i64 } }
    );
    assert_eq!(
        matched(&base().exclude(T::age.eq(3))),
        doc! { "age": { "$nin": [3_i64, Bson::Null] } }
    );
    assert_eq!(
        matched(&base().exclude(T::age.is_in([1, 2]))),
        doc! { "age": { "$nin": [1_i64, 2_i64, Bson::Null] } }
    );
    assert_eq!(
        matched(&base().exclude(T::age.range(1, 5))),
        doc! { "$or": [
            { "age": { "$lt": 1_i64 } },
            { "age": { "$gt": 5_i64 } },
        ] }
    );
    assert_eq!(
        matched(&base().exclude(T::age.is_null())),
        doc! { "age": { "$ne": Bson::Null } }
    );
}

#[test]
fn boolean_structure_applies_de_morgan_when_negated() {
    let both = T::age.gt(3).and(T::team.eq(1));
    assert_eq!(
        matched(&base().filter(both.clone())),
        doc! { "$and": [
            { "age": { "$gt": 3_i64 } },
            { "team": { "$eq": 1_i64 } },
        ] }
    );
    assert_eq!(
        matched(&base().exclude(both)),
        doc! { "$or": [
            { "age": { "$lte": 3_i64 } },
            { "team": { "$nin": [1_i64, Bson::Null] } },
        ] }
    );
    assert_eq!(
        matched(&base().filter(Expr::Or(vec![]))),
        doc! { "$expr": false }
    );
    assert_eq!(
        found(&base().filter(Expr::And(vec![]))),
        FindQuery::default()
    );
}

#[test]
fn text_lookups_are_escaped_regexes() {
    assert_eq!(
        matched(&base().filter(T::name.icontains("a.b"))),
        doc! { "name": { "$regex": "a\\.b", "$options": "i" } }
    );
    assert_eq!(
        matched(&base().filter(T::name.starts_with("x+"))),
        doc! { "name": { "$regex": "^x\\+" } }
    );
    assert_eq!(
        matched(&base().filter(T::name.ends_with("$"))),
        doc! { "name": { "$regex": "\\$\\z" } }
    );
    assert_eq!(
        matched(&base().filter(T::name.iexact("Bob"))),
        doc! { "name": { "$regex": "^Bob\\z", "$options": "i" } }
    );
    assert_eq!(
        matched(&base().filter(T::name.regex("^a.*"))),
        doc! { "name": { "$regex": "^a.*" } }
    );
    // Negation keeps NULL out.
    let negated = Bson::RegularExpression(Regex {
        pattern: "q".try_into().unwrap(),
        options: "".try_into().unwrap(),
    });
    assert_eq!(
        matched(&base().exclude(T::name.contains("q"))),
        doc! { "name": { "$ne": Bson::Null, "$not": negated } }
    );
    let invalid = base().filter(T::name.contains("\0"));
    assert!(compile_query(&invalid, &Keys::default()).is_err());
}

#[test]
fn other_predicates_fall_back_to_expr_with_null_guards() {
    let m = matched(&base().filter(T::age.gt(T::team)));
    let expr = m.get_document("$expr").unwrap();
    assert!(expr.contains_key("$cond"), "{expr:?}");
    let m = matched(&base().filter(lower(T::name.expr()).eq("x")));
    assert!(m.contains_key("$expr"));
    let m = matched(&base().exclude(T::age.gt(T::team)));
    let text = format!("{m:?}");
    assert!(text.contains("$let") && text.contains("$not"), "{text}");
}

#[test]
fn projection_and_ordering_compile_to_project_and_sort() {
    let plan = base()
        .select(Expr::col("id"), Some("id"))
        .select(T::name.expr(), Some("n"))
        .select(Expr::val(1_i64), Some("one"))
        .order_by(lower(T::name.expr()), OrderDirection::Asc)
        .order_by(Expr::col("age"), OrderDirection::Desc)
        .offset(2)
        .limit(3);
    let c = q(&plan);
    assert_eq!(c.columns, ["id", "n", "one"]);
    let p = pipeline(&plan);
    assert_eq!(p.len(), 5);
    assert!(p[0].contains_key("$addFields"));
    assert_eq!(p[1], doc! { "$sort": { "__sort0": 1, "age": -1 } });
    assert_eq!(p[2], doc! { "$skip": 2_i64 });
    assert_eq!(p[3], doc! { "$limit": 3_i64 });
    assert_eq!(
        p[4],
        doc! { "$project": {
            "_id": 0_i64, "id": "$_id", "n": "$name",
            "one": { "$literal": 1_i64 },
        } }
    );
    // Whole documents: temporaries are dropped afterwards.
    let sorted = base().order_by(lower(T::name.expr()), OrderDirection::Asc);
    let p = pipeline(&sorted);
    assert_eq!(p.last().unwrap(), &doc! { "$unset": ["__sort0"] });
}

#[test]
fn simple_reads_compile_to_find() {
    // A primary-key get: whole documents, the ordering dropped.
    let get = base()
        .filter(Expr::col("id").eq(1_i64))
        .order_by(Expr::col("name"), OrderDirection::Asc)
        .limit(2);
    let c = q(&get);
    assert!(c.columns.is_empty() && c.empty_row.is_none());
    assert_eq!(
        c.read,
        Read::Find(Box::new(FindQuery {
            filter: doc! { "_id": 1_i64 },
            limit: Some(2),
            ..FindQuery::default()
        }))
    );
    // Filter, plain projection (alias equal to the name), ordering, paging.
    let page = base()
        .filter(T::age.gt(3).and(lower(T::name.expr()).eq("x")))
        .select(Expr::col("name"), Some("name"))
        .select(Expr::Column(Column::qualified("users", "age")), None)
        .order_by(Expr::col("age"), OrderDirection::Desc)
        .order_by(Expr::col("id"), OrderDirection::Asc)
        .offset(5)
        .limit(10);
    let c = q(&page);
    assert_eq!(c.columns, ["name", "age"]);
    let f = found(&page);
    assert!(f.filter.contains_key("$and"), "{:?}", f.filter);
    assert_eq!(f.projection, Some(doc! { "name": 1, "age": 1, "_id": 0 }));
    assert_eq!(f.sort, Some(doc! { "age": -1, "_id": 1 }));
    assert_eq!((f.skip, f.limit), (Some(5), Some(10)));
    // `id = x` among other conditions keeps the sort.
    let and = base()
        .filter(Expr::col("id").eq(1_i64).and(T::age.gt(1)))
        .order_by(Expr::col("age"), OrderDirection::Asc);
    assert_eq!(found(&and).sort, Some(doc! { "age": 1 }));
    // Offset 0 is no skip; DISTINCT over whole documents is a no-op.
    let f = found(&base().offset(0).distinct(DistinctMode::All));
    assert_eq!(f.skip, None);
}

#[test]
fn find_options_fetch_a_limited_result_in_one_batch() {
    let o = found(&base().limit(500)).options();
    assert_eq!((o.limit, o.batch_size), (Some(500), Some(500)));
    // Up to the default first batch the server needs no batch size.
    let query = base().filter(Expr::col("id").eq(1_i64)).limit(2);
    let o = found(&query).options();
    assert_eq!((o.limit, o.batch_size), (Some(2), None));
    let o = found(&base().limit(101)).options();
    assert_eq!(o.batch_size, None);
    let o = found(&base().limit(102)).options();
    assert_eq!(o.batch_size, Some(102));
    let o = found(&base().offset(3)).options();
    assert_eq!((o.skip, o.limit, o.batch_size), (Some(3), None, None));
    let o = found(&base().limit(u64::from(u32::MAX))).options();
    assert_eq!(o.batch_size, None);
}

#[test]
fn other_reads_stay_pipelines() {
    let renamed = base().select(Expr::col("name"), Some("n"));
    let computed = base().select(lower(T::name.expr()), Some("name"));
    let sorted = base().order_by(lower(T::name.expr()), OrderDirection::Asc);
    let distinct = base()
        .select(Expr::col("team"), None)
        .distinct(DistinctMode::All);
    let counted = base().select(Count::all(), Some("n"));
    let mut grouped = base().select(Expr::col("team"), None);
    grouped.grouping = vec![Expr::col("team")];
    let derived = QueryPlan::from_subquery(base().limit(3), "d");
    let no_rows = base().limit(0);
    for plan in [
        renamed, computed, sorted, distinct, counted, grouped, derived, no_rows,
    ] {
        assert!(matches!(q(&plan).read, Read::Pipeline(_)), "{plan:?}");
    }
    // Invalid plans still fail on the find path.
    let column = Expr::Column(Column::qualified("other", "a"));
    let qualified = base().select(column, None);
    assert!(compile_query(&qualified, &Keys::default()).is_err());
    assert!(
        compile_query(
            &base().order_by(Expr::col("$a"), OrderDirection::Asc),
            &Keys::default()
        )
        .is_err()
    );
}

#[test]
fn count_star_is_count_and_reports_the_empty_row() {
    let plan = base()
        .filter(T::age.gt(1))
        .select(Count::all(), Some("count"));
    assert_eq!(pipeline(&plan)[1], doc! { "$count": "count" });
    assert_eq!(q(&plan).empty_row, Some(vec![Value::Int(0)]));
    let sum = base().select(Sum::of(Expr::col("age")), Some("s"));
    assert_eq!(q(&sum).empty_row, Some(vec![Value::Null]));
    assert!(pipeline(&sum)[0].contains_key("$group"));
}

#[test]
fn grouping_having_and_ordering_use_group_output() {
    let mut plan = base()
        .select(Expr::col("team"), Some("team"))
        .select(Count::all(), Some("n"))
        .select(Max::of(Expr::col("age")), Some("oldest"))
        .order_by(Expr::from(Count::all()), OrderDirection::Desc);
    plan.grouping = vec![Expr::col("team")];
    plan.having = Some(Expr::from(Count::all()).gt(1_i64));
    let p = pipeline(&plan);
    let group = p[0].get_document("$group").unwrap();
    assert_eq!(group.get_document("_id").unwrap(), &doc! { "k0": "$team" });
    assert!(group.contains_key("a0") && group.contains_key("a1"));
    assert!(p[1].get_document("$match").unwrap().contains_key("$expr"));
    let project = p[2].get_document("$project").unwrap();
    assert_eq!(project.get_str("team").unwrap(), "$_id.k0");
    assert_eq!(project.get_str("n").unwrap(), "$a0");
    assert_eq!(p[3], doc! { "$sort": { "n": -1 } });
    assert!(q(&plan).empty_row.is_none());
    // A bare column outside the grouping is rejected.
    let mut bad = base()
        .select(Expr::col("name"), Some("name"))
        .select(Count::all(), Some("n"));
    bad.grouping = vec![Expr::col("team")];
    assert!(compile_query(&bad, &Keys::default()).is_err());
}

#[test]
fn distinct_and_derived_tables_compile_to_stages() {
    let plan = base()
        .select(Expr::col("team"), Some("team"))
        .distinct(DistinctMode::All)
        .order_by(Expr::col("team"), OrderDirection::Asc)
        .limit(4);
    let p = pipeline(&plan);
    let names: Vec<&str> = p
        .iter()
        .map(|s| s.keys().next().unwrap().as_str())
        .collect();
    assert_eq!(
        names,
        ["$project", "$group", "$replaceRoot", "$sort", "$limit"]
    );
    let source = QueryPlan::from_subquery(base().limit(3), "counted");
    let counted = source.select(Count::all(), Some("count"));
    assert_eq!(q(&counted).collection, "users");
    let p = pipeline(&counted);
    assert_eq!(p[0], doc! { "$limit": 3_i64 });
    // The inner whole-document output exposes the key column.
    assert_eq!(p[1], doc! { "$addFields": { "id": "$_id" } });
    assert_eq!(p[2], doc! { "$unset": "_id" });
    assert_eq!(p.last().unwrap(), &doc! { "$count": "count" });
}

#[test]
fn unsupported_plans_are_rejected_at_compile_time() {
    let keys = Keys::default();
    let feature = |plan: &QueryPlan| match compile_query(plan, &keys) {
        Err(OrmError::Capability(CapError::Unsupported { feature, .. })) => Some(feature),
        Err(OrmError::Capability(CapError::RowLockingUnsupported { .. })) => {
            Some(Feature::RowLocking)
        }
        _ => None,
    };
    assert_eq!(
        feature(&base().lock(LockMode::ForUpdate)),
        Some(Feature::RowLocking)
    );
    // Unbounded scalar subqueries compile; several rows fail at run time.
    let inner = base().select(Expr::col("a"), None);
    let scalar = base().select(Expr::Subquery(Box::new(inner)), Some("s"));
    assert!(compile_query(&scalar, &keys).is_ok());
    // EXISTS over an ungrouped aggregate still needs its empty row.
    let counted = base().select(siderite_orm::Count::all(), None);
    let exists = base().filter(Expr::exists(counted));
    assert_eq!(feature(&exists), Some(Feature::Subqueries));
    // Structural problems are InvalidPlan, not capability errors.
    let outer = base().filter(Expr::outer("a").eq(1_i64));
    assert!(feature(&outer).is_none());
    assert!(compile_query(&outer, &keys).is_err());
    for name in ["a.b", "$a"] {
        let invalid = base().filter(Expr::col(name).eq(1_i64));
        assert!(compile_query(&invalid, &keys).is_err());
    }
    assert!(compile_query(&QueryPlan::from_table("a.b"), &keys).is_err());
    let column = Expr::Column(Column::qualified("other", "a"));
    let qualified = base().filter(column.eq(1_i64));
    assert!(compile_query(&qualified, &keys).is_err());
}

#[test]
fn expressions_compile_to_aggregation_operators() {
    let plan = base()
        .select(substr(T::name.expr(), 2, Some(3)), Some("s"))
        .select(T::age.expr() + 1_i64, Some("next"))
        .select(
            Expr::Case {
                branches: vec![(T::age.gt(1), Expr::val("old"))],
                otherwise: None,
            },
            Some("c"),
        );
    let text = format!("{:?}", pipeline(&plan)[0]);
    for needle in ["$substrCP", "$subtract", "$add", "$switch"] {
        assert!(text.contains(needle), "{needle} missing in {text}");
    }
    let quarter = Expr::col("d").date_part(DatePart::Quarter);
    let dates = base().select(quarter, Some("q"));
    assert!(format!("{:?}", pipeline(&dates)[0]).contains("$dateFromString"));
}

#[test]
fn writes_compile_with_key_mapping() {
    let keys = Keys::default();
    let insert = InsertPlan {
        table: "users".into(),
        columns: vec!["id".into(), "name".into()],
        rows: vec![
            vec![Value::Int(1), "a".into()],
            vec![Value::Int(2), "b".into()],
        ],
        returning: vec!["id".into()],
    };
    let plan = WritePlan::Insert(insert);
    let compiled = compile_write(&plan, &keys).unwrap();
    let CompiledWrite::Insert(i) = compiled else {
        panic!("not an insert");
    };
    assert_eq!(i.docs[0], doc! { "_id": 1_i64, "name": "a" });
    let generated = InsertPlan {
        table: "users".into(),
        columns: vec!["name".into()],
        rows: vec![vec!["a".into()]],
        returning: vec![],
    };
    let plan = WritePlan::Insert(generated);
    let compiled = compile_write(&plan, &keys).unwrap();
    let CompiledWrite::Insert(i) = compiled else {
        panic!("not an insert");
    };
    assert_eq!(i.docs[0], doc! { "name": "a" });

    let literal = UpdatePlan {
        table: "users".into(),
        assignments: vec![
            ("age".into(), Expr::val(3_i64)),
            ("nick".into(), Expr::val(Value::Null)),
        ],
        filter: Some(Expr::col("id").eq(1_i64)),
        returning: vec![],
    };
    let plan = WritePlan::Update(literal);
    let compiled = compile_write(&plan, &keys).unwrap();
    let CompiledWrite::Update(u) = compiled else {
        panic!("not an update");
    };
    assert_eq!(u.filter, doc! { "_id": { "$eq": 1_i64 } });
    assert_eq!(
        u.update,
        UpdateSpec::Set(doc! { "$set": { "age": 3_i64, "nick": Bson::Null } })
    );
    let f = UpdatePlan {
        table: "users".into(),
        assignments: vec![("age".into(), Expr::col("age") + 1_i64)],
        filter: None,
        returning: vec!["age".into()],
    };
    let plan = WritePlan::Update(f);
    let compiled = compile_write(&plan, &keys).unwrap();
    let CompiledWrite::Update(u) = compiled else {
        panic!("not an update");
    };
    assert!(u.filter.is_empty());
    assert!(matches!(u.update, UpdateSpec::Pipeline(ref p) if p.len() == 1));
    let pk_update = UpdatePlan {
        table: "users".into(),
        assignments: vec![("id".into(), Expr::val(3_i64))],
        filter: None,
        returning: vec![],
    };
    assert!(compile_write(&WritePlan::Update(pk_update), &keys).is_err());
    let sub_delete = DeletePlan {
        table: "users".into(),
        filter: Some(Expr::col("id").in_subquery(base())),
        returning: vec![],
    };
    assert!(matches!(
        compile_write(&WritePlan::Delete(sub_delete), &keys),
        Err(OrmError::Capability(_))
    ));
}

#[test]
fn join_predicate_requires_qualified_columns() {
    use siderite_orm::{JoinKind, QuerySource};

    let join = |on| base().join(JoinKind::Left, QuerySource::table("teams"), on);
    let stages = pipeline(&join(
        Expr::Column(Column::qualified("users", "team"))
            .eq(Expr::Column(Column::qualified("teams", "id"))),
    ));
    let lookup = stages[1].get_document("$lookup").unwrap();
    assert_eq!(lookup.get_str("from").unwrap(), "teams");
    assert_eq!(
        lookup.get_document("let").unwrap(),
        &doc! { "outer": "$$ROOT" }
    );
    let predicate = lookup.get_array("pipeline").unwrap()[0].to_string();
    assert!(predicate.contains("$$outer.root.team"), "{predicate}");
    assert!(predicate.contains("$_id"), "{predicate}");
    assert!(
        compile_query(
            &join(Expr::col("team").eq(Expr::col("id"))),
            &Keys::default(),
        )
        .unwrap_err()
        .to_string()
        .contains("requires a source")
    );
}

fn team_join() -> QueryPlan {
    use siderite_orm::{JoinKind, QuerySource};

    let on = Expr::Column(Column::qualified("users", "team"))
        .eq(Expr::Column(Column::qualified("teams", "id")));
    base().join(JoinKind::Inner, QuerySource::table("teams"), on)
}

#[test]
fn lookup_exposes_comparisons_and_keeps_null_guards() {
    let mut plan = team_join();
    plan.joins[0].on = plan.joins[0]
        .on
        .clone()
        .and(Expr::Column(Column::qualified("teams", "size")).gt(3_i64));
    let stages = pipeline(&plan);
    let lookup = stages[1].get_document("$lookup").unwrap();
    let predicate = &lookup.get_array("pipeline").unwrap()[0];
    let nonnull = |field: &str| {
        let guarded = doc! { "$ifNull": [field, Bson::Null] };
        doc! { "$not": [{ "$eq": [guarded, Bson::Null] }] }
    };
    assert_eq!(
        predicate,
        &Bson::from(doc! { "$match": { "$expr": { "$and": [
            { "$and": [
                { "$eq": ["$$outer.root.team", "$_id"] },
                nonnull("$$outer.root.team"),
                nonnull("$_id"),
            ] },
            { "$and": [
                { "$gt": ["$size", { "$literal": 3_i64 }] },
                nonnull("$size"),
            ] },
        ] } } }),
    );
}

#[test]
fn limited_join_ordered_by_the_base_key_sorts_before_lookup() {
    let plan = team_join()
        .order_by(Expr::col("id"), OrderDirection::Desc)
        .offset(2)
        .limit(3);
    let stages = pipeline(&plan);
    assert_eq!(stages[0], doc! { "$sort": { "_id": -1 } });
    assert!(stages[2].contains_key("$lookup"));
    assert!(stages[3].contains_key("$unwind"));
    assert_eq!(stages[4], doc! { "$skip": 2_i64 });
    assert_eq!(stages[5], doc! { "$limit": 3_i64 });
    assert_eq!(stages.iter().filter(|s| s.contains_key("$sort")).count(), 1);
}

#[test]
fn other_join_orderings_stay_after_lookup() {
    let id = || Expr::col("id");
    let age = || Expr::col("age");
    let team_name = || Expr::Column(Column::qualified("teams", "name"));
    let key_order = || team_join().order_by(id(), OrderDirection::Asc);
    let mut derived = key_order().limit(2);
    let subquery = base().select(id(), None);
    derived.source = QueryPlan::from_subquery(subquery, "users").source;
    for plan in [
        key_order(),
        key_order().order_by(age(), OrderDirection::Desc).limit(2),
        team_join().order_by(age(), OrderDirection::Asc).limit(2),
        team_join()
            .order_by(team_name(), OrderDirection::Asc)
            .limit(2),
        derived,
    ] {
        let stages = pipeline(&plan);
        let lookup = stages
            .iter()
            .position(|s| s.contains_key("$lookup"))
            .unwrap();
        let sort = stages.iter().position(|s| s.contains_key("$sort"));
        let sort = sort.unwrap();
        assert!(lookup < sort, "{stages:?}");
    }
}

#[test]
fn distinct_on_collects_aggregates_used_only_as_keys() {
    let mut plan = base()
        .select(Expr::col("team"), None)
        .distinct(DistinctMode::On(vec![Sum::of(T::age).into()]));
    plan.grouping = vec![Expr::col("team")];
    let stages = pipeline(&plan);
    assert_eq!(
        stages[0]
            .get_document("$group")
            .unwrap()
            .get_document("a0")
            .unwrap(),
        &doc! { "$sum": "$age" },
    );
    assert!(
        stages[1]
            .get_document("$replaceWith")
            .unwrap()
            .get_document("key")
            .unwrap()
            .get("k0")
            .unwrap()
            .to_string()
            .contains("$a0")
    );
}

#[test]
fn set_operation_orders_before_choosing_left_distinct_rows() {
    use siderite_orm::{Compound, SetOp};

    let mut plan = base()
        .select(Expr::col("id"), None)
        .distinct(DistinctMode::On(vec![Expr::col("team")]))
        .order_by(Expr::col("id"), OrderDirection::Desc);
    plan.compound.push(Compound {
        op: SetOp::Union,
        plan: base().select(Expr::col("id"), None),
    });
    let stages = pipeline(&plan);
    assert_eq!(stages[2], doc! { "$sort": { "sort.s0": -1_i32 } });
    assert_eq!(
        stages[3],
        doc! { "$group": { "_id": "$key", "row": { "$first": "$row" } } }
    );
    assert!(stages.iter().any(|stage| stage.contains_key("$unionWith")));
    assert_eq!(stages.last().unwrap(), &doc! { "$sort": { "id": -1_i32 } });
}

#[test]
fn window_subquery_and_array_agg_have_offline_pipeline_coverage() {
    use siderite_orm::{ArrayAgg, RowNumber};

    let window = RowNumber::new().order_by([Expr::col("id").desc()]);
    let stages = pipeline(&base().select(window, Some("position")));
    let window = stages
        .iter()
        .find_map(|stage| stage.get_document("$setWindowFields").ok())
        .unwrap();
    assert_eq!(
        window.get_document("output").unwrap(),
        &doc! { "window0": { "$documentNumber": {} } }
    );

    let inner = QueryPlan::from_table("teams")
        .limit(1)
        .select(Expr::col("id"), None);
    let stages = pipeline(&base().select(Expr::Subquery(Box::new(inner)), Some("team")));
    let lookup = stages[1].get_document("$lookup").unwrap();
    assert_eq!(lookup.get_str("from").unwrap(), "teams");
    assert_eq!(
        lookup.get_array("pipeline").unwrap()[0],
        Bson::Document(doc! { "$limit": 1_i64 })
    );

    let stages = pipeline(&base().select(ArrayAgg::of(T::age), Some("ages")));
    let accumulator = stages[0]
        .get_document("$group")
        .unwrap()
        .get_document("a0")
        .unwrap();
    assert_eq!(
        accumulator,
        &doc! { "$push": { "value": { "$ifNull": ["$age", Bson::Null] } } }
    );
}

#[test]
fn qualified_set_order_follows_the_left_projection() {
    use siderite_orm::{Compound, SetOp};

    let inner = base()
        .select(Expr::col("name"), Some("display_name"))
        .distinct(DistinctMode::On(vec![Expr::col("team")]))
        .order_by(Expr::col("age"), OrderDirection::Desc);
    let mut plan = QueryPlan::from_subquery(inner, "distinct_member")
        .select(Expr::col("display_name"), None)
        .order_by(
            Expr::Column(Column::qualified("users", "name")),
            OrderDirection::Asc,
        );
    plan.compound.push(Compound {
        op: SetOp::Union,
        plan: base().select(Expr::col("name"), Some("display_name")),
    });
    let stages = pipeline(&plan);
    assert_eq!(stages[2], doc! { "$sort": { "sort.s0": -1_i32 } });
    assert_eq!(
        stages.last().unwrap(),
        &doc! { "$sort": { "display_name": 1_i32 } }
    );

    for (source, column) in [("other", "name"), ("users", "age")] {
        plan.ordering[0].expr = Expr::Column(Column::qualified(source, column));
        let error = compile_query(&plan, &Keys::default()).unwrap_err();
        assert!(error.to_string().contains("must reference its output"));
    }
}

//! Compile joins to a correlated lookup and unwind each matching row.

use super::expr::join_predicate;
use super::{Ctx, Keys, Res, Scope, check_name, invalid, unsupported};
use mongodb::bson::{Document, doc};
use siderite_orm::{Feature, JoinKind, QueryPlan};

pub(super) struct Source<'a> {
    pub(super) alias: &'a str,
    pub(super) pk: &'a str,
    pub(super) field: String,
}

pub(super) fn append<'a>(
    pipeline: &mut Vec<Document>,
    plan: &'a QueryPlan,
    keys: &'a Keys,
    root: &Ctx<'_>,
) -> Res<Vec<Source<'a>>> {
    let mut sources: Vec<Source<'_>> = Vec::with_capacity(plan.joins.len());
    if !plan.joins.is_empty() {
        // Keep user fields separate from synthetic lookup results.
        pipeline.push(doc! { "$replaceWith": { "root": "$$ROOT" } });
    }
    for join in &plan.joins {
        if join.source.subquery.is_some() {
            return Err(unsupported(Feature::Subqueries));
        }
        let collection = join.source.name.as_ref();
        check_name(collection)?;
        let alias = join.source.reference().as_ref();
        if alias == root.root || sources.iter().any(|source| source.alias == alias) {
            return Err(invalid(format!("duplicate MongoDB source `{alias}`")));
        }
        let outer = Ctx {
            joins: &sources,
            wrapped: true,
            ..*root
        };
        let pk = keys.pk(collection);
        let inner = Ctx {
            lookup_outer: Some(&outer),
            correlation: root.correlation,
            ..Ctx::new(alias, Some(pk))
        };
        let on = join_predicate(&join.on, &Scope::row(&inner))?;
        let field = format!("joined{}", sources.len());
        pipeline.push(doc! { "$lookup": {
            "from": collection,
            "let": { "outer": "$$ROOT" },
            "pipeline": [{ "$match": { "$expr": on } }],
            "as": field.as_str(),
        } });
        pipeline.push(doc! { "$unwind": {
            "path": format!("${field}"),
            "preserveNullAndEmptyArrays": join.kind == JoinKind::Left,
        } });
        sources.push(Source { alias, pk, field });
    }
    Ok(sources)
}

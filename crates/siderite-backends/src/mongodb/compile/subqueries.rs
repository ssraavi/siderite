//! Correlated read subqueries. Lookup results carry only the SQL predicate
//! state, so a large IN query need not materialize a large array of values.

use super::expr::expr_bson;
use super::pipeline::build_with_outer;
use super::{Ctx, Keys, Res, Scope, invalid, unsupported};
use crate::mongodb::value::to_bson;
use mongodb::bson::{Bson, Document, doc};
use siderite_orm::expr::Lookup;
use siderite_orm::{DistinctMode, Expr, Feature, QueryPlan};

pub(super) fn collect(plan: &QueryPlan, grouped: bool) -> Res<Vec<Expr>> {
    let mut out = Vec::new();
    if let Some(filter) = &plan.filter {
        visit(filter, &mut out)?;
    }

    let on = match &plan.distinct {
        DistinctMode::On(keys) => keys.as_slice(),
        _ => &[],
    };
    let mut other = Vec::new();
    for expr in plan
        .projection
        .iter()
        .map(|select| &select.expr)
        .chain(plan.having.iter())
        .chain(&plan.grouping)
        .chain(plan.ordering.iter().map(|order| &order.expr))
        .chain(on)
    {
        visit(expr, &mut other)?;
    }
    if grouped && !other.is_empty() {
        return Err(unsupported(Feature::Subqueries));
    }
    for expr in other {
        if !out.contains(&expr) {
            out.push(expr);
        }
    }
    Ok(out)
}

fn visit(expr: &Expr, out: &mut Vec<Expr>) -> Res<()> {
    for child in expr.children() {
        visit(child, out)?;
    }
    if expr.subplan().is_some() && !out.contains(expr) {
        out.push(expr.clone());
    }
    Ok(())
}

pub(super) fn append(
    pipeline: &mut Vec<Document>,
    expr: &Expr,
    index: usize,
    keys: &Keys,
    ctx: &Ctx<'_>,
) -> Res<()> {
    let plan = expr
        .subplan()
        .ok_or_else(|| invalid("expected a MongoDB subquery"))?;
    let mut inner = build_with_outer(plan, keys, Some(ctx))?;
    if inner.empty_row.is_some() && !matches!(expr, Expr::Subquery(_)) {
        return Err(unsupported(Feature::Subqueries));
    }
    let mut bindings = doc! { "outerRow": "$$ROOT" };
    match expr {
        Expr::Exists(_) => {
            inner.pipeline.push(doc! { "$limit": 1_i32 });
            inner.pipeline.push(doc! {
                "$project": { "_id": 0_i32, "exists": { "$literal": true } },
            });
        }
        Expr::Lookup {
            expr,
            lookup: Lookup::InSubquery(_),
        } => {
            let [column] = inner.columns.as_slice() else {
                return Err(invalid(
                    "IN subquery needs exactly one projected \
                    column",
                ));
            };
            bindings.insert(
                "needle",
                doc! {
                    "$ifNull": [expr_bson(expr, &Scope::row(ctx))?, Bson::Null]
                },
            );
            inner.pipeline.push(doc! { "$project": {
                "_id": 0_i32,
                "value": { "$ifNull": [format!("${column}"), Bson::Null] },
            } });
            let unknown = doc! { "$or": [
                { "$eq": ["$value", Bson::Null] },
                { "$eq": ["$$needle", Bson::Null] },
            ] };
            inner.pipeline.push(doc! { "$group": {
                "_id": Bson::Null,
                "matched": { "$max": { "$and": [
                    { "$not": [unknown.clone()] },
                    { "$eq": ["$value", "$$needle"] },
                ] } },
                "unknown": { "$max": unknown },
            } });
        }
        Expr::Subquery(_) => {
            let [column] = inner.columns.as_slice() else {
                return Err(invalid(
                    "a scalar subquery needs exactly one projected column",
                ));
            };
            inner.pipeline.push(doc! { "$project": {
                "_id": 0_i32,
                "value": { "$ifNull": [format!("${column}"), Bson::Null] },
            } });
            let fallback = match inner.empty_row.as_deref() {
                Some([value]) => to_bson(value)?,
                _ => Bson::Null,
            };
            inner.pipeline.extend(single_row(fallback));
        }
        _ => return Err(unsupported(Feature::Subqueries)),
    }
    pipeline.push(doc! { "$lookup": {
        "from": inner.collection,
        "let": bindings,
        "pipeline": inner.pipeline,
        "as": format!("subquery{index}"),
    } });
    Ok(())
}

/// Stages reducing a scalar subquery's `{value}` rows to exactly one, as
/// SQL does: `fallback` when there is none (`NULL`, or the value of an
/// ungrouped aggregate over no rows), and an error when there are several.
fn single_row(fallback: Bson) -> [Document; 2] {
    let rows = doc! { "$size": "$rows" };
    // Converting this non-constant text fails, aborting the query with
    // the message; `$switch` evaluates only the matching branch.
    let several = doc! { "$toInt": { "$concat": [
        "more than one row returned by a scalar subquery: ",
        { "$toString": rows.clone() },
    ] } };
    [
        doc! { "$facet": { "rows": [{ "$limit": 2_i32 }] } },
        doc! { "$project": { "value": { "$switch": {
            "branches": [
                {
                    "case": { "$eq": [rows.clone(), 0_i32] },
                    "then": { "$literal": fallback },
                },
                { "case": { "$gt": [rows, 1_i32] }, "then": several },
            ],
            "default": { "$arrayElemAt": ["$rows.value", 0_i32] },
        } } } },
    ]
}

pub(super) fn result(expr: &Expr, index: usize) -> Bson {
    let field = format!("$subquery{index}");
    if matches!(expr, Expr::Exists(_)) {
        return Bson::Document(doc! { "$gt": [{ "$size": field }, 0_i32] });
    }
    if matches!(expr, Expr::Subquery(_)) {
        let values = format!("{field}.value");
        return Bson::Document(doc! {
            "$ifNull": [{ "$arrayElemAt": [values, 0_i32] }, Bson::Null]
        });
    }
    Bson::Document(doc! { "$let": {
        "vars": { "result": { "$arrayElemAt": [field, 0_i32] } },
        "in": { "$switch": {
            "branches": [
                {
                    "case": { "$ifNull": ["$$result.matched", false] },
                    "then": true,
                },
                {
                    "case": { "$ifNull": ["$$result.unknown", false] },
                    "then": Bson::Null,
                },
            ],
            "default": false,
        } },
    } })
}

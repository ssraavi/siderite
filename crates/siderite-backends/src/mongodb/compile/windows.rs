//! Lower supported ungrouped SQL windows to MongoDB window stages.

use super::expr::expr_bson;
use super::{Ctx, Res, Scope, unsupported};
use mongodb::bson::{Bson, Document, doc};
use siderite_orm::{Expr, Feature, OrderDirection, QueryPlan, Window, WindowFunc};

pub(super) fn collect(plan: &QueryPlan) -> Vec<Window> {
    let mut windows = Vec::new();
    let keys = match &plan.distinct {
        siderite_orm::DistinctMode::On(keys) => keys.as_slice(),
        _ => &[],
    };
    for expr in plan
        .projection
        .iter()
        .map(|select| &select.expr)
        .chain(plan.ordering.iter().map(|order| &order.expr))
        .chain(keys)
    {
        visit(expr, &mut windows);
    }
    windows
}

fn visit(expr: &Expr, windows: &mut Vec<Window>) {
    if let Expr::Window(window) = expr {
        if !windows.contains(window) {
            windows.push(window.as_ref().clone());
        }
        return;
    }
    for child in expr.children() {
        visit(child, windows);
    }
}

pub(super) fn append(pipeline: &mut Vec<Document>, windows: &[Window], ctx: &Ctx<'_>) -> Res<()> {
    let scope = Scope::row(ctx);
    for (i, window) in windows.iter().enumerate() {
        let mut partition = Document::new();
        for (index, expr) in window.partition_by.iter().enumerate() {
            partition.insert(format!("k{index}"), normalize(expr, &scope)?);
        }
        let mut keys = Document::new();
        let mut sort = Document::new();
        for (index, order) in window.order_by.iter().enumerate() {
            let key = format!("k{index}");
            keys.insert(key.clone(), normalize(&order.expr, &scope)?);
            sort.insert(
                format!("windowSort.{key}"),
                match order.direction {
                    OrderDirection::Asc => 1_i32,
                    OrderDirection::Desc => -1_i32,
                },
            );
        }
        if keys.is_empty() {
            // MongoDB requires a sort for positional operators. An equal
            // key for every row leaves unordered SQL windows unordered.
            keys.insert("k0", Bson::Null);
            sort.insert("windowSort.k0", 1_i32);
        }
        let value = operator(window, &scope)?;
        pipeline.push(doc! { "$set": { "windowSort": keys } });
        let output = format!("window{i}");
        let mut stage = doc! { "sortBy": sort, "output": { output: value } };
        if !partition.is_empty() {
            stage.insert("partitionBy", partition);
        }
        pipeline.push(doc! { "$setWindowFields": stage });
        pipeline.push(doc! { "$unset": "windowSort" });
    }
    Ok(())
}

fn normalize(expr: &Expr, scope: &Scope<'_>) -> Res<Document> {
    Ok(doc! { "$ifNull": [expr_bson(expr, scope)?, Bson::Null] })
}

fn operator(window: &Window, scope: &Scope<'_>) -> Res<Document> {
    let unsupported = || unsupported(Feature::WindowFunctions);
    Ok(match &window.func {
        WindowFunc::RowNumber => doc! { "$documentNumber": {} },
        WindowFunc::Rank if window.order_by.len() <= 1 => doc! { "$rank": {} },
        WindowFunc::DenseRank if window.order_by.len() <= 1 => {
            doc! { "$denseRank": {} }
        }
        WindowFunc::Lag {
            expr,
            offset,
            default,
        }
        | WindowFunc::Lead {
            expr,
            offset,
            default,
        } => {
            let default = match default.as_deref() {
                Some(default @ Expr::Value(_)) => expr_bson(default, scope)?,
                None => Bson::Null,
                _ => return Err(unsupported()),
            };
            let offset = i64::from(*offset);
            let by = if matches!(window.func, WindowFunc::Lag { .. }) {
                -offset
            } else {
                offset
            };
            doc! { "$shift": {
                "output": normalize(expr, scope)?,
                "by": by,
                "default": default,
            } }
        }
        WindowFunc::FirstValue(expr) => doc! {
            "$first": normalize(expr, scope)?,
            "window": { "documents": ["unbounded", "current"] },
        },
        WindowFunc::LastValue(expr) if window.order_by.is_empty() => doc! {
            "$last": normalize(expr, scope)?,
            "window": { "documents": ["unbounded", "unbounded"] },
        },
        _ => return Err(unsupported()),
    })
}

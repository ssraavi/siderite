//! Lower supported ungrouped SQL windows to MongoDB window stages.
//!
//! Aggregates reuse the `$group` accumulators with a `window` frame; a
//! `RANGE` frame (the SQL default once ordered) needs one numeric sort key.

use super::aggregate::named_plan;
use super::expr::expr_bson;
use super::{Res, Scope, invalid, unsupported};
use mongodb::bson::{Bson, Document, doc};
use siderite_orm::{Expr, Feature, OrderDirection, QueryPlan};
use siderite_orm::{FrameBound, FrameUnits, Window, WindowFunc};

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

/// Append the window stages, evaluating window expressions in `scope`:
/// the documents of an ungrouped query, or the groups of a grouped one.
pub(super) fn append(
    pipeline: &mut Vec<Document>,
    windows: &[Window],
    scope: &Scope<'_>,
) -> Res<()> {
    for (i, window) in windows.iter().enumerate() {
        let mut partition = Document::new();
        for (index, expr) in window.partition_by.iter().enumerate() {
            partition.insert(format!("k{index}"), normalize(expr, scope)?);
        }
        let mut keys = Document::new();
        let mut sort = Document::new();
        for (index, order) in window.order_by.iter().enumerate() {
            let key = format!("k{index}");
            keys.insert(key.clone(), normalize(&order.expr, scope)?);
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
        let output = format!("window{i}");
        let (outputs, finish) = outputs(window, &output, scope)?;
        pipeline.push(doc! { "$set": { "windowSort": keys } });
        let mut stage = doc! { "sortBy": sort, "output": outputs.clone() };
        if !partition.is_empty() {
            stage.insert("partitionBy", partition);
        }
        pipeline.push(doc! { "$setWindowFields": stage });
        let mut unset: Vec<String> = vec!["windowSort".into()];
        if let Some(finish) = finish {
            pipeline.push(doc! { "$set": { output.clone(): finish } });
            let helpers = outputs.into_iter().map(|(name, _)| name);
            unset.extend(helpers.filter(|name| *name != output));
        }
        pipeline.push(doc! { "$unset": unset });
    }
    Ok(())
}

fn normalize(expr: &Expr, scope: &Scope<'_>) -> Res<Document> {
    Ok(doc! { "$ifNull": [expr_bson(expr, scope)?, Bson::Null] })
}

/// `$setWindowFields` outputs for `window`, and the expression combining
/// them into `output` when the function needs several accumulators.
type Outputs = (Document, Option<Bson>);

fn outputs(window: &Window, output: &str, scope: &Scope<'_>) -> Res<Outputs> {
    if let Some(error) = window.frame_error() {
        return Err(invalid(error));
    }
    let WindowFunc::Aggregate(agg) = &window.func else {
        return Ok((doc! { output: operator(window, scope)? }, None));
    };
    if agg.distinct {
        return Err(unsupported(Feature::WindowFunctions));
    }
    let plan = named_plan(output, agg, scope)?;
    let bounds = bounds(window)?;
    let mut outputs = Document::new();
    for (name, spec) in plan.accumulators {
        let Bson::Document(mut spec) = spec else {
            return Err(invalid("window accumulator is not a document"));
        };
        spec.insert("window", bounds.clone());
        outputs.insert(name, spec);
    }
    Ok((outputs, Some(plan.finish)))
}

/// The `window` field: the frame, or the SQL default frame.
fn bounds(window: &Window) -> Res<Document> {
    let Some(frame) = window.frame else {
        return match window.order_by.len() {
            // Without ORDER BY the default frame is the whole partition.
            0 => Ok(doc! { "documents": ["unbounded", "unbounded"] }),
            // RANGE UNBOUNDED PRECEDING .. CURRENT ROW: peers included.
            1 => Ok(doc! { "range": ["unbounded", "current"] }),
            _ => Err(unsupported(Feature::WindowFunctions)),
        };
    };
    let pair = Bson::Array(vec![bound(frame.start), bound(frame.end)]);
    Ok(match frame.units {
        FrameUnits::Rows => doc! { "documents": pair },
        FrameUnits::Range if window.order_by.len() == 1 => {
            doc! { "range": pair }
        }
        // `$setWindowFields` ranges compare one sort key only.
        FrameUnits::Range => return Err(unsupported(Feature::WindowFunctions)),
    })
}

fn bound(bound: FrameBound) -> Bson {
    use FrameBound as B;
    match bound {
        B::UnboundedPreceding | B::UnboundedFollowing => "unbounded".into(),
        B::CurrentRow => "current".into(),
        B::Preceding(n) => Bson::Int64(-i64::from(n)),
        B::Following(n) => Bson::Int64(i64::from(n)),
    }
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
        // Every frame without an explicit start begins at the partition
        // start, so the first value needs no peer handling.
        WindowFunc::FirstValue(expr) if window.frame.is_none() => doc! {
            "$first": normalize(expr, scope)?,
            "window": { "documents": ["unbounded", "current"] },
        },
        WindowFunc::FirstValue(expr) => doc! {
            "$first": normalize(expr, scope)?,
            "window": bounds(window)?,
        },
        WindowFunc::LastValue(expr) => doc! {
            "$last": normalize(expr, scope)?,
            "window": bounds(window)?,
        },
        _ => return Err(unsupported()),
    })
}

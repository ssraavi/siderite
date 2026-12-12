//! Pipeline assembly: stages, projection, sorting and pagination.

use super::aggregate::{aggregate_plan, collect_aggregates};
use super::expr::expr_bson;
use super::filter::filter_doc;
use super::{Ctx, GroupScope, Keys, Res, Scope};
use super::{check_name, invalid, unsupported};
use super::{joins, subqueries, windows};
use ::mongodb::bson::{Bson, Document, doc};
use siderite_orm::expr::AggFunc;
use siderite_orm::{DistinctMode, Expr, Feature, OrderDirection};
use siderite_orm::{QueryPlan, SelectExpr, SetOp, Value};

pub(super) struct Built {
    pub(super) collection: String,
    pub(super) pipeline: Vec<Document>,
    pub(super) columns: Vec<String>,
    pub(super) pk: String,
    pub(super) empty_row: Option<Vec<Value>>,
}

fn output_name(select: &SelectExpr, index: usize) -> String {
    match (&select.alias, &select.expr) {
        (Some(alias), _) => alias.to_string(),
        (None, Expr::Column(c)) => c.name.to_string(),
        (None, _) => format!("col{index}"),
    }
}

fn to_i64(n: u64, what: &str) -> Res<i64> {
    i64::try_from(n).map_err(|_| invalid(format!("{what} {n} is too large")))
}

pub(super) fn build(plan: &QueryPlan, keys: &Keys) -> Res<Built> {
    build_with_outer(plan, keys, None)
}

#[allow(clippy::too_many_lines)]
pub(super) fn build_with_outer(
    plan: &QueryPlan,
    keys: &Keys,
    outer: Option<&Ctx<'_>>,
) -> Res<Built> {
    // Rejections in case the caller skipped `check`.
    if plan.lock.is_some() {
        return Err(unsupported(Feature::RowLocking));
    }
    if !plan.compound.is_empty() {
        return compound(plan, keys, outer);
    }

    let mut pipeline: Vec<Document> = Vec::new();
    let (collection, root_pk, ctx_pk) = match &plan.source.subquery {
        Some(inner) => {
            let inner = build_with_outer(inner, keys, outer)?;
            pipeline = inner.pipeline;
            if inner.columns.is_empty() {
                // Expose the key under its column name.
                let pk = inner.pk.as_str();
                pipeline.push(doc! { "$addFields": { pk: "$_id" } });
                pipeline.push(doc! { "$unset": "_id" });
            }
            (inner.collection, inner.pk, None)
        }
        None => {
            check_name(&plan.source.name)?;
            let pk = keys.pk(&plan.source.name).to_owned();
            (plan.source.name.to_string(), pk.clone(), Some(pk))
        }
    };
    let root = Ctx {
        correlation: outer,
        ..Ctx::new(plan.source.reference().as_ref(), ctx_pk.as_deref())
    };
    let distinct_keys = match &plan.distinct {
        DistinctMode::On(keys) => keys.as_slice(),
        _ => &[],
    };
    let result_exprs = plan
        .projection
        .iter()
        .map(|s| &s.expr)
        .chain(plan.having.iter())
        .chain(plan.ordering.iter().map(|o| &o.expr))
        .chain(distinct_keys);
    let grouped = result_exprs.clone().any(Expr::contains_aggregate)
        || !plan.grouping.is_empty()
        || plan.having.is_some();
    let subqueries = subqueries::collect(plan, grouped)?;
    let windows = windows::collect(plan);
    let can_sort = !grouped && subqueries.is_empty() && windows.is_empty();
    let early_sort = if can_sort {
        joined_page_sort(plan, &root)
    } else {
        None
    };
    let sorted_before_joins = early_sort.is_some();
    if let Some(sort) = early_sort {
        pipeline.push(doc! { "$sort": sort });
    }
    let sources = joins::append(&mut pipeline, plan, keys, &root)?;
    let wrapped = !sources.is_empty()
        || !subqueries.is_empty()
        || (!grouped && matches!(plan.distinct, DistinctMode::On(_)));
    if sources.is_empty() && wrapped {
        pipeline.push(doc! { "$replaceWith": { "root": "$$ROOT" } });
    }
    let mut ctx = Ctx {
        wrapped,
        joins: &sources,
        ..root
    };
    for (i, expr) in subqueries.iter().enumerate() {
        ctx.subqueries = &subqueries[..i];
        subqueries::append(&mut pipeline, expr, i, keys, &ctx)?;
    }
    ctx.subqueries = &subqueries;

    if let Some(filter) = &plan.filter {
        let doc = filter_doc(filter, false, &ctx)?;
        if !doc.is_empty() {
            pipeline.push(doc! { "$match": doc });
        }
    }

    // Grouped windows run over the groups, after `$group` and HAVING.
    let ctx = if windows.is_empty() || grouped {
        ctx
    } else {
        if !ctx.wrapped {
            pipeline.push(doc! { "$replaceWith": { "root": "$$ROOT" } });
        }
        let ctx = Ctx {
            wrapped: true,
            ..ctx
        };
        windows::append(&mut pipeline, &windows, &Scope::row(&ctx))?;
        Ctx {
            windows: &windows,
            ..ctx
        }
    };

    let columns: Vec<String> = plan
        .projection
        .iter()
        .enumerate()
        .map(|(i, s)| output_name(s, i))
        .collect();
    let distinct = plan.distinct == DistinctMode::All && !columns.is_empty();
    let mut empty_row = None;

    if grouped {
        if plan.projection.is_empty() {
            let message = "a grouped query needs an explicit projection";
            return Err(invalid(message));
        }
        let mut aggs = Vec::new();
        result_exprs.for_each(|e| collect_aggregates(e, &mut aggs));
        let group = GroupScope {
            keys: plan.grouping.clone(),
            aggs,
            aliases: plan
                .projection
                .iter()
                .zip(&columns)
                .map(|(s, name)| (name.clone(), s.expr.clone()))
                .collect(),
        };
        let row_scope = Scope::row(&ctx);
        let key = if group.keys.is_empty() {
            Bson::Null
        } else {
            let mut key = Document::new();
            for (i, k) in group.keys.iter().enumerate() {
                key.insert(format!("k{i}"), expr_bson(k, &row_scope)?);
            }
            Bson::Document(key)
        };
        let mut group_doc = doc! { "_id": key };
        for (i, agg) in group.aggs.iter().enumerate() {
            for (name, spec) in aggregate_plan(i, agg, &ctx)?.accumulators {
                group_doc.insert(name, spec);
            }
        }

        let only_count_star = group.keys.is_empty()
            && plan.having.is_none()
            && !matches!(plan.distinct, DistinctMode::On(_))
            && group.aggs.len() == 1
            && plan.projection.len() == 1
            && matches!(&plan.projection[0].expr, Expr::Aggregate(a)
                if a.func == AggFunc::Count
                    && a.arg.is_none()
                    && a.filter.is_none()
                    && !a.distinct);
        if only_count_star {
            pipeline.push(doc! { "$count": columns[0].as_str() });
        } else {
            pipeline.push(doc! { "$group": group_doc });
        }

        let windowed = Ctx {
            windows: &windows,
            ..ctx
        };
        let post = Scope {
            ctx: &windowed,
            group: Some(&group),
        };
        if !only_count_star && let Some(having) = &plan.having {
            let filter = expr_bson(having, &post)?;
            pipeline.push(doc! { "$match": { "$expr": filter } });
        }
        if !windows.is_empty() {
            windows::append(&mut pipeline, &windows, &post)?;
        }
        if !only_count_star && matches!(plan.distinct, DistinctMode::On(_)) {
            distinct_on(&mut pipeline, plan, &post)?;
        }
        let mut project = doc! { "_id": 0_i64 };
        for (select, name) in plan.projection.iter().zip(&columns) {
            let value = if only_count_star {
                Bson::String(format!("${name}"))
            } else {
                expr_bson(&select.expr, &post)?
            };
            project.insert(name.clone(), value);
        }
        let mut temps = Vec::new();
        let sort = sort_document(plan, &columns, |i, expr| {
            let name = format!("__sort{i}");
            project.insert(name.clone(), expr_bson(expr, &post)?);
            temps.push(name.clone());
            Ok(name)
        })?;
        if !only_count_star {
            pipeline.push(doc! { "$project": project });
        }
        if group.keys.is_empty()
            && plan.having.is_none()
            && plan.offset.unwrap_or(0) == 0
            && plan.limit != Some(0)
        {
            empty_row = Some(
                plan.projection
                    .iter()
                    .map(|s| match &s.expr {
                        Expr::Aggregate(a) if a.func == AggFunc::Count => Value::Int(0),
                        _ => Value::Null,
                    })
                    .collect(),
            );
        }
        finish_pipeline(&mut pipeline, plan, distinct, &columns, sort, &temps)?;
    } else if distinct {
        // DISTINCT: de-duplicate the projected rows, then order them.
        let scope = Scope::row(&ctx);
        let project = projection_doc(plan, &columns, &scope)?;
        pipeline.push(doc! { "$project": project });
        let sort = sort_document(plan, &columns, |_, _| {
            Err(invalid(
                "with DISTINCT, ORDER BY must use projected expressions",
            ))
        })?;
        finish_pipeline(&mut pipeline, plan, true, &columns, sort, &[])?;
    } else {
        let scope = Scope::row(&ctx);
        if matches!(plan.distinct, DistinctMode::On(_)) {
            distinct_on(&mut pipeline, plan, &scope)?;
        }
        let mut temps = Vec::new();
        let mut add_fields = Document::new();
        let sort = if sorted_before_joins {
            None
        } else {
            sort_document_source(plan, &scope, &mut add_fields, &mut temps)?
        };
        if !add_fields.is_empty() {
            pipeline.push(doc! { "$addFields": add_fields });
        }
        if let Some(sort) = sort {
            pipeline.push(doc! { "$sort": sort });
        }
        if let Some(n) = plan.offset
            && n > 0
        {
            pipeline.push(doc! { "$skip": to_i64(n, "offset")? });
        }
        limit(&mut pipeline, plan.limit)?;
        if columns.is_empty() {
            if ctx.wrapped {
                pipeline.push(doc! { "$replaceWith": "$root" });
            } else if !temps.is_empty() {
                pipeline.push(doc! { "$unset": temps });
            }
        } else {
            let project = projection_doc(plan, &columns, &scope)?;
            pipeline.push(doc! { "$project": project });
        }
    }

    Ok(Built {
        collection,
        pipeline,
        columns,
        pk: root_pk,
        empty_row,
    })
}

fn compound(plan: &QueryPlan, keys: &Keys, outer: Option<&Ctx<'_>>) -> Res<Built> {
    if plan.projection.is_empty() {
        return Err(invalid(
            "MongoDB set operations require explicit projections",
        ));
    }
    let mut left = plan.clone();
    left.compound.clear();
    if !matches!(left.distinct, DistinctMode::On(_)) {
        left.ordering.clear();
    }
    left.offset = None;
    left.limit = None;
    let mut result = build_with_outer(&left, keys, outer)?;
    if result.empty_row.is_some() {
        return Err(unsupported(Feature::SetOperations));
    }
    for member in &plan.compound {
        let right = build_with_outer(&member.plan, keys, outer)?;
        let same_width = right.columns.len() == result.columns.len();
        if !same_width || right.empty_row.is_some() {
            return Err(invalid(
                "MongoDB set members need matching explicit projections \
                    without ungrouped aggregates",
            ));
        }
        let distinct = member.op != SetOp::UnionAll;
        if distinct {
            result
                .pipeline
                .push(set_member(&result.columns, &result.columns, false));
        }
        let mut right_pipeline = right.pipeline;
        let row = set_member(&right.columns, &result.columns, distinct);
        right_pipeline.push(row);
        if !distinct {
            right_pipeline.push(doc! { "$replaceWith": "$row" });
        }
        result.pipeline.push(doc! { "$unionWith": {
            "coll": right.collection,
            "pipeline": right_pipeline,
        } });
        if distinct {
            result.pipeline.push(doc! { "$group": {
                "_id": "$row",
                "left": { "$min": "$right" },
                "right": { "$max": "$right" },
            } });
            match member.op {
                SetOp::Intersect => result
                    .pipeline
                    .push(doc! { "$match": { "left": false, "right": true } }),
                SetOp::Except => {
                    let reject_right = doc! { "$match": { "right": false } };
                    result.pipeline.push(reject_right);
                }
                SetOp::Union | SetOp::UnionAll => {}
            }
            result.pipeline.push(doc! { "$replaceWith": "$_id" });
        }
    }
    let sort = sort_document(plan, &result.columns, |_, expr| {
        if let Expr::Column(requested) = expr
            && requested.source.is_some()
            && let Some(index) = plan
                .projection
                .iter()
                .position(|item| projected_column_matches(plan, &item.expr, requested))
        {
            return Ok(result.columns[index].clone());
        }
        Err(invalid(
            "ORDER BY on a MongoDB set operation must reference its output",
        ))
    })?;
    finish_pipeline(
        &mut result.pipeline,
        plan,
        false,
        &result.columns,
        sort,
        &[],
    )?;
    Ok(result)
}

/// Follow column projections through derived tables so the original source
/// can qualify a set output even when the left member was wrapped.
fn projected_column_matches(
    plan: &QueryPlan,
    projected: &Expr,
    requested: &siderite_orm::expr::Column,
) -> bool {
    let Expr::Column(column) = projected else {
        return false;
    };
    let root = plan.source.reference();
    let source = column.source.as_ref().unwrap_or(root);
    let same_name = column.name == requested.name;
    if requested.source.as_ref() == Some(source) && same_name {
        return true;
    }
    if source != root {
        return false;
    }
    plan.source.subquery.as_deref().is_some_and(|inner| {
        inner.projection.iter().enumerate().any(|(i, select)| {
            output_name(select, i) == column.name.as_ref()
                && projected_column_matches(inner, &select.expr, requested)
        })
    })
}

fn set_member(columns: &[String], output: &[String], right: bool) -> Document {
    let row: Document = columns
        .iter()
        .zip(output)
        .map(|(column, output)| {
            (
                output.clone(),
                Bson::from(doc! {
                    "$ifNull": [format!("${column}"), Bson::Null]
                }),
            )
        })
        .collect();
    doc! { "$replaceWith": { "row": row, "right": { "$literal": right } } }
}

/// Keep the first row per key according to the query ordering. The caller
/// sorts the chosen rows again because grouping does not preserve order.
fn distinct_on(pipeline: &mut Vec<Document>, plan: &QueryPlan, scope: &Scope<'_>) -> Res<()> {
    let DistinctMode::On(expressions) = &plan.distinct else {
        return Ok(());
    };
    if expressions.is_empty() {
        return Err(invalid("DISTINCT ON needs a key"));
    }
    let mut key = Document::new();
    for (i, expr) in expressions.iter().enumerate() {
        key.insert(
            format!("k{i}"),
            doc! { "$ifNull": [expr_bson(expr, scope)?, Bson::Null] },
        );
    }
    let mut sort = Document::new();
    let mut values = Document::new();
    for (i, order) in plan.ordering.iter().enumerate() {
        let field = format!("s{i}");
        let direction = match order.direction {
            OrderDirection::Asc => 1,
            OrderDirection::Desc => -1,
        };
        values.insert(
            field.clone(),
            expr_bson(order_expression(plan, &order.expr, scope), scope)?,
        );
        sort.insert(format!("sort.{field}"), direction);
    }
    pipeline.push(doc! {
        "$replaceWith": { "row": "$$ROOT", "key": key, "sort": values },
    });
    if !sort.is_empty() {
        pipeline.push(doc! { "$sort": sort });
    }
    pipeline.push(doc! {
        "$group": { "_id": "$key", "row": { "$first": "$row" } },
    });
    pipeline.push(doc! { "$replaceWith": "$row" });
    Ok(())
}

fn limit(pipeline: &mut Vec<Document>, limit: Option<u64>) -> Res<()> {
    match limit {
        Some(0) => pipeline.push(doc! { "$match": { "$expr": false } }),
        Some(n) => pipeline.push(doc! { "$limit": to_i64(n, "limit")? }),
        None => {}
    }
    Ok(())
}

fn projection_doc(plan: &QueryPlan, columns: &[String], scope: &Scope<'_>) -> Res<Document> {
    let mut project = doc! { "_id": 0_i64 };
    for (select, name) in plan.projection.iter().zip(columns) {
        check_name(name)?;
        project.insert(name.clone(), expr_bson(&select.expr, scope)?);
    }
    Ok(project)
}

/// Match a simple ORDER BY alias to its projection on source documents.
fn order_expression<'a>(plan: &'a QueryPlan, expr: &'a Expr, scope: &Scope<'_>) -> &'a Expr {
    if scope.group.is_none()
        && let Expr::Column(column) = expr
        && column.source.is_none()
        && let Some(select) = plan
            .projection
            .iter()
            .find(|select| select.alias.as_ref() == Some(&column.name))
    {
        return &select.expr;
    }
    expr
}

/// A limited join can read the base collection in _id index order.
/// Skip and limit still run after the join and row filters.
fn joined_page_sort(plan: &QueryPlan, root: &Ctx<'_>) -> Option<Document> {
    if plan.joins.is_empty()
        || plan.source.subquery.is_some()
        || !plan.limit.is_some_and(|limit| limit > 0)
        || plan.distinct != DistinctMode::None
    {
        return None;
    }
    let [order] = plan.ordering.as_slice() else {
        return None;
    };
    let scope = Scope::row(root);
    let expr = order_expression(plan, &order.expr, &scope);
    let Expr::Column(column) = expr else {
        return None;
    };
    if root.field(column).ok().as_deref() != Some("_id") {
        return None;
    }
    Some(doc! { "_id": sort_direction(order.direction) })
}

fn sort_direction(direction: OrderDirection) -> i32 {
    match direction {
        OrderDirection::Asc => 1,
        OrderDirection::Desc => -1,
    }
}

/// Sort keys evaluated on source documents (ungrouped, non-distinct).
fn sort_document_source(
    plan: &QueryPlan,
    scope: &Scope<'_>,
    add_fields: &mut Document,
    temps: &mut Vec<String>,
) -> Res<Option<Document>> {
    if plan.ordering.is_empty() {
        return Ok(None);
    }
    let mut sort = Document::new();
    for (i, order) in plan.ordering.iter().enumerate() {
        let direction = sort_direction(order.direction);
        let name = match order_expression(plan, &order.expr, scope) {
            Expr::Column(c) => scope.ctx.field(c)?,
            other => {
                let name = format!("__sort{i}");
                add_fields.insert(name.clone(), expr_bson(other, scope)?);
                temps.push(name.clone());
                name
            }
        };
        sort.insert(name, direction);
    }
    Ok(Some(sort))
}

/// Sort keys over projected output (grouped or distinct): an ordering that
/// equals a projected expression or names an output column uses that
/// output; anything else is handed to `extra`.
fn sort_document(
    plan: &QueryPlan,
    columns: &[String],
    mut extra: impl FnMut(usize, &Expr) -> Res<String>,
) -> Res<Option<Document>> {
    if plan.ordering.is_empty() {
        return Ok(None);
    }
    let mut sort = Document::new();
    for (i, order) in plan.ordering.iter().enumerate() {
        let direction = match order.direction {
            OrderDirection::Asc => 1_i32,
            OrderDirection::Desc => -1_i32,
        };
        let by_expr = plan
            .projection
            .iter()
            .position(|s| s.expr == order.expr)
            .map(|p| columns[p].clone());
        let by_name = match &order.expr {
            Expr::Column(c) if c.source.is_none() => columns
                .iter()
                .find(|name| **name == c.name.as_ref())
                .cloned(),
            _ => None,
        };
        let name = match by_expr.or(by_name) {
            Some(name) => name,
            None => extra(i, &order.expr)?,
        };
        sort.insert(name, direction);
    }
    Ok(Some(sort))
}

fn finish_pipeline(
    pipeline: &mut Vec<Document>,
    plan: &QueryPlan,
    distinct: bool,
    columns: &[String],
    sort: Option<Document>,
    temps: &[String],
) -> Res<()> {
    if distinct {
        let mut key = Document::new();
        for name in columns {
            key.insert(name.clone(), format!("${name}"));
        }
        pipeline.push(doc! { "$group": { "_id": key } });
        pipeline.push(doc! { "$replaceRoot": { "newRoot": "$_id" } });
    }
    if let Some(sort) = sort {
        pipeline.push(doc! { "$sort": sort });
    }
    if let Some(n) = plan.offset
        && n > 0
    {
        pipeline.push(doc! { "$skip": to_i64(n, "offset")? });
    }
    limit(pipeline, plan.limit)?;
    if !temps.is_empty() {
        pipeline.push(doc! { "$unset": temps.to_vec() });
    }
    Ok(())
}

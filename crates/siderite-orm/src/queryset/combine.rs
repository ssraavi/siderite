//! Set operations: `union`, `union_all`, `intersection`, `difference`.

use super::{QuerySet, model_projection};
use crate::BackendKind;
use crate::error::QueryError;
use crate::expr::Expr;
use crate::model::Model;
use crate::plan::{Compound, DistinctMode, QueryPlan, SelectExpr, SetOp};

impl<M: Model> QuerySet<M> {
    /// Rows in either queryset, duplicates removed (`UNION`).
    ///
    /// Both querysets must project the same columns (same names, same
    /// order). Order and limit the *combined* result by calling `order_by` /
    /// `limit` on the returned queryset. On MongoDB, a `distinct_on` member
    /// keeps the ordering that selects its rows. Final `order_by` terms
    /// must name output columns.
    ///
    /// # Errors
    /// [`QueryError::InvalidPlan`] if the projections differ or the querysets
    /// are bound to different databases (see
    /// [`Db::same_database`](crate::Db::same_database)).
    pub fn union(self, other: QuerySet<M>) -> Result<Self, QueryError> {
        self.combine(SetOp::Union, other)
    }

    /// Rows in either queryset, keeping duplicates (`UNION ALL`).
    ///
    /// # Errors
    /// As [`union`](Self::union).
    pub fn union_all(self, other: QuerySet<M>) -> Result<Self, QueryError> {
        self.combine(SetOp::UnionAll, other)
    }

    /// Rows in both querysets (`INTERSECT`).
    ///
    /// # Errors
    /// As [`union`](Self::union).
    pub fn intersection(self, other: QuerySet<M>) -> Result<Self, QueryError> {
        self.combine(SetOp::Intersect, other)
    }

    /// Rows of this queryset that are not in `other` (`EXCEPT`).
    ///
    /// # Errors
    /// As [`union`](Self::union).
    pub fn difference(self, other: QuerySet<M>) -> Result<Self, QueryError> {
        self.combine(SetOp::Except, other)
    }

    fn combine(self, op: SetOp, other: QuerySet<M>) -> Result<Self, QueryError> {
        self.ready()?;
        other.ready()?;
        if !self.db.same_database(&other.db) {
            return Err(QueryError::InvalidPlan(
                "querysets bound to different databases cannot be \
                    combined"
                    .into(),
            ));
        }
        let (mut base, mut member) = (self.materialize_empty(), other.materialize_empty());
        if shape::<M>(&base.plan) != shape::<M>(&member.plan) {
            return Err(QueryError::InvalidPlan(
                "set operation members must project the same columns".into(),
            ));
        }
        if base.db.capabilities().kind == BackendKind::MongoDb {
            for plan in [&mut base.plan, &mut member.plan] {
                if plan.projection.is_empty() {
                    plan.projection = model_projection::<M>();
                }
            }
            if matches!(base.plan.distinct, DistinctMode::On(_)) {
                for (name, expr) in &mut base.annotations {
                    if base
                        .plan
                        .projection
                        .iter()
                        .any(|select| select.alias.as_ref() == Some(name))
                    {
                        *expr = Expr::col(name.clone());
                    }
                }
                base.plan = distinct_member(base.plan);
                base.default_ordering = false;
            }
            if !matches!(member.plan.distinct, DistinctMode::On(_)) {
                member.plan.ordering.clear();
            }
        } else {
            member.plan.ordering.clear();
        }
        base.plan.compound.push(Compound {
            op,
            plan: member.plan,
        });
        Ok(base)
    }

    /// Replace the `none()` flag by an always-false filter, so the queryset
    /// can take part in a set operation.
    fn materialize_empty(mut self) -> Self {
        if self.empty {
            self.empty = false;
            self.plan.filter = Some(Expr::Or(Vec::new()));
        }
        self
    }
}

/// Keep the member's selection order separate from the combined result's
/// order.
fn distinct_member(mut inner: QueryPlan) -> QueryPlan {
    let limit = inner.limit.take();
    let offset = inner.offset.take();
    let projection = inner
        .projection
        .iter()
        .enumerate()
        .map(|(i, select)| {
            let name = select.alias.clone().unwrap_or_else(|| match &select.expr {
                Expr::Column(column) => column.name.clone(),
                _ => format!("col{i}").into(),
            });
            SelectExpr::new(Expr::col(name), None)
        })
        .collect();
    let mut plan = QueryPlan::from_subquery(inner, "distinct_member");
    plan.projection = projection;
    plan.limit = limit;
    plan.offset = offset;
    plan
}

/// Output column names of `plan`.
fn shape<M: Model>(plan: &QueryPlan) -> Vec<String> {
    if plan.projection.is_empty() {
        return M::META.fields.iter().map(|f| f.column.to_owned()).collect();
    }
    plan.projection
        .iter()
        .map(|s| match (&s.alias, &s.expr) {
            (Some(alias), _) => alias.to_string(),
            (None, Expr::Column(column)) => column.name.to_string(),
            (None, _) => String::new(),
        })
        .collect()
}

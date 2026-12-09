//! Loading related objects: [`Relation`] descriptors and `select_related`
//! (one query with joins). `prefetch_related` lives in
//! [`prefetch`](super::prefetch).
//!
//! A [`Relation`] names a foreign key *and* how to reach its slot in the
//! model struct, because generic code cannot otherwise get at
//! `book.author`:
//!
//! ```ignore
//! let relation = Relation::new(Book::author, |book| &mut book.author);
//! let books = Book::objects(&db).select_related(relation).all().await?;
//! books[0].author.cached(); // Some(&Author)
//! ```
//!
//! Chain relations with [`Relation::then`] for multi-hop `select_related`
//! (`author` then `author.team`).

use super::QuerySet;
use super::prefetch::{Fetch, fetch_targets};
use crate::backend::Row;
use crate::error::QueryError;
use crate::expr::{Expr, Field, FkSlot, Ident, RelHop, RelatedColumn, path_alias_of, pk_column};
use crate::model::{FieldMeta, Model};
use crate::plan::SelectExpr;
use crate::types::DbType;
use crate::value::Value;
use std::any::Any;
use std::marker::PhantomData;
use std::sync::Arc;

type Loaded = Box<dyn Any + Send + Sync>;
type Load = fn(&Row, &str) -> Result<Loaded, QueryError>;
type Attach = Arc<dyn Fn(&mut dyn Any, Arc<dyn Any + Send + Sync>) + Send + Sync>;
/// The foreign-key value of a parent object, if set.
pub(super) type Key = Arc<dyn Fn(&mut dyn Any) -> Option<Value> + Send + Sync>;

fn load<T: Model>(row: &Row, prefix: &str) -> Result<Loaded, QueryError> {
    Ok(Box::new(T::from_row(row, prefix)?))
}

/// One foreign-key hop with the type-erased operations to load and attach it.
#[derive(Clone)]
pub(super) struct Step {
    pub(super) hop: RelHop,
    /// Columns of the target model (projected by `select_related`).
    fields: &'static [FieldMeta],
    load: Load,
    pub(super) attach: Attach,
    /// Reads the foreign key of a parent (`prefetch_related`).
    pub(super) key: Key,
    /// Loads targets by primary key (`prefetch_related`).
    pub(super) fetch: Fetch,
}

/// A foreign key of model `M` pointing at `T`, together with access to its
/// slot in `M`, so loaders can store the related object in the struct:
///
/// ```ignore
/// let relation = Relation::new(Book::author, |book| &mut book.author);
/// let books = Book::objects(&db).select_related(relation).all().await?;
/// books[0].author.cached(); // Some(&Author)
/// ```
///
/// Chain relations with [`then`](Self::then) for multi-hop `select_related`.
pub struct Relation<M, T> {
    pub(super) steps: Vec<Step>,
    _marker: PhantomData<fn() -> (M, T)>,
}

impl<M, T> Clone for Relation<M, T> {
    fn clone(&self) -> Self {
        Self {
            steps: self.steps.clone(),
            _marker: PhantomData,
        }
    }
}

impl<M: Model, T: Model> Relation<M, T> {
    /// Relation through `field`; `slot` returns the struct field holding it:
    /// `Relation::new(Book::author, |b| &mut b.author)`. Works for
    /// `ForeignKey<T>` and `Option<ForeignKey<T>>` slots.
    pub fn new<S: FkSlot<T> + 'static>(field: Field<M, S>, slot: fn(&mut M) -> &mut S) -> Self {
        let attach: Attach = Arc::new(move |parent, child| {
            let parent = parent.downcast_mut::<M>();
            if let (Some(parent), Ok(child)) = (parent, child.downcast::<T>())
                && let Some(fk) = slot(parent).fk()
            {
                fk.set_cached(child);
            }
        });
        let key: Key = Arc::new(move |parent| {
            let fk = slot(parent.downcast_mut::<M>()?).fk()?;
            Some(fk.id().to_value())
        });
        Self {
            steps: vec![Step {
                hop: RelHop {
                    fk_column: field.name().into(),
                    table: T::META.table.into(),
                    pk_column: pk_column::<T>(),
                    nullable: S::NULLABLE,
                },
                fields: T::META.fields,
                load: load::<T>,
                attach,
                key,
                fetch: fetch_targets::<T>,
            }],
            _marker: PhantomData,
        }
    }

    /// Continue through a relation of `T`: `author.then(team)` reaches
    /// `book.author.team`.
    pub fn then<U: Model>(mut self, next: Relation<T, U>) -> Relation<M, U> {
        self.steps.extend(next.steps);
        Relation {
            steps: self.steps,
            _marker: PhantomData,
        }
    }
}

/// A node of the `select_related` tree: one joined model and what hangs off it.
#[derive(Clone)]
pub(super) struct RelNode {
    step: Step,
    alias: String,
    children: Vec<RelNode>,
}

impl RelNode {
    /// Decode this node's object from `row` (with its own children attached),
    /// or `None` when a `LEFT JOIN` found no row.
    fn decode(&self, row: &Row) -> Result<Option<Loaded>, QueryError> {
        let prefix = format!("{}__", self.alias);
        let key = format!("{prefix}{}", self.step.hop.pk_column);
        if row.get(&key).is_none_or(Value::is_null) {
            return Ok(None);
        }
        let mut object = (self.step.load)(row, &prefix)?;
        attach_all(&mut *object, &self.children, row)?;
        Ok(Some(object))
    }
}

/// Decode every node under `parent` and store the results in its slots.
pub(super) fn attach_all(
    parent: &mut dyn Any,
    nodes: &[RelNode],
    row: &Row,
) -> Result<(), QueryError> {
    for node in nodes {
        if let Some(object) = node.decode(row)? {
            (node.step.attach)(parent, Arc::from(object));
        }
    }
    Ok(())
}

/// Insert `steps` into the tree, sharing nodes with earlier paths.
fn insert_path(nodes: &mut Vec<RelNode>, steps: &[Step], path: &mut Vec<RelHop>) {
    let Some((step, rest)) = steps.split_first() else {
        return;
    };
    path.push(step.hop.clone());
    let position = match nodes.iter().position(|n| n.step.hop == step.hop) {
        Some(position) => position,
        None => {
            nodes.push(RelNode {
                step: step.clone(),
                alias: path_alias_of(path),
                children: Vec::new(),
            });
            nodes.len() - 1
        }
    };
    insert_path(&mut nodes[position].children, rest, path);
    path.pop();
}

/// Projection of every column of the joined models in `nodes`, named
/// `alias__column`, with the path each column is reached through.
fn related_projection(nodes: &[RelNode], path: &mut Vec<RelHop>, out: &mut Vec<SelectExpr>) {
    for node in nodes {
        path.push(node.step.hop.clone());
        for field in node.step.fields {
            let column = RelatedColumn {
                path: path.clone(),
                column: field.column.into(),
            };
            let alias: Ident = column.output_name().into();
            out.push(SelectExpr::new(Expr::Related(column), Some(alias)));
        }
        related_projection(&node.children, path, out);
        path.pop();
    }
}

impl<M: Model> QuerySet<M> {
    /// Load `relation`'s target in the same query (`INNER JOIN` for a
    /// non-null foreign key, `LEFT JOIN` otherwise), so
    /// `ForeignKey::cached()` is filled without further queries. Repeated
    /// calls share joins of a common path (`author`, then `author` → `team`).
    #[must_use]
    pub fn select_related<T: Model>(mut self, relation: Relation<M, T>) -> Self {
        let mut earlier = Vec::new();
        related_projection(&self.related, &mut Vec::new(), &mut earlier);
        insert_path(&mut self.related, &relation.steps, &mut Vec::new());
        let mut columns = Vec::new();
        related_projection(&self.related, &mut Vec::new(), &mut columns);
        self.with_plan(|mut plan| {
            // Drop the columns of earlier calls; they are re-added below.
            plan.projection
                .retain(|s| !earlier.iter().any(|e| e.alias == s.alias));
            if plan.projection.is_empty() {
                plan.projection = super::model_projection::<M>();
            }
            plan.projection.extend(columns);
            plan
        })
    }
}

//! `prefetch_related`: load related objects with one extra query per
//! relation and batch, instead of one query per row.
//!
//! * Forward foreign keys ([`Prefetch::new`]) fill `ForeignKey::cached()`,
//!   through any number of hops (`author.then(team)`).
//! * Reverse foreign keys ([`Prefetch::reverse`]) and many-to-many
//!   relations ([`Prefetch::many_to_many`],
//!   [`Prefetch::many_to_many_reverse`]) fill a
//!   [`RelatedSet`] field of the parent.
//! * [`Prefetch::then`] prefetches from the loaded targets in turn, so a
//!   tree of relations costs one query per edge and batch.
//!
//! Batches follow the target backend's bind budget
//! (`BackendCapabilities::max_params` minus the binds the target queryset
//! already uses).

use super::QuerySet;
use super::related::{Relation, Step};
use crate::db::Db;
use crate::error::{OrmError, QueryError};
use crate::expr::{Expr, Ident, pk_column};
use crate::model::{ManyToManyMeta, Model};
use crate::persist::value_key;
use crate::plan::QueryPlan;
use crate::related_set::RelatedSet;
use crate::types::DbType;
use crate::value::Value;
use async_trait::async_trait;
use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

type Erased = Box<dyn Any + Send + Sync>;
type Shared = Arc<dyn Any + Send + Sync>;
type AnyRef<'a> = &'a (dyn Any + Send + Sync);
type AnyMut<'a> = &'a mut (dyn Any + Send + Sync);
type Done<T> = Result<T, OrmError>;
type Boxed<'a, T> = Pin<Box<dyn Future<Output = Done<T>> + Send + 'a>>;
/// Loaded targets with their primary-key [`value_key`]s.
type Targets = Vec<(String, Erased)>;
/// Loads targets by primary key, through the given `QuerySet<T>` (erased)
/// or `T::objects`.
pub(super) type Fetch = for<'a> fn(&'a Db, Base<'a>, Keys) -> Load<'a>;
type Base<'a> = Option<AnyRef<'a>>;
type Load<'a> = Boxed<'a, Targets>;
type Keys = Vec<Value>;
/// The [`RelatedSet`] field of a parent.
type Slot<M, T> = fn(&mut M) -> &mut RelatedSet<T>;

/// What a [`Prefetch`] loads.
enum Kind<M: Model, T: Model> {
    /// Foreign keys of `M`, possibly through several hops, ending at `T`.
    Forward(Relation<M, T>),
    /// Children `T` whose foreign key (single hop) points at `M`.
    Reverse(Relation<T, M>, Slot<M, T>),
    /// A many-to-many relation named `name`, declared on `M` (forward) or
    /// on `T` (reverse).
    ManyToMany {
        name: &'static str,
        reverse: bool,
        slot: Slot<M, T>,
    },
}

/// `prefetch_related` request: a relation and, optionally, the queryset
/// used to load the targets (to filter them, order them or use another
/// handle) and the prefetches to run on them.
pub struct Prefetch<M: Model, T: Model> {
    kind: Kind<M, T>,
    queryset: Option<QuerySet<T>>,
    nested: Vec<Arc<dyn Prefetcher<T>>>,
}

impl<M: Model, T: Model> Prefetch<M, T> {
    fn of(kind: Kind<M, T>) -> Self {
        Self {
            kind,
            queryset: None,
            nested: Vec::new(),
        }
    }

    /// Prefetch the forward foreign key(s) of `relation`; chained relations
    /// (`a.then(b)`) cost one query per hop.
    pub fn new(relation: Relation<M, T>) -> Self {
        Self::of(Kind::Forward(relation))
    }

    /// Prefetch the `T` objects whose foreign key `relation` (a single hop
    /// of `T` pointing at `M`) refers to each parent, into `slot`:
    /// `Prefetch::reverse(Book::author_relation(), |a| &mut a.books)`.
    pub fn reverse(relation: Relation<T, M>, slot: Slot<M, T>) -> Self {
        Self::of(Kind::Reverse(relation, slot))
    }

    /// Prefetch the many-to-many relation `name` declared on `M`
    /// (`#[model(many_to_many(tags(Tag)))]`) into `slot`.
    pub fn many_to_many(name: &'static str, slot: Slot<M, T>) -> Self {
        let reverse = false;
        Self::of(Kind::ManyToMany {
            name,
            reverse,
            slot,
        })
    }

    /// Prefetch the many-to-many relation `name` declared on `T`, seen
    /// from its target `M` (`tag.posts`), into `slot`.
    pub fn many_to_many_reverse(name: &'static str, slot: Slot<M, T>) -> Self {
        let reverse = true;
        Self::of(Kind::ManyToMany {
            name,
            reverse,
            slot,
        })
    }

    /// Load targets through `queryset`. Its filters apply; targets it does
    /// not return stay unloaded. Its database capabilities and compiled
    /// existing bind count govern prefetch batching. SQL backends must
    /// implement Backend::read_parameter_count.
    #[must_use]
    pub fn queryset(mut self, queryset: QuerySet<T>) -> Self {
        self.queryset = Some(queryset);
        self
    }

    /// Prefetch `next` from the loaded targets: one more query per batch,
    /// whatever the number of targets.
    #[must_use]
    pub fn then<U: Model>(mut self, next: impl Into<Prefetch<T, U>>) -> Self {
        self.nested.push(Arc::new(next.into()));
        self
    }

    /// Why this prefetch cannot run, if it cannot.
    pub(super) fn problem(&self) -> Option<&'static str> {
        match &self.kind {
            Kind::Forward(relation) if relation.steps.is_empty() => {
                Some("prefetch_related needs a relation")
            }
            Kind::Reverse(relation, _) if relation.steps.len() != 1 => {
                Some("a reverse prefetch needs a single-hop relation")
            }
            Kind::ManyToMany { .. } if self.meta().is_none() => {
                Some("unknown many-to-many relation")
            }
            _ => None,
        }
    }

    /// Metadata of a many-to-many relation.
    fn meta(&self) -> Option<&'static ManyToManyMeta> {
        let Kind::ManyToMany { name, reverse, .. } = &self.kind else {
            return None;
        };
        let owner = if *reverse { T::META } else { M::META };
        owner.many_to_many.iter().find(|m| m.name == *name)
    }

    /// The queryset loading targets, with the nested prefetches.
    fn target_base(&self, db: &Db) -> QuerySet<T> {
        let mut base = self.queryset.clone().unwrap_or_else(|| T::objects(db));
        base.prefetches.extend(self.nested.iter().cloned());
        base
    }

    /// Fill `slot` of every model with its group (empty when none).
    fn assign(
        models: &mut [M],
        keys: &[Option<String>],
        groups: &HashMap<String, Vec<Arc<T>>>,
        slot: Slot<M, T>,
    ) {
        for (model, key) in models.iter_mut().zip(keys) {
            let group = key.as_ref().and_then(|key| groups.get(key));
            slot(model).set(group.cloned().unwrap_or_default());
        }
    }

    async fn reverse_fk(
        &self,
        db: &Db,
        models: &mut [M],
        step: &Step,
        slot: Slot<M, T>,
    ) -> Result<(), OrmError> {
        let (keys, wanted) = parent_keys(models.iter().map(own_key));
        let column = step.hop.fk_column.clone();
        let children = load_in(self.target_base(db), column, &wanted).await?;
        let mut groups: HashMap<String, Vec<Arc<T>>> = HashMap::new();
        for mut child in children {
            let key = (step.key)(&mut child).filter(|v| !v.is_null());
            if let Some(key) = key {
                let group = groups.entry(value_key(&key)).or_default();
                group.push(Arc::new(child));
            }
        }
        Self::assign(models, &keys, &groups, slot);
        Ok(())
    }

    async fn many_to_many_sets(
        &self,
        db: &Db,
        models: &mut [M],
        slot: Slot<M, T>,
    ) -> Result<(), OrmError> {
        let Some(meta) = self.meta() else {
            let problem = "unknown many-to-many relation";
            return Err(QueryError::InvalidPlan(problem.into()).into());
        };
        let (keys, wanted) = parent_keys(models.iter().map(own_key));
        let reverse = self.is_reverse();
        let links = Links::load::<M, T>(db, meta, reverse, &wanted).await?;
        let column = pk_column::<T>();
        let base = self.target_base(db);
        let targets = load_in(base, column, &links.targets).await?;
        let mut groups: HashMap<String, Vec<Arc<T>>> = HashMap::new();
        for target in targets {
            let owners = links.owners.get(&value_key(&target.pk().to_value()));
            let target = Arc::new(target);
            for owner in owners.into_iter().flatten() {
                let group = groups.entry(owner.clone()).or_default();
                group.push(Arc::clone(&target));
            }
        }
        Self::assign(models, &keys, &groups, slot);
        Ok(())
    }

    fn is_reverse(&self) -> bool {
        matches!(self.kind, Kind::ManyToMany { reverse: true, .. })
    }
}

impl<M: Model, T: Model> From<Relation<M, T>> for Prefetch<M, T> {
    fn from(relation: Relation<M, T>) -> Self {
        Self::new(relation)
    }
}

/// Rows of a many-to-many join table for a batch of owners.
struct Links {
    /// Target keys, without duplicates, in first-seen order.
    targets: Vec<Value>,
    /// Owner [`value_key`]s of each target [`value_key`].
    owners: HashMap<String, Vec<String>>,
}

impl Links {
    /// Read the links of `owners`; owners are `M`, targets `T`.
    async fn load<M: Model, T: Model>(
        db: &Db,
        meta: &ManyToManyMeta,
        reverse: bool,
        owners: &[Value],
    ) -> Result<Self, OrmError> {
        let (owner, other) = if reverse {
            (meta.target_column, meta.source_column)
        } else {
            (meta.source_column, meta.target_column)
        };
        let mut links = Self {
            targets: Vec::new(),
            owners: HashMap::new(),
        };
        let per_query = db.capabilities().max_params.max(1);
        for batch in owners.chunks(per_query) {
            let plan = QueryPlan::from_table(meta.through_table)
                .select(Expr::col(owner), None)
                .select(Expr::col(other), None)
                .filter(Expr::col(owner).is_in(batch.iter().cloned()));
            for row in db.fetch(&plan).await?.rows {
                // Normalise through the key types: storage forms differ.
                let source = row.decode_at::<M::Pk>(0)?.to_value();
                let target = row.decode_at::<T::Pk>(1)?.to_value();
                let key = value_key(&target);
                if !links.owners.contains_key(&key) {
                    links.targets.push(target);
                }
                links
                    .owners
                    .entry(key)
                    .or_default()
                    .push(value_key(&source));
            }
        }
        Ok(links)
    }
}

/// The primary key of `model`.
fn own_key<M: Model>(model: &M) -> Option<Value> {
    Some(model.pk().to_value())
}

/// Each parent's [`value_key`], if it has a key.
type Parents = Vec<Option<String>>;

/// [`value_key`] of each parent's key, and the distinct non-null keys.
fn parent_keys(keys: impl Iterator<Item = Option<Value>>) -> (Parents, Keys) {
    let mut seen = HashSet::new();
    let mut wanted = Vec::new();
    let keys = keys
        .map(|value| {
            let value = value.filter(|v| !v.is_null())?;
            let key = value_key(&value);
            if seen.insert(key.clone()) {
                wanted.push(value);
            }
            Some(key)
        })
        .collect();
    (keys, wanted)
}

/// Run `base` filtered by `column IN wanted`, in batches that fit the bind
/// budget of `base`'s backend.
async fn load_in<T: Model>(
    base: QuerySet<T>,
    column: Ident,
    wanted: &[Value],
) -> Result<Vec<T>, OrmError> {
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    base.ready()?;
    if base.empty {
        return Ok(Vec::new());
    }
    let chunk = batch_size(&base, wanted.len())?;
    let mut loaded = Vec::with_capacity(wanted.len());
    for batch in wanted.chunks(chunk) {
        let predicate = Expr::col(column.clone()).is_in(batch.iter().cloned());
        loaded.extend(base.clone().filter(predicate).all().await?);
    }
    Ok(loaded)
}

/// Keys per batch: the bind budget left by `base`'s own parameters.
fn batch_size<T: Model>(base: &QuerySet<T>, wanted: usize) -> Done<usize> {
    let invalid = |message: &str| QueryError::InvalidPlan(message.into());
    let caps = base.db.capabilities();
    let used = match base.db.read_parameter_count(base.plan())? {
        Some(count) => count,
        None if matches!(caps.kind, crate::BackendKind::MongoDb) => 0,
        None => {
            let message = "prefetch requires compiled parameter counting";
            return Err(invalid(message).into());
        }
    };
    let chunk = caps
        .max_params
        .checked_sub(used)
        .filter(|remaining| *remaining > 0)
        .ok_or_else(|| invalid("prefetch bind capacity exhausted"))?;
    let sliced = base.plan.limit.is_some() || base.plan.offset.is_some();
    if wanted > chunk && sliced {
        let message = "sliced prefetch cannot span bind batches";
        return Err(invalid(message).into());
    }
    Ok(chunk)
}

/// [`Fetch`] for targets of type `T`.
pub(super) fn fetch_targets<'a, T: Model>(
    db: &'a Db,
    base: Option<AnyRef<'a>>,
    wanted: Vec<Value>,
) -> Boxed<'a, Targets> {
    Box::pin(async move {
        let base = base.and_then(|base| base.downcast_ref::<QuerySet<T>>());
        let base = base.cloned().unwrap_or_else(|| T::objects(db));
        let loaded = load_in(base, pk_column::<T>(), &wanted).await?;
        Ok(loaded
            .into_iter()
            .map(|target| {
                let key = value_key(&target.pk().to_value());
                (key, Box::new(target) as Erased)
            })
            .collect())
    })
}

/// Load the targets of `steps` for `parents`, hop by hop, and attach them;
/// the last hop loads through `last` (a `QuerySet` of its target).
fn forward<'a>(
    db: &'a Db,
    mut parents: Vec<AnyMut<'a>>,
    steps: &'a [Step],
    last: AnyRef<'a>,
) -> Boxed<'a, ()> {
    Box::pin(async move {
        let Some((step, rest)) = steps.split_first() else {
            return Ok(());
        };
        let keys = parents.iter_mut().map(|parent| (step.key)(&mut **parent));
        let (keys, wanted) = parent_keys(keys);
        if wanted.is_empty() {
            return Ok(());
        }
        let base = rest.is_empty().then_some(last);
        let mut targets = (step.fetch)(db, base, wanted).await?;
        if !rest.is_empty() {
            let next = targets.iter_mut().map(|(_, t)| &mut **t as AnyMut<'_>);
            forward(db, next.collect(), rest, last).await?;
        }
        let targets: HashMap<String, Shared> = targets
            .into_iter()
            .map(|(key, target)| (key, Shared::from(target)))
            .collect();
        for (parent, key) in parents.into_iter().zip(keys) {
            if let Some(target) = key.and_then(|key| targets.get(&key)) {
                (step.attach)(parent, Arc::clone(target));
            }
        }
        Ok(())
    })
}

/// Type-erased prefetch, stored inside the queryset.
#[async_trait]
pub(super) trait Prefetcher<M: Model>: Send + Sync {
    async fn run(&self, db: &Db, models: &mut [M]) -> Result<(), OrmError>;
}

#[async_trait]
impl<M: Model, T: Model> Prefetcher<M> for Prefetch<M, T> {
    async fn run(&self, db: &Db, models: &mut [M]) -> Result<(), OrmError> {
        match &self.kind {
            Kind::Forward(relation) => {
                let base = self.target_base(db);
                let parents = models.iter_mut().map(|m| m as AnyMut<'_>);
                forward(db, parents.collect(), &relation.steps, &base).await
            }
            Kind::Reverse(relation, slot) => {
                let Some(step) = relation.steps.first() else {
                    return Ok(());
                };
                self.reverse_fk(db, models, step, *slot).await
            }
            Kind::ManyToMany { slot, .. } => {
                let slot = *slot;
                self.many_to_many_sets(db, models, slot).await
            }
        }
    }
}

impl<M: Model> QuerySet<M> {
    /// Load related objects with one extra query per relation and batch
    /// (`WHERE key IN (..)`) after the main query, instead of one query per
    /// row. Accepts a [`Relation`] (forward foreign keys, any number of
    /// hops) or a [`Prefetch`] (reverse foreign keys, many-to-many, custom
    /// target querysets and nested prefetches).
    #[must_use]
    pub fn prefetch_related<T, P>(mut self, prefetch: P) -> Self
    where
        T: Model,
        P: Into<Prefetch<M, T>>,
    {
        let prefetch = prefetch.into();
        if let Some(problem) = prefetch.problem() {
            return self.fail(problem);
        }
        self.prefetches.push(Arc::new(prefetch));
        self
    }

    /// Run the prefetch queries for `models`.
    pub(super) async fn run_prefetches(&self, models: &mut [M]) -> Done<()> {
        for prefetch in &self.prefetches {
            prefetch.run(&self.db, models).await?;
        }
        Ok(())
    }
}

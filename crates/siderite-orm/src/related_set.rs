//! [`RelatedSet<T>`]: the slot `prefetch_related` fills with the objects
//! on the *many* side of a relation (reverse foreign keys and
//! many-to-many).
//!
//! Declare it as a non-column field:
//!
//! ```ignore
//! #[derive(Model)]
//! struct Author {
//!     #[field(primary_key, auto)]
//!     id: i64,
//!     #[field(skip)]
//!     books: RelatedSet<Book>,
//! }
//!
//! let authors = Author::objects(&db)
//!     .prefetch_related(Prefetch::reverse(
//!         Book::author_relation(),
//!         |a: &mut Author| &mut a.books,
//!     ))
//!     .all()
//!     .await?;
//! let first = authors[0].books.cached(); // Some(&[Arc<Book>])
//! ```

use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::sync::Arc;

/// Objects related to a parent, loaded by `prefetch_related`; empty and
/// unloaded by default.
///
/// The set is a cache, not data: equality always holds, so a derived
/// `PartialEq` on the model ignores it. It serializes as the loaded list
/// (`null` when unloaded) and deserializes as unloaded.
pub struct RelatedSet<T> {
    items: Option<Arc<[Arc<T>]>>,
}

impl<T> RelatedSet<T> {
    /// A loaded set holding `items`.
    pub fn loaded(items: Vec<Arc<T>>) -> Self {
        Self {
            items: Some(items.into()),
        }
    }

    /// The loaded objects, or `None` before a prefetch filled the set.
    pub fn cached(&self) -> Option<&[Arc<T>]> {
        self.items.as_deref()
    }

    /// Whether a prefetch filled the set (possibly with nothing).
    pub fn is_loaded(&self) -> bool {
        self.items.is_some()
    }

    /// Iterate over the loaded objects (nothing when unloaded).
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.cached().into_iter().flatten().map(AsRef::as_ref)
    }

    /// Replace the loaded objects.
    pub fn set(&mut self, items: Vec<Arc<T>>) {
        self.items = Some(items.into());
    }
}

impl<T> Default for RelatedSet<T> {
    fn default() -> Self {
        Self { items: None }
    }
}

impl<T> Clone for RelatedSet<T> {
    fn clone(&self) -> Self {
        Self {
            items: self.items.clone(),
        }
    }
}

impl<T> std::fmt::Debug for RelatedSet<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.cached() {
            Some(items) => write!(f, "RelatedSet({} loaded)", items.len()),
            None => f.write_str("RelatedSet(unloaded)"),
        }
    }
}

/// Always equal: the set caches rows, it is not part of the value.
impl<T> PartialEq for RelatedSet<T> {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl<T: Serialize> Serialize for RelatedSet<T> {
    fn serialize<S: Serializer>(&self, out: S) -> Result<S::Ok, S::Error> {
        match self.cached() {
            Some(items) => out.collect_seq(items.iter().map(AsRef::as_ref)),
            None => out.serialize_none(),
        }
    }
}

impl<'de, T> Deserialize<'de> for RelatedSet<T> {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        IgnoredAny::deserialize(input).map(|_| Self::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_unloaded_and_serializes_the_loaded_list() {
        let mut set = RelatedSet::<i64>::default();
        assert!(!set.is_loaded());
        assert_eq!(set.iter().count(), 0);
        let unloaded = serde_json::to_value(&set).unwrap();
        assert_eq!(unloaded, serde_json::Value::Null);
        set.set(vec![Arc::new(1), Arc::new(2)]);
        assert_eq!(set.iter().copied().collect::<Vec<_>>(), [1, 2]);
        assert_eq!(
            serde_json::to_value(&set).unwrap(),
            serde_json::json!([1, 2])
        );
        let back: RelatedSet<i64> = serde_json::from_str("[1]").unwrap();
        assert!(!back.is_loaded());
        assert_eq!(set, back, "equality ignores the cache");
    }
}

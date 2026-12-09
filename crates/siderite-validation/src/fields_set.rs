//! [`FieldsSet`]: which fields of a model came from the input (Pydantic
//! `model_fields_set`), for `exclude_unset` dumps.

use serde::de::{Deserialize, Deserializer, SeqAccess, Visitor};
use serde_json::Value;
use std::fmt;

/// The fields of a model that were present in its input.
///
/// Add one to a model to make `DumpOptions::exclude_unset` work for it:
///
/// ```ignore
/// #[derive(Serialize, Deserialize, Validate, Schema)]
/// struct Settings {
///     #[serde(default)]
///     theme: String,
///     #[field(fields_set)]
///     #[serde(default, skip_serializing)]
///     set: FieldsSet,
/// }
/// ```
///
/// Validation fills it in; it is never read from the client, and is
/// neither serialized nor documented. A value built in code
/// ([`FieldsSet::default`]) counts every field as set, since a Rust struct
/// literal names every field. Fields are numbered in declaration order
/// among those read from input, so a tracked model holds at most
/// [`FieldsSet::CAPACITY`] of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FieldsSet(Option<u128>);

impl FieldsSet {
    /// Most fields a tracked model can have.
    pub const CAPACITY: usize = 128;

    /// Every field counts as set (a value built in code).
    pub const ALL: Self = Self(None);

    /// No field set yet.
    pub const fn empty() -> Self {
        Self(Some(0))
    }

    /// Mark field `index` as set; indices past the capacity are ignored.
    ///
    /// Args:
    ///     index: Position of the field among the model's input fields.
    pub fn insert(&mut self, index: usize) {
        if let (Some(bits), true) = (&mut self.0, index < Self::CAPACITY) {
            *bits |= 1 << index;
        }
    }

    /// Whether field `index` counts as set.
    ///
    /// Args:
    ///     index: Position of the field among the model's input fields.
    ///
    /// Returns:
    ///     `true` for a set field, or for every field of [`Self::ALL`].
    pub fn contains(&self, index: usize) -> bool {
        match self.0 {
            None => true,
            Some(bits) => index < Self::CAPACITY && bits >> index & 1 == 1,
        }
    }

    /// Whether every field counts as set because the value was built in
    /// code rather than validated.
    pub const fn is_all(&self) -> bool {
        self.0.is_none()
    }

    /// The JSON form validation stores for Serde: the set indices.
    ///
    /// Returns:
    ///     An array of field indices; `null` for [`Self::ALL`].
    pub fn to_value(&self) -> Value {
        let Some(bits) = self.0 else {
            return Value::Null;
        };
        (0..Self::CAPACITY)
            .filter(|index| bits >> index & 1 == 1)
            .map(Value::from)
            .collect()
    }
}

impl<'de> Deserialize<'de> for FieldsSet {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Indices;

        impl<'de> Visitor<'de> for Indices {
            type Value = FieldsSet;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a list of field indices or null")
            }

            fn visit_unit<E: serde::de::Error>(self) -> Result<FieldsSet, E> {
                Ok(FieldsSet::ALL)
            }

            fn visit_none<E: serde::de::Error>(self) -> Result<FieldsSet, E> {
                Ok(FieldsSet::ALL)
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<FieldsSet, A::Error>
            where
                A: SeqAccess<'de>,
            {
                let mut set = FieldsSet::empty();
                while let Some(index) = seq.next_element::<usize>()? {
                    set.insert(index);
                }
                Ok(set)
            }
        }

        d.deserialize_any(Indices)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn default_counts_every_field_as_set() {
        let all = FieldsSet::default();
        assert!(all.is_all());
        assert!(all.contains(0) && all.contains(500));
    }

    #[test]
    fn indices_round_trip_through_json() {
        let mut set = FieldsSet::empty();
        set.insert(0);
        set.insert(3);
        set.insert(127);
        set.insert(128);
        assert_eq!(set.to_value(), json!([0, 3, 127]));
        let back: FieldsSet = serde_json::from_value(set.to_value()).unwrap();
        assert_eq!(back, set);
        assert!(back.contains(3) && !back.contains(1) && !back.contains(128));
        let null: FieldsSet = serde_json::from_value(Value::Null).unwrap();
        assert_eq!(null, FieldsSet::ALL);
    }
}

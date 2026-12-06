//! Compile-time validation of `query_as!` against [`ModelMeta`] and row
//! decoding fallback for `_unchecked` queries.

use super::Kind;
use crate::cells::{Cells, ColumnPlan};
use crate::decode::FromValues;
use crate::error::QueryError;
use crate::model::{FieldMeta, Model, ModelMeta};
use crate::types::SqlType;
use core::marker::PhantomData;

/// Expected column shape from SQL introspection and alias overrides.
#[doc(hidden)]
pub struct ExpectedColumn {
    /// Rust field name.
    pub field: &'static str,
    /// Described database value family.
    pub kind: Kind,
    /// Whether the column may be `NULL` after overrides.
    pub nullable: bool,
    /// Whether the column declared an explicit `: Type` override.
    pub type_override: bool,
}

/// Associated-constant slot providing `Some(T::META)` when `T: Model`.
#[doc(hidden)]
pub struct ModelSlot<T>(PhantomData<T>);

impl<T: Model> ModelSlot<T> {
    /// Static model metadata for compile-time validation.
    pub const META: Option<&'static ModelMeta> = Some(T::META);
}

/// Fallback associated constant (`None`) when `T` is a plain struct.
#[doc(hidden)]
pub trait NoModelMeta {
    /// No model metadata to validate.
    const META: Option<&'static ModelMeta> = None;
}

impl<T> NoModelMeta for ModelSlot<T> {}

/// Validate `cols` against `meta` in `const` evaluation (`cargo check`
/// and builds). Panics point to the macro invocation.
#[doc(hidden)]
#[track_caller]
pub const fn assert_model_columns(
    meta: &'static ModelMeta,
    // Described SQL columns.
    cols: &[ExpectedColumn],
) {
    let mut i = 0;
    while i < cols.len() {
        let col = &cols[i];
        if let Some(field) = find_field(meta.fields, col.field) {
            if field.nullable != col.nullable {
                if col.nullable {
                    panic!(
                        "query_as! nullability mismatch: SQL column is \
                         nullable while the Model field is NOT NULL (use \
                         `AS \"col!\"` or `Option<..>`)"
                    );
                }
                panic!(
                    "query_as! nullability mismatch: SQL column is NOT NULL \
                     while the Model field is nullable (use `AS \"col?\"`)"
                );
            }
            if !col.type_override
                && !matches!(col.kind, Kind::Unknown)
                && !kind_compatible(field.sql_type, col.kind)
            {
                panic!(
                    "query_as! column type does not match ModelMeta \
                     (cast in SQL or add `AS \"col: Type\"`)"
                );
            }
        }
        i += 1;
    }
}

const fn find_field(
    fields: &'static [FieldMeta],
    // Field name to match.
    name: &str,
) -> Option<&'static FieldMeta> {
    let mut i = 0;
    while i < fields.len() {
        if str_eq(fields[i].name, name) {
            return Some(&fields[i]);
        }
        i += 1;
    }
    None
}

const fn str_eq(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

const fn kind_compatible(sql_type: SqlType, kind: Kind) -> bool {
    match sql_type {
        SqlType::SmallInt | SqlType::Integer | SqlType::BigInt => {
            matches!(kind, Kind::Int)
        }
        SqlType::Duration => matches!(kind, Kind::Int),
        SqlType::Real | SqlType::Double => matches!(kind, Kind::Float),
        SqlType::Decimal => matches!(kind, Kind::Decimal | Kind::Text),
        SqlType::Bool => matches!(kind, Kind::Bool | Kind::Int),
        SqlType::Text | SqlType::IpAddr => matches!(kind, Kind::Text),
        SqlType::Binary => matches!(kind, Kind::Bytes),
        SqlType::Date => matches!(kind, Kind::Date | Kind::Text),
        SqlType::Time => matches!(kind, Kind::Time | Kind::Text),
        SqlType::Timestamp => matches!(kind, Kind::Timestamp | Kind::Text),
        SqlType::Uuid => matches!(kind, Kind::Uuid | Kind::Text),
        SqlType::Json => matches!(kind, Kind::Json | Kind::Text),
    }
}

/// Decoder probe for `query_as_unchecked!` (`Model` vs `FromValues`).
#[doc(hidden)]
pub struct RowDecodeProbe<T>(PhantomData<T>);

impl<T> RowDecodeProbe<T> {
    /// Probe value.
    pub const NEW: Self = Self(PhantomData);
}

impl<M: Model> RowDecodeProbe<M> {
    /// Decode a model directly from driver cells.
    ///
    /// # Errors
    /// [`QueryError::Decode`].
    pub fn decode_row(&self, cells: &mut dyn Cells) -> Result<M, QueryError> {
        let plan = ColumnPlan::new(M::META, cells.columns(), "");
        M::from_cells(cells, &plan)
    }
}

/// Fallback decoding via [`FromValues`] for scalars and tuples.
#[doc(hidden)]
pub trait DecodeFromValues<T> {
    /// Decode `cells` through a materialized row.
    ///
    /// # Errors
    /// [`QueryError::Decode`].
    fn decode_row(&self, cells: &mut dyn Cells) -> Result<T, QueryError>;
}

impl<T: FromValues> DecodeFromValues<T> for RowDecodeProbe<T> {
    fn decode_row(&self, cells: &mut dyn Cells) -> Result<T, QueryError> {
        let row = cells.to_row()?;
        T::from_values(&row)
    }
}

#[cfg(test)]
mod tests {
    use super::DecodeFromValues as _;
    use super::assert_model_columns;
    use super::{ExpectedColumn, Kind, ModelSlot, NoModelMeta};
    use crate::model::{FieldMeta, Model, ModelMeta};
    use crate::types::SqlType;
    use crate::{ColumnPlan, DbType, FromValues, QueryError, Row, Value};

    static FIELDS: &[FieldMeta] = &[
        FieldMeta::new("id", "id", SqlType::BigInt),
        FieldMeta::new("title", "title", SqlType::Text),
        FieldMeta {
            nullable: true,
            ..FieldMeta::new("due", "due", SqlType::Timestamp)
        },
        FieldMeta::new("done", "done", SqlType::Bool),
    ];

    static META: ModelMeta = ModelMeta {
        name: "Todo",
        table: "todos",
        fields: FIELDS,
        many_to_many: &[],
        ordering: &[],
        indexes: &[],
        constraints: &[],
        managed: true,
    };

    struct Plain;
    struct FakeModel;

    impl Model for FakeModel {
        type Pk = i64;
        const META: &'static ModelMeta = &META;
        fn pk(&self) -> Self::Pk {
            0
        }
        fn set_pk(&mut self, _v: Value) -> Result<(), QueryError> {
            Ok(())
        }
        fn is_unsaved(&self) -> bool {
            true
        }
        fn to_values(&self) -> Vec<(&'static str, Value)> {
            Vec::new()
        }
        fn from_row(_row: &Row, _prefix: &str) -> Result<Self, QueryError> {
            Ok(Self)
        }
        fn from_cells(
            _cells: &mut dyn crate::Cells,
            _plan: &ColumnPlan,
        ) -> Result<Self, QueryError> {
            Ok(Self)
        }
    }

    #[test]
    fn model_slot_resolves_meta_and_plain_falls_back() {
        let _ = <ModelSlot<Plain> as NoModelMeta>::META;
        assert!(<ModelSlot<Plain>>::META.is_none());
        assert!(<ModelSlot<FakeModel>>::META.is_some());
    }

    #[test]
    fn valid_sqlite_and_pg_columns_pass_model_meta_check() {
        let cols = [
            ExpectedColumn {
                field: "id",
                kind: Kind::Int,
                nullable: false,
                type_override: false,
            },
            ExpectedColumn {
                field: "title",
                kind: Kind::Text,
                nullable: false,
                type_override: false,
            },
            ExpectedColumn {
                field: "due",
                kind: Kind::Text,
                nullable: true,
                type_override: false,
            },
            ExpectedColumn {
                field: "done",
                kind: Kind::Int,
                nullable: false,
                type_override: false,
            },
        ];
        assert_model_columns(&META, &cols);
    }

    #[test]
    #[should_panic(expected = "nullability mismatch")]
    fn rejects_nullable_sql_column_for_non_null_model_field() {
        let cols = [ExpectedColumn {
            field: "title",
            kind: Kind::Text,
            nullable: true,
            type_override: false,
        }];
        assert_model_columns(&META, &cols);
    }

    #[test]
    #[should_panic(expected = "column type does not match ModelMeta")]
    fn rejects_incompatible_sql_type_for_model_field() {
        let cols = [ExpectedColumn {
            field: "id",
            kind: Kind::Text,
            nullable: false,
            type_override: false,
        }];
        assert_model_columns(&META, &cols);
    }

    #[test]
    fn row_decode_probe_prefers_model_and_falls_back_to_from_values() {
        struct Both;
        impl Model for Both {
            type Pk = i64;
            const META: &'static ModelMeta = &META;
            fn pk(&self) -> Self::Pk {
                1
            }
            fn set_pk(&mut self, _v: Value) -> Result<(), QueryError> {
                Ok(())
            }
            fn is_unsaved(&self) -> bool {
                false
            }
            fn to_values(&self) -> Vec<(&'static str, Value)> {
                Vec::new()
            }
            fn from_row(_r: &Row, _p: &str) -> Result<Self, QueryError> {
                Ok(Self)
            }
            fn from_cells(
                _c: &mut dyn crate::Cells,
                // Plan position hints.
                _p: &ColumnPlan,
            ) -> Result<Self, QueryError> {
                Ok(Self)
            }
        }
        impl FromValues for Both {
            fn from_values(_row: &Row) -> Result<Self, QueryError> {
                Err(QueryError::DoesNotExist)
            }
        }
        let mut row = Row::new(vec![("id".into(), Value::Int(1))]);
        let probe = &super::RowDecodeProbe::<Both>::NEW;
        assert!(probe.decode_row(&mut row).is_ok());

        let scalar_probe = &super::RowDecodeProbe::<i64>::NEW;
        assert_eq!(scalar_probe.decode_row(&mut row), Ok(1_i64));
        let _ = <i64 as DbType>::SQL_TYPE;
    }
}

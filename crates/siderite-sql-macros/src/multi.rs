//! SQL file loading and multi-database (`dbs = [...]`) description merging.

use crate::cache::{self, Described};
use crate::columns;
use proc_macro2::Span;
use siderite_orm::typed::{ColumnInfo, Describe, Kind};
use std::path::PathBuf;
use syn::LitStr;

/// Read a `.sql` file relative to `CARGO_MANIFEST_DIR`.
pub fn read_sql_file(lit: &LitStr) -> syn::Result<(String, PathBuf)> {
    let span = lit.span();
    let missing = || syn::Error::new(span, "CARGO_MANIFEST_DIR is not set");
    let root = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .ok_or_else(missing)?;
    let path = root.join(lit.value());
    let sql = std::fs::read_to_string(&path).map_err(|e| {
        let msg = format!("{}: {e}", path.display());
        syn::Error::new(span, msg)
    })?;
    Ok((sql, path))
}

/// Describe `sql` across one or more database aliases and merge the shapes.
pub fn describe_aliases(
    aliases: &[LitStr],
    sql: &str,
    // Fallback span for default alias errors.
    span: Span,
) -> syn::Result<Described> {
    let list: Vec<(String, Span)> = if aliases.is_empty() {
        vec![(String::from("default"), span)]
    } else {
        aliases
            .iter()
            .map(|lit| (lit.value(), lit.span()))
            .collect()
    };
    let mut entries = Vec::with_capacity(list.len());
    let mut spans = Vec::with_capacity(list.len());
    let mut files = Vec::new();
    for (name, alias_span) in list {
        let bad_db = |e| syn::Error::new(alias_span, e);
        let described = cache::describe(&name, sql).map_err(bad_db)?;
        for file in described.files {
            if !files.contains(&file) {
                files.push(file);
            }
        }
        entries.push((name, described.describe));
        spans.push(alias_span);
    }
    let merged = merge_describes(&entries).map_err(|err| {
        let blame = spans.get(err.at).copied().unwrap_or(span);
        syn::Error::new(blame, err.message)
    })?;
    Ok(Described {
        describe: merged,
        files,
    })
}

/// Merge error carrying the conflicting database index and diagnostic.
#[derive(Debug, PartialEq, Eq)]
pub struct MergeError {
    /// Index in `entries` of the conflicting database.
    pub at: usize,
    /// Human-readable reason.
    pub message: String,
}

/// Combine multiple database descriptions, requiring compatible shapes.
pub fn merge_describes(
    // Pairs of `(alias, describe)`.
    entries: &[(String, Describe)],
) -> Result<Describe, MergeError> {
    let Some((first_name, first)) = entries.first() else {
        return Err(MergeError {
            at: 0,
            message: "expected at least one database alias".into(),
        });
    };
    let mut merged = first.clone();
    let mut param_owners = vec![first_name.as_str(); first.params.len()];
    let mut col_owners = vec![first_name.as_str(); first.columns.len()];

    for (idx, (other_name, other)) in entries.iter().enumerate().skip(1) {
        let state = MergeState {
            idx,
            first_name,
            other_name,
        };
        let params = &mut merged.params;
        merge_params(&state, &mut param_owners, params, &other.params)?;
        let cols = &mut merged.columns;
        merge_columns(&state, &mut col_owners, cols, &other.columns)?;
    }
    Ok(merged)
}

struct MergeState<'a> {
    idx: usize,
    first_name: &'a str,
    other_name: &'a str,
}

fn merge_params<'a>(
    state: &MergeState<'a>,
    owners: &mut [&'a str],
    merged: &mut [Kind],
    other: &[Kind],
) -> Result<(), MergeError> {
    if merged.len() != other.len() {
        return Err(MergeError {
            at: state.idx,
            message: format!(
                "database `{}` expects {} argument(s), while `{}` expects {}",
                state.other_name,
                other.len(),
                state.first_name,
                merged.len()
            ),
        });
    }
    let iter = merged.iter_mut().zip(other).zip(owners.iter_mut());
    for (idx, ((lhs, rhs), owner)) in iter.enumerate() {
        let prev = *lhs;
        let next = merge_kind(prev, *rhs).ok_or_else(|| MergeError {
            at: state.idx,
            message: format!(
                "parameter #{} has incompatible types across databases: \
                 `{}` reports {:?}, `{}` reports {:?}",
                idx + 1,
                *owner,
                prev,
                state.other_name,
                *rhs
            ),
        })?;
        if prev == Kind::Unknown && *rhs != Kind::Unknown {
            *owner = state.other_name;
        }
        *lhs = next;
    }
    Ok(())
}

fn merge_columns<'a>(
    state: &MergeState<'a>,
    owners: &mut [&'a str],
    merged: &mut [ColumnInfo],
    other: &[ColumnInfo],
) -> Result<(), MergeError> {
    if merged.len() != other.len() {
        return Err(MergeError {
            at: state.idx,
            message: format!(
                "database `{}` returns {} column(s), while `{}` returns {}",
                state.other_name,
                other.len(),
                state.first_name,
                merged.len()
            ),
        });
    }
    let iter = merged.iter_mut().zip(other).zip(owners.iter_mut());
    for (idx, ((lhs, rhs), owner)) in iter.enumerate() {
        if lhs.name != rhs.name {
            return Err(MergeError {
                at: state.idx,
                message: format!(
                    "column #{} has different names across databases: \
                     `{}` has `{}`, `{}` has `{}`",
                    idx + 1,
                    state.first_name,
                    lhs.name,
                    state.other_name,
                    rhs.name
                ),
            });
        }
        lhs.nullable |= rhs.nullable;
        if !columns::has_type_override(&lhs.name) {
            let prev = lhs.kind;
            let next = merge_kind(prev, rhs.kind).ok_or_else(|| MergeError {
                at: state.idx,
                message: format!(
                    "column `{}` has incompatible types across databases: \
                     `{}` reports {:?}, `{}` reports {:?} \
                     (use `AS \"{}: Type\"` to unify)",
                    lhs.name,
                    *owner,
                    prev,
                    state.other_name,
                    rhs.kind,
                    // Repeat column name in suggestion.
                    lhs.name
                ),
            })?;
            if prev == Kind::Unknown && rhs.kind != Kind::Unknown {
                *owner = state.other_name;
            }
            lhs.kind = next;
        }
    }
    Ok(())
}

fn merge_kind(a: Kind, b: Kind) -> Option<Kind> {
    match (a, b) {
        (x, y) if x == y => Some(x),
        (Kind::Unknown, other) | (other, Kind::Unknown) => Some(other),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::merge_describes;
    use siderite_orm::typed::{ColumnInfo, Describe, Kind};

    fn col(name: &str, kind: Kind, nullable: bool) -> ColumnInfo {
        ColumnInfo {
            name: name.into(),
            kind,
            nullable,
        }
    }

    #[test]
    fn merges_compatible_dbs_and_widens_nullability() -> Result<(), String> {
        let id_int = col("id", Kind::Int, false);
        let cols_a = vec![id_int, col("n", Kind::Text, false)];
        let id_unk = col("id", Kind::Unknown, false);
        let cols_b = vec![id_unk, col("n", Kind::Text, true)];
        let a = Describe {
            params: vec![Kind::Int],
            columns: cols_a,
        };
        let b = Describe {
            params: vec![Kind::Unknown],
            columns: cols_b,
        };
        let pairs = [("pg".into(), a), ("sqlite".into(), b)];
        let merged = merge_describes(&pairs).map_err(|e| e.message)?;
        assert_eq!(merged.params, [Kind::Int]);
        assert!(!merged.columns[0].nullable);
        assert!(merged.columns[1].nullable);
        assert_eq!(merged.columns[0].kind, Kind::Int);
        Ok(())
    }

    #[test]
    fn attributes_concrete_type_to_originating_database() {
        let a = Describe {
            params: vec![Kind::Unknown],
            columns: vec![col("v", Kind::Unknown, false)],
        };
        let b = Describe {
            params: vec![Kind::Int],
            columns: vec![col("v", Kind::Int, false)],
        };
        let c = Describe {
            params: vec![Kind::Text],
            columns: vec![col("v", Kind::Text, false)],
        };
        let inputs = [
            ("sqlite".into(), a),
            ("pg".into(), b),
            // MySQL differs here.
            ("mysql".into(), c),
        ];
        let err = merge_describes(&inputs).err();
        let err = err.unwrap_or_else(|| panic!("expected mismatch"));
        assert_eq!(err.at, 2);
        assert!(err.message.contains("`pg` reports Int"), "{}", err.message);
        assert!(
            err.message.contains("`mysql` reports Text"),
            "{}",
            err.message
        );
    }
}

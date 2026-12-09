//! Field resolution: the single place that decides a field's wire name and
//! whether it is required. Schema, prepare, validate and dump all consume
//! the resulting [`FieldPlan`]s.

use super::field::{FieldOptions, Keyword};
use super::rename::RenameRule;
use super::serde::FieldSerde;
use crate::diag::Errors;
use crate::docs;
use std::collections::HashSet;
use syn::{FieldsNamed, FieldsUnnamed, Ident, Type};

/// A named field after all attributes have been applied.
pub struct FieldPlan<'a> {
    pub ident: &'a Ident,
    pub ty: &'a Type,
    /// Rust name without `r#`.
    pub rust_name: String,
    /// Wire key (serde `rename` / `rename_all`), used for input and for
    /// plain Serde output.
    pub key: String,
    /// Key written by `Dump`: `serialization_alias`, else the wire key.
    pub output_key: String,
    pub serde: FieldSerde,
    pub options: FieldOptions,
    pub doc: Option<String>,
    /// Whether a missing key is an error.
    pub required: bool,
    /// Whether the value comes from the input at all.
    pub read: bool,
    /// Whether the value is written to the output.
    pub written: bool,
}

impl FieldPlan<'_> {
    /// Extra accepted input keys, in the order used for error locations:
    /// validation aliases, then serde aliases, then (with
    /// `populate_by_name`) the Rust name. The wire key leads the list when
    /// no validation alias exists so missing-field errors name it.
    pub fn input_aliases(&self, populate_by_name: bool) -> Vec<String> {
        let mut aliases: Vec<String> = self
            .options
            .validation_aliases
            .iter()
            .map(syn::LitStr::value)
            .collect();
        let others = self.serde.aliases.iter().cloned().chain(
            (populate_by_name && self.rust_name != self.key).then(|| self.rust_name.clone()),
        );
        let mut others: Vec<String> = others.collect();
        if aliases.is_empty() && !others.is_empty() {
            aliases.push(self.key.clone());
        }
        aliases.append(&mut others);
        let mut seen = HashSet::new();
        aliases.retain(|a| seen.insert(a.clone()));
        aliases
    }

    /// Schema keywords (constraints and annotations).
    pub fn schema_keywords(&self) -> Vec<Keyword> {
        self.options.schema_keywords(self.doc.clone())
    }
}

/// Whether `ty` is syntactically `Option<..>`.
pub fn is_option(ty: &Type) -> bool {
    let Type::Path(path) = ty else { return false };
    path.qself.is_none()
        && path.path.segments.last().is_some_and(|seg| {
            seg.ident == "Option" && matches!(seg.arguments, syn::PathArguments::AngleBracketed(_))
        })
}

/// Resolve every field of a struct or struct-like variant.
///
/// `reserved` lists wire names already taken (e.g. an enum tag) and
/// `container_default` whether the type has `#[serde(default)]`. Fields
/// skipped in both directions are dropped.
pub fn resolve_named<'a>(
    fields: &'a FieldsNamed,
    rule: Option<RenameRule>,
    container_default: bool,
    reserved: &[String],
    errors: &mut Errors,
) -> Vec<FieldPlan<'a>> {
    let mut seen: HashSet<String> = reserved.iter().cloned().collect();
    let mut out = Vec::new();
    for field in &fields.named {
        let Some(ident) = &field.ident else { continue };
        let serde = FieldSerde::parse(&field.attrs, errors);
        let options = FieldOptions::parse(&field.attrs, errors);
        if serde.skipped() {
            continue;
        }
        let rust_name = syn::ext::IdentExt::unraw(ident).to_string();
        let key = serde
            .rename
            .clone()
            .unwrap_or_else(|| rule.map_or(rust_name.clone(), |r| r.apply_to_field(&rust_name)));
        check_alias(&options, &key, errors);
        let has_serde_default =
            serde.default.is_some() || container_default || serde.skip_deserializing;
        if let Some(default) = &options.default
            && !has_serde_default
        {
            let (span, what) = match default {
                super::field::DefaultSpec::Expr(e) => (syn::spanned::Spanned::span(e), "default"),
                super::field::DefaultSpec::Factory(p) => {
                    (syn::spanned::Spanned::span(p), "default_factory")
                }
            };
            errors.error(
                span,
                format!(
                    "`{what}` needs a matching serde default so deserialization agrees: \
                     add `#[serde(default)]` or `#[serde(default = \"path\")]` to this field"
                ),
            );
        }
        if !seen.insert(key.clone()) {
            errors.spanned(ident, format!("duplicate property name `{key}`"));
            continue;
        }
        let required = !(is_option(&field.ty) || has_serde_default);
        let output_key = options
            .serialization_alias
            .as_ref()
            .map_or_else(|| key.clone(), syn::LitStr::value);
        out.push(FieldPlan {
            ident,
            ty: &field.ty,
            rust_name,
            key,
            output_key,
            read: !serde.skip_deserializing,
            written: !serde.skip_serializing,
            serde,
            options,
            doc: docs::description(&field.attrs),
            required,
        });
    }
    out
}

/// `alias` must equal the wire key: it names the field in both directions,
/// which is what serde `rename` already does.
fn check_alias(options: &FieldOptions, key: &str, errors: &mut Errors) {
    if let Some(alias) = &options.alias
        && alias.value() != key
    {
        errors.spanned(
            alias,
            format!(
                "`alias` must equal the serde key `{key}`; use \
                 `#[serde(rename = \"{}\")]` to rename the field, \
                 `validation_alias` for an extra accepted input name, or \
                 `serialization_alias` for a different output name",
                alias.value()
            ),
        );
    }
}

/// Check that serialization aliases are usable and unambiguous.
///
/// Only struct models dump field by field, so `allowed` is `false` for
/// enum variants, whose output is plain Serde. Two fields may not share an
/// output key, and an alias may not reuse another field's input key, since
/// the schema documents both under one set of properties.
///
/// Args:
///     plans: The resolved fields of one struct or variant.
///     allowed: Whether this shape honours `serialization_alias`.
///     errors: Diagnostics sink.
pub fn check_output_keys(plans: &[FieldPlan<'_>], allowed: bool, errors: &mut Errors) {
    let inputs: HashSet<&str> = plans.iter().map(|p| p.key.as_str()).collect();
    let mut seen = HashSet::new();
    for plan in plans {
        let alias = plan.options.serialization_alias.as_ref();
        if let Some(alias) = alias
            && plan.output_key != plan.key
            && (!allowed || inputs.contains(plan.output_key.as_str()))
        {
            let message = if allowed {
                format!(
                    "`serialization_alias` `{}` is another field's input \
                     key; pick a name no other field uses",
                    plan.output_key
                )
            } else {
                "`serialization_alias` is only supported on struct fields; \
                 enum variants serialize with plain Serde, so use \
                 `#[serde(rename)]`"
                    .to_owned()
            };
            errors.spanned(alias, message);
            continue;
        }
        if plan.written && !seen.insert(plan.output_key.as_str()) {
            let key = &plan.output_key;
            let message = format!("duplicate output name `{key}`");
            match alias {
                Some(alias) => errors.spanned(alias, message),
                None => errors.spanned(plan.ident, message),
            }
        }
    }
}

/// Positions of the fields read from input, as numbered by `FieldSpec`s
/// and `FieldsSet`: declaration order among fields that are read and are
/// not the tracker. `None` for every other field.
pub fn input_indices(plans: &[FieldPlan<'_>]) -> Vec<Option<usize>> {
    let mut next = 0;
    plans
        .iter()
        .map(|plan| {
            if !plan.read || plan.options.fields_set {
                return None;
            }
            next += 1;
            Some(next - 1)
        })
        .collect()
}

/// The `#[field(fields_set)]` tracker, after checking its declaration.
///
/// Args:
///     plans: The resolved fields of one struct.
///     errors: Diagnostics sink.
///
/// Returns:
///     The tracker, if the struct declares one.
pub fn fields_set_tracker<'p, 'a>(
    plans: &'p [FieldPlan<'a>],
    errors: &mut Errors,
) -> Option<&'p FieldPlan<'a>> {
    let mut trackers = plans.iter().filter(|p| p.options.fields_set);
    let tracker = trackers.next()?;
    for extra in trackers {
        errors.spanned(extra.ident, "only one field can be `fields_set`");
    }
    if tracker.serde.default.is_none() || tracker.written || !tracker.read {
        errors.spanned(
            tracker.ident,
            "a `fields_set` field needs \
             `#[serde(default, skip_serializing)]` and must be read",
        );
    }
    let count = input_indices(plans).into_iter().flatten().count();
    if count > 128 {
        errors.spanned(
            tracker.ident,
            "`fields_set` tracks at most 128 input fields",
        );
    }
    Some(tracker)
}

/// An element of a tuple struct or variant.
pub struct TupleElement<'a> {
    pub ty: &'a Type,
    pub options: FieldOptions,
    pub doc: Option<String>,
}

impl TupleElement<'_> {
    /// Schema keywords (constraints and annotations).
    pub fn schema_keywords(&self) -> Vec<Keyword> {
        self.options.schema_keywords(self.doc.clone())
    }
}

/// Resolve the elements of a tuple struct or variant.
pub fn resolve_unnamed<'a>(
    fields: &'a FieldsUnnamed,
    errors: &mut Errors,
) -> Vec<TupleElement<'a>> {
    fields
        .unnamed
        .iter()
        .map(|field| {
            let serde = FieldSerde::parse(&field.attrs, errors);
            if serde.skip_serializing || serde.skip_deserializing {
                errors.spanned(
                    field,
                    "`skip` is not supported on tuple fields by the derives",
                );
            }
            TupleElement {
                ty: &field.ty,
                options: FieldOptions::parse(&field.attrs, errors),
                doc: docs::description(&field.attrs),
            }
        })
        .collect()
}

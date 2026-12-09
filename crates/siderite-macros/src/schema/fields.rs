//! Code generation for fields: properties, tuple items and annotations.

use crate::attrs::field::Keyword;
use crate::attrs::plan::check_output_keys;
use crate::attrs::plan::{FieldPlan, TupleElement, resolve_named};
use crate::attrs::rename::RenameRule;
use crate::diag::Errors;
use crate::probe::Hooks;
use proc_macro2::TokenStream;
use quote::quote;
use syn::{FieldsNamed, FieldsUnnamed, Type};

/// Wrap `base` (an expression producing a `SchemaObject`) with schema keywords.
pub fn annotate(base: TokenStream, keywords: &[Keyword]) -> TokenStream {
    if keywords.is_empty() {
        return base;
    }
    let entries = keywords
        .iter()
        .map(|(key, value)| quote!((#key, ::siderite::__private::json!(#value))));
    quote!(::siderite::__private::annotate(#base, ::std::vec![#(#entries),*]))
}

/// The `description` keyword for a type's doc comment.
pub fn doc_keywords(description: Option<String>) -> Vec<Keyword> {
    description
        .map(|d| ("description", quote!(#d)))
        .into_iter()
        .collect()
}

fn field_schema(ty: &Type, keywords: &[Keyword]) -> TokenStream {
    annotate(quote!(registry.subschema::<#ty>()), keywords)
}

/// Schema expressions for the elements of a tuple struct or variant.
pub fn tuple_items(elements: &[TupleElement<'_>]) -> Vec<TokenStream> {
    elements
        .iter()
        .map(|e| field_schema(e.ty, &e.schema_keywords()))
        .collect()
}

/// How an object schema is built.
pub struct ObjectSpec<'a> {
    pub rule: Option<RenameRule>,
    pub container_default: bool,
    pub deny_unknown_fields: bool,
    /// Leading constant property `(tag_name, variant_name)` of internally
    /// tagged variants.
    pub tag: Option<(&'a str, &'a str)>,
    /// Computed-field documentation (top-level structs only).
    pub computed: Option<Hooks>,
    /// Whether `serialization_alias` may rename output keys (structs only).
    pub output_aliases: bool,
}

/// Object schema expression for named fields.
pub fn object_expr(
    fields: &FieldsNamed,
    spec: &ObjectSpec<'_>,
    errors: &mut Errors,
) -> TokenStream {
    let reserved: Vec<String> = spec.tag.iter().map(|(t, _)| (*t).to_owned()).collect();
    let plans = resolve_named(fields, spec.rule, spec.container_default, &reserved, errors);
    check_output_keys(&plans, spec.output_aliases, errors);
    let documented = plans.iter().filter(|plan| !plan.options.fields_set);
    let props = documented.map(property_stmts);
    let tag_stmt = spec.tag.map(|(tag, name)| {
        quote!(__object.property(#tag, true, ::siderite::__private::const_string(#name));)
    });
    let computed = spec
        .computed
        .map(|hooks| hooks.computed_schema(quote!(__object.properties_mut())));
    let deny = spec.deny_unknown_fields;
    quote! {{
        let mut __object = ::siderite::__private::ObjectBuilder::new();
        #tag_stmt
        #(#props)*
        #computed
        __object.build(#deny)
    }}
}

/// Property statements for one field.
///
/// A field whose output key differs from its input key is documented
/// twice, like Pydantic's separate input and output names: the input key
/// as `writeOnly` and the output key as `readOnly`, so OpenAPI shows each
/// only in the direction it applies to.
fn property_stmts(plan: &FieldPlan<'_>) -> TokenStream {
    let (key, required) = (&plan.key, plan.required);
    let mut keywords = plan.schema_keywords();
    if plan.output_key == plan.key {
        let schema = field_schema(plan.ty, &keywords);
        return quote!(__object.property(#key, #required, #schema););
    }
    let output_key = &plan.output_key;
    let mut stmts = TokenStream::new();
    if plan.read {
        keywords.push(("writeOnly", quote!(true)));
        let schema = field_schema(plan.ty, &keywords);
        stmts.extend(quote!(__object.property(#key, #required, #schema);));
        keywords.pop();
    }
    if plan.written {
        keywords.push(("readOnly", quote!(true)));
        let schema = field_schema(plan.ty, &keywords);
        stmts.extend(quote! {
            __object.property(#output_key, #required, #schema);
        });
    }
    stmts
}

/// Tuple elements of an unnamed field list.
pub fn elements(fields: &FieldsUnnamed, errors: &mut Errors) -> Vec<TokenStream> {
    let resolved = crate::attrs::plan::resolve_unnamed(fields, errors);
    tuple_items(&resolved)
}

//! Expansions of `query*!`, `query_file*!`, and `*_unchecked!` macros.

use crate::cache::Described;
use crate::columns::{self, Field};
use crate::dialect;
use crate::input::{Query, QueryAs};
use crate::multi;
use proc_macro2::{Span, TokenStream};
use quote::quote;
use siderite_orm::typed::Kind;
use std::collections::HashSet;
use std::path::PathBuf;

/// The row shape a macro produces.
pub enum Shape<'a> {
    /// A generated `Record` struct with one field per column.
    Record,
    /// The caller's struct.
    Into(&'a syn::Path),
    /// The single column's value.
    Scalar,
}

macro_rules! dispatch {
    ($fn:ident, $parse:ty, $shape:expr, $is_file:expr, $unchecked:expr) => {
        pub fn $fn(input: TokenStream) -> TokenStream {
            let parsed = syn::parse2::<$parse>(input);
            let s = $shape;
            let res = parsed.and_then(|q| run(q, s, $is_file, $unchecked));
            finish(res)
        }
    };
}

trait QuerySource {
    fn split(self) -> (Query, Option<syn::Path>);
}

impl QuerySource for Query {
    fn split(self) -> (Query, Option<syn::Path>) {
        (self, None)
    }
}

impl QuerySource for QueryAs {
    fn split(self) -> (Query, Option<syn::Path>) {
        (self.query, Some(self.row))
    }
}

fn run<T: QuerySource>(
    parsed: T,
    default_shape: Option<Shape<'static>>,
    is_file: bool,
    unchecked: bool,
) -> syn::Result<TokenStream> {
    let (query, row) = parsed.split();
    let shape = match &row {
        Some(path) => Shape::Into(path),
        None => default_shape.unwrap_or(Shape::Record),
    };
    if unchecked {
        expand_unchecked(&query, &shape, is_file)
    } else {
        expand_checked(&query, &shape, is_file)
    }
}

dispatch!(query, Query, Some(Shape::Record), false, false);
dispatch!(query_as, QueryAs, None, false, false);
dispatch!(query_scalar, Query, Some(Shape::Scalar), false, false);
dispatch!(query_file, Query, Some(Shape::Record), true, false);
dispatch!(query_file_as, QueryAs, None, true, false);
dispatch!(query_file_scalar, Query, Some(Shape::Scalar), true, false);
dispatch!(query_unchecked, Query, Some(Shape::Record), false, true);
dispatch!(query_as_unchecked, QueryAs, None, false, true);
dispatch!(
    query_scalar_unchecked,
    Query,
    Some(Shape::Scalar),
    false,
    true
);
dispatch!(query_file_unchecked, Query, Some(Shape::Record), true, true);
dispatch!(query_file_as_unchecked, QueryAs, None, true, true);
dispatch!(
    query_file_scalar_unchecked,
    Query,
    Some(Shape::Scalar),
    true,
    true
);

fn finish(result: syn::Result<TokenStream>) -> TokenStream {
    result.unwrap_or_else(|error| error.to_compile_error())
}

type LoadedSql = syn::Result<(String, Option<PathBuf>)>;
type Tokens = syn::Result<TokenStream>;

fn load_sql(query: &Query, is_file: bool) -> LoadedSql {
    if is_file {
        let (sql, path) = multi::read_sql_file(&query.sql)?;
        Ok((sql, Some(path)))
    } else {
        Ok((query.sql.value(), None))
    }
}

fn expand_checked(q: &Query, shape: &Shape<'_>, is_file: bool) -> Tokens {
    if let Some(lit) = &q.dialect {
        return Err(syn::Error::new(
            lit.span(),
            "`dialect = ...` only applies to `*_unchecked!` macros",
        ));
    }
    let span = q.sql.span();
    let (sql, sql_file) = load_sql(q, is_file)?;
    let alias_list = &q.aliases;
    let described = multi::describe_aliases(alias_list, &sql, span)?;
    let Described { describe, files } = described;
    if describe.params.len() != q.args.len() {
        return Err(syn::Error::new(
            span,
            format!(
                "the query expects {} argument(s), {} given",
                describe.params.len(),
                q.args.len()
            ),
        ));
    }
    let params = describe.params.iter().zip(&q.args).map(|(kind, arg)| {
        if *kind == Kind::Unknown {
            quote!(::siderite::orm::typed::any_param(&(#arg)))
        } else {
            let ty = columns::rust_type(*kind);
            quote!(::siderite::orm::typed::param::<#ty, _>(&(#arg)))
        }
    });
    let fields = columns::fields(&describe.columns, span)?;
    let (items, row, decode) = decoder(shape, &fields, span)?;
    let tracked = dep_tokens(&files, sql_file.as_ref());
    let model_check = match shape {
        Shape::Into(path) => model_check_tokens(path, &fields),
        _ => TokenStream::new(),
    };
    let decode_ident = syn::Ident::new("__decode", Span::mixed_site());
    Ok(quote! {{
        #tracked
        #items
        #model_check
        fn #decode_ident(
            cells: &mut dyn ::siderite::orm::Cells,
        ) -> ::std::result::Result<#row, ::siderite::orm::QueryError> {
            #decode
        }
        ::siderite::orm::typed::TypedQuery::<#row>::new(
            #sql,
            ::std::vec![#(#params),*],
            #decode_ident,
        )
    }})
}

fn expand_unchecked(q: &Query, shape: &Shape<'_>, is_file: bool) -> Tokens {
    let span = q.sql.span();
    let dialect = match &q.dialect {
        Some(lit) => dialect::parse_dialect(lit)?,
        None => dialect::Dialect::Unspecified,
    };
    let (sql, sql_file) = load_sql(q, is_file)?;
    let expected = dialect::count_placeholders(&sql, dialect)
        // Map scanner error to SQL literal span.
        .map_err(|msg| syn::Error::new(span, msg))?;
    if expected != q.args.len() {
        return Err(syn::Error::new(
            span,
            format!(
                "the query expects {} argument(s), {} given",
                expected,
                q.args.len()
            ),
        ));
    }
    let params = q
        .args
        .iter()
        .map(|arg| quote!(::siderite::orm::typed::any_param(&(#arg))));
    let decode_ident = syn::Ident::new("__decode", Span::mixed_site());
    let (decode_fn, row_ty) = match shape {
        Shape::Record => (
            quote! {
                fn #decode_ident(
                    cells: &mut dyn ::siderite::orm::Cells,
                ) -> ::std::result::Result<
                    ::siderite::orm::Row,
                    ::siderite::orm::QueryError,
                > {
                    cells.to_row()
                }
            },
            quote!(::siderite::orm::Row),
        ),
        Shape::Scalar => (
            quote! {
                fn #decode_ident<T: ::siderite::orm::DbType>(
                    cells: &mut dyn ::siderite::orm::Cells,
                ) -> ::std::result::Result<T, ::siderite::orm::QueryError> {
                    ::siderite::orm::typed::read::<T>(cells, 0, "")
                }
            },
            quote!(_),
        ),
        Shape::Into(path) => (
            quote! {
                fn #decode_ident(
                    cells: &mut dyn ::siderite::orm::Cells,
                ) -> ::std::result::Result<
                    #path,
                    ::siderite::orm::QueryError,
                > {
                    #[allow(unused_imports)]
                    use ::siderite::orm::typed::DecodeFromValues as _;
                    (&::siderite::orm::typed::RowDecodeProbe::<#path>::NEW)
                        .decode_row(cells)
                }
            },
            quote!(#path),
        ),
    };
    let tracked = dep_tokens(&[], sql_file.as_ref());
    Ok(quote! {{
        #tracked
        #decode_fn
        ::siderite::orm::typed::TypedQuery::<#row_ty>::new(
            #sql,
            ::std::vec![#(#params),*],
            #decode_ident,
        )
    }})
}

/// Emit `include_bytes!` / `include_str!` dependency markers.
pub fn dep_tokens(files: &[PathBuf], sql: Option<&PathBuf>) -> TokenStream {
    let bytes = files.iter().map(|file| {
        let path = file.to_string_lossy().into_owned();
        quote!(
            const _: &[u8] = ::core::include_bytes!(#path);
        )
    });
    let sql = sql.map(|file| {
        let path = file.to_string_lossy().into_owned();
        quote!(
            const _: &str = ::core::include_str!(#path);
        )
    });
    quote! {
        #(#bytes)*
        #sql
    }
}

/// Emit compile-time `ModelMeta` validation when `path: Model`.
pub fn model_check_tokens(path: &syn::Path, fields: &[Field]) -> TokenStream {
    let entries = fields.iter().map(|field| {
        let name = &field.field_name;
        let kind = columns::kind_tokens(field.kind);
        let nullable = field.nullable;
        let type_override = field.has_type_override;
        quote! {
            ::siderite::orm::typed::ExpectedColumn {
                field: #name,
                kind: #kind,
                nullable: #nullable,
                type_override: #type_override,
            }
        }
    });
    quote! {
        const _: () = {
            #[allow(unused_imports)]
            use ::siderite::orm::typed::NoModelMeta as _;
            if let ::core::option::Option::Some(meta) =
                <::siderite::orm::typed::ModelSlot<#path>>::META
            {
                ::siderite::orm::typed::assert_model_columns(
                    meta,
                    &[#(#entries),*],
                );
            }
        };
    }
}

/// Generate field declarations and struct field initializers.
pub fn struct_fields(
    vis: &syn::Visibility,
    fields: &[Field],
    idents: &[syn::Ident],
    with_docs: bool,
) -> (Vec<TokenStream>, Vec<TokenStream>) {
    let decls = fields
        .iter()
        .zip(idents)
        .map(|(field, ident)| {
            let ty = field
                .ty
                .clone()
                .unwrap_or_else(|| quote!(::siderite::orm::Value));
            let doc = with_docs.then(|| {
                let col = &field.column;
                quote!(#[doc = concat!("Result column `", #col, "`.")])
            });
            quote!(#doc #vis #ident: #ty)
        })
        .collect();
    let inits = fields
        .iter()
        .zip(idents)
        .enumerate()
        .map(|(index, (field, ident))| {
            let read = columns::reader(field, index);
            quote!(#ident: #read?)
        })
        .collect();
    (decls, inits)
}

/// Items to declare, the row type and the decoding expression.
fn decoder(
    shape: &Shape<'_>,
    fields: &[Field],
    span: Span,
) -> syn::Result<(TokenStream, TokenStream, TokenStream)> {
    match shape {
        Shape::Record => {
            let idents = idents(fields, span)?;
            let vis = syn::Visibility::Public(Default::default());
            let (decls, inits) = struct_fields(&vis, fields, &idents, false);
            let items = quote! {
                /// One row of the query.
                #[derive(Debug, Clone, PartialEq)]
                #[allow(non_snake_case)]
                struct Record { #(#decls),* }
            };
            let decode = quote!(
                ::std::result::Result::Ok(Record { #(#inits),* })
            );
            Ok((items, quote!(Record), decode))
        }
        Shape::Into(path) => {
            let idents = idents(fields, span)?;
            let vis = syn::Visibility::Inherited;
            let (_, inits) = struct_fields(&vis, fields, &idents, false);
            let decode = quote!(
                ::std::result::Result::Ok(#path { #(#inits),* })
            );
            Ok((TokenStream::new(), quote!(#path), decode))
        }
        Shape::Scalar => {
            let [field] = fields else {
                return Err(syn::Error::new(
                    span,
                    format!(
                        "query_scalar! needs exactly one column, the query \
                         has {}",
                        fields.len()
                    ),
                ));
            };
            let ty = field
                .ty
                .clone()
                .unwrap_or_else(|| quote!(::siderite::orm::Value));
            Ok((TokenStream::new(), ty, columns::reader(field, 0)))
        }
    }
}

/// Every field's identifier, or the first naming error.
pub fn idents(fields: &[Field], span: Span) -> syn::Result<Vec<syn::Ident>> {
    let mut seen = HashSet::with_capacity(fields.len());
    let mut idents = Vec::with_capacity(fields.len());
    for field in fields {
        let ident = field
            .ident
            .clone()
            .map_err(|reason| syn::Error::new(span, reason))?;
        if !seen.insert(ident.to_string()) {
            return Err(syn::Error::new(
                span,
                format!(
                    "column `{ident}` appears more than once; give each \
                     an alias (`AS name`)"
                ),
            ));
        }
        idents.push(ident);
    }
    Ok(idents)
}

#[cfg(test)]
mod tests {
    use super::{Field, Span, idents};
    use siderite_orm::typed::Kind;

    fn field(name: &str) -> Field {
        Field {
            ident: Ok(syn::Ident::new(name, Span::call_site())),
            field_name: name.to_owned(),
            column: name.to_owned(),
            kind: Kind::Unknown,
            nullable: false,
            has_type_override: false,
            ty: None,
            raw: false,
        }
    }

    #[test]
    fn duplicate_columns_need_aliases() {
        let span = Span::call_site();
        let unique = idents(&[field("id"), field("name")], span);
        assert_eq!(unique.map(|idents| idents.len()).ok(), Some(2));
        let duplicate = idents(&[field("id"), field("id")], span);
        let message = duplicate.err().map(|e| e.to_string());
        assert!(
            message.is_some_and(|m| m.contains("`id` appears more than once")),
            "duplicate columns must be reported"
        );
    }
}

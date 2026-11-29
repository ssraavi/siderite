//! The expansions of `query!`, `query_as!` and `query_scalar!`.

use crate::cache::{self, Described};
use crate::columns::{self, Field};
use crate::input::{Query, QueryAs};
use proc_macro2::{Span, TokenStream};
use quote::quote;
use siderite_orm::typed::Kind;
use std::collections::HashSet;

/// The row shape a macro produces.
enum Shape<'a> {
    /// A generated `Record` struct with one field per column.
    Record,
    /// The caller's struct.
    Into(&'a syn::Path),
    /// The single column's value.
    Scalar,
}

pub fn query(input: TokenStream) -> TokenStream {
    let query = syn::parse2::<Query>(input);
    finish(query.and_then(|q| expand(&q, &Shape::Record)))
}

pub fn query_as(input: TokenStream) -> TokenStream {
    finish(syn::parse2::<QueryAs>(input).and_then(|q| {
        let shape = Shape::Into(&q.row);
        expand(&q.query, &shape)
    }))
}

pub fn query_scalar(input: TokenStream) -> TokenStream {
    let query = syn::parse2::<Query>(input);
    finish(query.and_then(|q| expand(&q, &Shape::Scalar)))
}

fn finish(result: syn::Result<TokenStream>) -> TokenStream {
    result.unwrap_or_else(|error| error.to_compile_error())
}

fn expand(query: &Query, shape: &Shape<'_>) -> syn::Result<TokenStream> {
    let span = query.sql.span();
    let sql = query.sql.value();
    let alias = query
        .alias
        .as_ref()
        .map_or_else(|| "default".to_owned(), syn::LitStr::value);
    let Described { describe, file } =
        cache::describe(&alias, &sql).map_err(|e| syn::Error::new(span, e))?;
    if describe.params.len() != query.args.len() {
        return Err(syn::Error::new(
            span,
            format!(
                "the query expects {} argument(s), {} given",
                describe.params.len(),
                query.args.len()
            ),
        ));
    }
    let params = describe.params.iter().zip(&query.args).map(|(kind, arg)| {
        if *kind == Kind::Unknown {
            quote!(::siderite::orm::typed::any_param(&(#arg)))
        } else {
            let ty = columns::rust_type(*kind);
            quote!(::siderite::orm::typed::param::<#ty, _>(&(#arg)))
        }
    });
    let fields = columns::fields(&describe.columns, span)?;
    let (items, row, decode) = decoder(shape, &fields, span)?;
    let tracked = file.map(|file| {
        let path = file.to_string_lossy().into_owned();
        quote!(
            const _: &[u8] = ::core::include_bytes!(#path);
        )
    });
    Ok(quote! {{
        #tracked
        #items
        fn __siderite_decode(
            cells: &mut dyn ::siderite::orm::Cells,
        ) -> ::std::result::Result<#row, ::siderite::orm::QueryError> {
            #decode
        }
        ::siderite::orm::typed::TypedQuery::<#row>::new(
            #sql,
            ::std::vec![#(#params),*],
            __siderite_decode,
        )
    }})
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
            let decls = fields.iter().zip(&idents).map(|(field, ident)| {
                let ty = field
                    .ty
                    .clone()
                    .unwrap_or_else(|| quote!(::siderite::orm::Value));
                quote!(pub #ident: #ty)
            });
            let inits = fields
                .iter()
                .zip(&idents)
                .enumerate()
                .map(|(index, (field, ident))| {
                    let read = columns::reader(field, index);
                    quote!(#ident: #read?)
                });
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
            let inits = fields
                .iter()
                .zip(&idents)
                .enumerate()
                .map(|(index, (field, ident))| {
                    let read = columns::reader(field, index);
                    quote!(#ident: #read?)
                });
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
///
/// Args:
///     fields: The result columns.
///     span: Where to report errors.
///
/// Returns:
///     One identifier per field.
///
/// # Errors
/// A column without a Rust name, or two columns with the same name.
fn idents(fields: &[Field], span: Span) -> syn::Result<Vec<syn::Ident>> {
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

    fn field(name: &str) -> Field {
        Field {
            ident: Ok(syn::Ident::new(name, Span::call_site())),
            column: name.to_owned(),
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

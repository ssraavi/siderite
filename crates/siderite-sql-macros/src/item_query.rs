//! Attribute item form `#[siderite::sql_query(...)]`.

use crate::columns;
use crate::expand;
use crate::input::SqlQueryArgs;
use crate::multi;
use proc_macro2::TokenStream;
use quote::quote;
use siderite_orm::typed::Kind;
use std::collections::HashSet;
use syn::{Fields, ItemStruct, Result};

/// Expand `#[siderite::sql_query(...)]`.
pub fn expand(args: TokenStream, item: TokenStream) -> TokenStream {
    match expand_struct(args, item) {
        Ok(tokens) => tokens,
        Err(err) => err.to_compile_error(),
    }
}

fn expand_struct(args: TokenStream, item: TokenStream) -> Result<TokenStream> {
    let parsed_args: SqlQueryArgs = syn::parse2(args)?;
    let item_struct: ItemStruct = syn::parse2(item)?;
    if !item_struct.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &item_struct.generics,
            "sql_query does not support generic structs",
        ));
    }
    let span = parsed_args.source.span();
    let (sql, sql_file) = if parsed_args.is_file {
        let (sql, path) = multi::read_sql_file(&parsed_args.source)?;
        (sql, Some(path))
    } else {
        (parsed_args.source.value(), None)
    };
    let described = multi::describe_aliases(&parsed_args.aliases, &sql, span)?;
    if described.describe.params.len() != parsed_args.params.len() {
        return Err(syn::Error::new(
            span,
            format!(
                "the query expects {} argument(s), {} declared",
                described.describe.params.len(),
                parsed_args.params.len()
            ),
        ));
    }
    check_param_names(&parsed_args)?;
    let fields = columns::fields(&described.describe.columns, span)?;
    let col_idents = expand::idents(&fields, span)?;
    let vis = &item_struct.vis;
    let ident = &item_struct.ident;
    let (struct_def, construct, model_check) =
        build_struct(&item_struct, &fields, &col_idents, span)?;

    let fn_params: Vec<TokenStream> = parsed_args
        .params
        .iter()
        .map(|p| {
            let name = &p.name;
            let ty = &p.ty;
            quote!(#name: #ty)
        })
        .collect();
    let params = &parsed_args.params;
    let arg_names: Vec<_> = params.iter().map(|p| &p.name).collect();
    let param_binds = described
        .describe
        .params
        .iter()
        .zip(&parsed_args.params)
        .map(|(kind, decl)| {
            let name = &decl.name;
            if *kind == Kind::Unknown {
                quote!(::siderite::orm::typed::any_param(&#name))
            } else {
                let ty = columns::rust_type(*kind);
                quote!(::siderite::orm::typed::param::<#ty, _>(&#name))
            }
        });
    let tracked = expand::dep_tokens(&described.files, sql_file.as_ref());
    let site = proc_macro2::Span::mixed_site();
    let db_ident = syn::Ident::new("__db", site);
    let decode_ident = syn::Ident::new("__decode", site);
    Ok(quote! {
        #struct_def
        const _: () = {
            #tracked
        };
        impl #ident {
            /// Build a [`TypedQuery`](::siderite::orm::typed::TypedQuery).
            #[allow(dead_code)]
            #vis fn query(
                #(#fn_params),*
            ) -> ::siderite::orm::typed::TypedQuery<Self> {
                #model_check
                fn #decode_ident(
                    cells: &mut dyn ::siderite::orm::Cells,
                ) -> ::std::result::Result<
                    #ident,
                    ::siderite::orm::QueryError,
                > {
                    #construct
                }
                ::siderite::orm::typed::TypedQuery::<#ident>::new(
                    #sql,
                    ::std::vec![#(#param_binds),*],
                    #decode_ident,
                )
            }

            /// Run the query and return all rows.
            ///
            /// # Errors
            /// Backend or decode errors.
            #[allow(dead_code)]
            #vis async fn fetch_all(
                #db_ident: &::siderite::orm::Db #(, #fn_params)*
            ) -> ::std::result::Result<
                ::std::vec::Vec<Self>,
                ::siderite::orm::OrmError,
            > {
                Self::query(#(#arg_names),*).fetch_all(#db_ident).await
            }

            /// Run the query and return the first row.
            ///
            /// # Errors
            /// [`DoesNotExist`](::siderite::orm::QueryError::DoesNotExist) or
            /// backend/decode errors.
            #[allow(dead_code)]
            #vis async fn fetch_one(
                #db_ident: &::siderite::orm::Db #(, #fn_params)*
            ) -> ::std::result::Result<Self, ::siderite::orm::OrmError> {
                Self::query(#(#arg_names),*).fetch_one(#db_ident).await
            }

            /// Run the query and return the first row, if any.
            ///
            /// # Errors
            /// Backend or decode errors.
            #[allow(dead_code)]
            #vis async fn fetch_optional(
                #db_ident: &::siderite::orm::Db #(, #fn_params)*
            ) -> ::std::result::Result<
                ::std::option::Option<Self>,
                ::siderite::orm::OrmError,
            > {
                Self::query(#(#arg_names),*)
                    .fetch_optional(#db_ident)
                    .await
            }

            /// Execute the statement and return the affected row count.
            ///
            /// # Errors
            /// Backend errors.
            #[allow(dead_code)]
            #vis async fn execute(
                #db_ident: &::siderite::orm::Db #(, #fn_params)*
            ) -> ::std::result::Result<u64, ::siderite::orm::OrmError> {
                Self::query(#(#arg_names),*).execute(#db_ident).await
            }
        }
    })
}

fn check_param_names(args: &SqlQueryArgs) -> syn::Result<()> {
    let mut seen = HashSet::with_capacity(args.params.len());
    for decl in &args.params {
        if !seen.insert(decl.name.to_string()) {
            return Err(syn::Error::new(
                decl.name.span(),
                format!("duplicate parameter `{}`", decl.name),
            ));
        }
    }
    Ok(())
}

fn build_struct(
    item_struct: &ItemStruct,
    fields: &[columns::Field],
    cols: &[syn::Ident],
    span: proc_macro2::Span,
) -> syn::Result<(TokenStream, TokenStream, TokenStream)> {
    let vis = item_struct.vis.clone();
    let ident = &item_struct.ident;
    let empty_braced = matches!(
        &item_struct.fields,
        Fields::Named(named) if named.named.is_empty()
    );
    let unit = matches!(&item_struct.fields, Fields::Unit);
    if matches!(&item_struct.fields, Fields::Unnamed(_)) {
        return Err(syn::Error::new(
            span,
            "sql_query requires a unit struct (`struct Row;`) or a struct \
             with named fields",
        ));
    }
    if unit || empty_braced {
        if fields.is_empty() {
            let attrs = &item_struct.attrs;
            let semi_or_braces = if unit { quote!(;) } else { quote!({}) };
            let def = quote!(#(#attrs)* #vis struct #ident #semi_or_braces);
            let construct = if unit {
                quote!(::std::result::Result::Ok(#ident))
            } else {
                quote!(::std::result::Result::Ok(#ident {}))
            };
            return Ok((def, construct, TokenStream::new()));
        }
        let attrs = &item_struct.attrs;
        let (decls, inits) = expand::struct_fields(&vis, fields, cols, true);
        let def = quote! {
            #(#attrs)*
            #[allow(non_snake_case)]
            #vis struct #ident { #(#decls),* }
        };
        let body = quote!(#ident { #(#inits),* });
        let construct = quote!(::std::result::Result::Ok(#body));
        return Ok((def, construct, TokenStream::new()));
    }
    let (_, inits) = expand::struct_fields(&vis, fields, cols, false);
    let path: syn::Path = syn::parse_quote!(#ident);
    let model_check = expand::model_check_tokens(&path, fields);
    let body = quote!(#ident { #(#inits),* });
    let construct = quote!(::std::result::Result::Ok(#body));
    Ok((quote!(#item_struct), construct, model_check))
}

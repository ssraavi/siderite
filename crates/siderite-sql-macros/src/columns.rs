//! Result columns as Rust fields: names, types and the overrides written in
//! column aliases (`AS "name!"`, `AS "name?"`, `AS "name: Type"`).
//!
//! - `name!` — not null, whatever the database says.
//! - `name?` — nullable.
//! - `name: Type` — decode as `Type` (`_` infers it from a `query_as!`
//!   struct field); combines with `!` and `?` (`name!: Type`).

use proc_macro2::{Span, TokenStream};
use quote::quote;
use siderite_orm::typed::{ColumnInfo, Kind};

/// A column as the expansion uses it.
pub struct Field {
    /// Rust field name, or why the column has none.
    pub ident: Result<syn::Ident, String>,
    /// Cleaned field name string (overrides stripped).
    pub field_name: String,
    /// The column name as the database reports it (for decode errors).
    pub column: String,
    /// Value family reported by the database.
    pub kind: Kind,
    /// Nullability after `!` / `?` overrides.
    pub nullable: bool,
    /// Whether an explicit `: Type` override was specified.
    pub has_type_override: bool,
    /// The Rust type, or `None` to infer it (`: _`).
    pub ty: Option<TokenStream>,
    /// Whether the value is a raw [`Value`](siderite_orm::Value).
    pub raw: bool,
}

/// Whether `name` contains an explicit `: Type` override.
pub fn has_type_override(name: &str) -> bool {
    name.contains(':')
}

/// Turn described columns into fields.
///
/// # Errors
/// An override that is not a Rust type.
pub fn fields(columns: &[ColumnInfo], span: Span) -> syn::Result<Vec<Field>> {
    columns.iter().map(|column| field(column, span)).collect()
}

fn field(column: &ColumnInfo, span: Span) -> syn::Result<Field> {
    let (head, override_ty) = match column.name.split_once(':') {
        Some((head, ty)) => (head.trim(), Some(ty.trim())),
        None => (column.name.trim(), None),
    };
    let (name, nullable) = if let Some(name) = head.strip_suffix('!') {
        (name, false)
    } else if let Some(name) = head.strip_suffix('?') {
        (name, true)
    } else {
        (head, column.nullable)
    };
    let ident = syn::parse_str::<syn::Ident>(name).map_err(|_| {
        format!(
            "column `{}` is not a Rust identifier; give it an alias \
             (`AS name`)",
            column.name
        )
    });
    let ty = match override_ty {
        Some("_") => None,
        Some(ty) => {
            let parsed: syn::Type = syn::parse_str(ty).map_err(|e| {
                let message = format!("column `{name}`: invalid type: {e}");
                syn::Error::new(span, message)
            })?;
            Some(wrap(quote!(#parsed), nullable))
        }
        None if column.kind == Kind::Unknown => {
            return Ok(Field {
                ident,
                field_name: name.to_owned(),
                column: column.name.clone(),
                kind: column.kind,
                nullable,
                has_type_override: false,
                ty: Some(quote!(::siderite::orm::Value)),
                raw: true,
            });
        }
        None => Some(wrap(rust_type(column.kind), nullable)),
    };
    Ok(Field {
        ident,
        field_name: name.to_owned(),
        column: column.name.clone(),
        kind: column.kind,
        nullable,
        has_type_override: override_ty.is_some(),
        ty,
        raw: false,
    })
}

/// Token stream matching `kind` in `siderite::orm::typed::Kind`.
pub fn kind_tokens(kind: Kind) -> TokenStream {
    match kind {
        Kind::Bool => quote!(::siderite::orm::typed::Kind::Bool),
        Kind::Int => quote!(::siderite::orm::typed::Kind::Int),
        Kind::Float => quote!(::siderite::orm::typed::Kind::Float),
        Kind::Decimal => quote!(::siderite::orm::typed::Kind::Decimal),
        Kind::Text => quote!(::siderite::orm::typed::Kind::Text),
        Kind::Bytes => quote!(::siderite::orm::typed::Kind::Bytes),
        Kind::Uuid => quote!(::siderite::orm::typed::Kind::Uuid),
        Kind::Date => quote!(::siderite::orm::typed::Kind::Date),
        Kind::Time => quote!(::siderite::orm::typed::Kind::Time),
        Kind::Timestamp => quote!(::siderite::orm::typed::Kind::Timestamp),
        Kind::Json => quote!(::siderite::orm::typed::Kind::Json),
        Kind::Unknown => quote!(::siderite::orm::typed::Kind::Unknown),
    }
}

fn wrap(ty: TokenStream, nullable: bool) -> TokenStream {
    if nullable {
        quote!(::std::option::Option<#ty>)
    } else {
        ty
    }
}

/// The Rust type a value family decodes to.
pub fn rust_type(kind: Kind) -> TokenStream {
    match kind {
        Kind::Bool => quote!(bool),
        Kind::Int => quote!(i64),
        Kind::Float => quote!(f64),
        Kind::Decimal => quote!(::siderite::orm::typed::Decimal),
        Kind::Text => quote!(::std::string::String),
        Kind::Bytes => quote!(::std::vec::Vec<u8>),
        Kind::Uuid => quote!(::siderite::orm::typed::Uuid),
        Kind::Date => quote!(::siderite::orm::typed::Date),
        Kind::Time => quote!(::siderite::orm::typed::Time),
        Kind::Timestamp => quote!(::siderite::orm::typed::Timestamp),
        Kind::Json => quote!(::siderite::orm::typed::Json),
        Kind::Unknown => quote!(::siderite::orm::Value),
    }
}

/// The call reading field `field` at `index`, a `Result`.
pub fn reader(field: &Field, index: usize) -> TokenStream {
    let column = &field.column;
    match (&field.ty, field.raw) {
        (_, true) => quote! {
            ::siderite::orm::typed::read_value(cells, #index, #column)
        },
        (Some(ty), false) => quote! {
            ::siderite::orm::typed::read::<#ty>(cells, #index, #column)
        },
        (None, false) => quote! {
            ::siderite::orm::typed::read(cells, #index, #column)
        },
    }
}

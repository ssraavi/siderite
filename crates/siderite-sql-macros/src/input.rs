//! Macro input: an optional `db = "alias"`, the SQL literal, then the
//! bound arguments (and, for `query_as!`, the row type first).

use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{Expr, LitStr, Path, Token};

/// `query!` / `query_scalar!` input.
pub struct Query {
    /// The `db = "alias"` option, if given.
    pub alias: Option<LitStr>,
    /// The SQL text.
    pub sql: LitStr,
    /// Bound arguments, in placeholder order.
    pub args: Vec<Expr>,
}

/// `query_as!` input: the row type, then a [`Query`].
pub struct QueryAs {
    /// Struct the rows decode into.
    pub row: Path,
    /// The rest of the input.
    pub query: Query,
}

impl Parse for Query {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let alias = if input.peek(syn::Ident) && input.peek2(Token![=]) {
            let key: syn::Ident = input.parse()?;
            if key != "db" {
                let message = "expected `db = \"alias\"`";
                return Err(syn::Error::new(key.span(), message));
            }
            input.parse::<Token![=]>()?;
            let alias: LitStr = input.parse()?;
            input.parse::<Token![,]>()?;
            Some(alias)
        } else {
            None
        };
        let sql: LitStr = input.parse()?;
        let mut args = Vec::new();
        if input.parse::<Option<Token![,]>>()?.is_some() {
            let rest = Punctuated::<Expr, Token![,]>::parse_terminated(input)?;
            args.extend(rest);
        }
        Ok(Self { alias, sql, args })
    }
}

impl Parse for QueryAs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let row: Path = input.parse()?;
        input.parse::<Token![,]>()?;
        Ok(Self {
            row,
            query: input.parse()?,
        })
    }
}

//! Macro input: optional `db = "alias"` or `dbs = ["a", "b"]`, the SQL
//! literal (or path), and bound arguments; plus `#[sql_query]` and `sql!`.

use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated as List;
use syn::{Expr, LitStr, Path, Token, Type, bracketed};

/// `query!` / `query_scalar!` / `query_file*!` / `*_unchecked!` input.
pub struct Query {
    /// Target database aliases (`db = "a"` or `dbs = ["a", "b"]`).
    pub aliases: Vec<LitStr>,
    /// Optional SQL dialect override for `*_unchecked!` macros.
    pub dialect: Option<LitStr>,
    /// The SQL text or file path literal.
    pub sql: LitStr,
    /// Bound arguments, in placeholder order.
    pub args: Vec<Expr>,
}

/// `query_as!` / `query_file_as!` / `query_as_unchecked!` input.
pub struct QueryAs {
    /// Struct the rows decode into.
    pub row: Path,
    /// The rest of the input.
    pub query: Query,
}

impl Parse for Query {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let (aliases, dialect) = parse_query_options(input)?;
        let sql: LitStr = input.parse()?;
        let mut args = Vec::new();
        if input.parse::<Option<Token![,]>>()?.is_some() {
            let rest = List::<Expr, Token![,]>::parse_terminated(input)?;
            args.extend(rest);
        }
        Ok(Self {
            aliases,
            dialect,
            sql,
            args,
        })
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

type QueryOptions = (Vec<LitStr>, Option<LitStr>);

fn parse_query_options(input: ParseStream<'_>) -> syn::Result<QueryOptions> {
    let mut aliases = Vec::new();
    let mut dialect: Option<LitStr> = None;
    let mut seen_target = false;
    while input.peek(syn::Ident) && input.peek2(Token![=]) {
        let key: syn::Ident = input.parse()?;
        input.parse::<Token![=]>()?;
        if key == "db" {
            if seen_target {
                let msg = "duplicate `db` / `dbs` target";
                return Err(syn::Error::new(key.span(), msg));
            }
            seen_target = true;
            aliases.push(input.parse::<LitStr>()?);
        } else if key == "dbs" {
            if seen_target {
                let msg = "duplicate `db` / `dbs` target";
                return Err(syn::Error::new(key.span(), msg));
            }
            seen_target = true;
            let inner;
            bracketed!(inner in input);
            let items = List::<LitStr, Token![,]>::parse_terminated(&inner)?;
            let list: Vec<LitStr> = items.into_iter().collect();
            if list.is_empty() {
                return Err(syn::Error::new(
                    key.span(),
                    "expected at least one alias in `dbs = [...]`",
                ));
            }
            aliases = list;
        } else if key == "dialect" {
            if dialect.is_some() {
                let msg = "duplicate `dialect` option";
                return Err(syn::Error::new(key.span(), msg));
            }
            dialect = Some(input.parse::<LitStr>()?);
        } else {
            return Err(syn::Error::new(
                key.span(),
                "expected `db = \"alias\"`, `dbs = [\"a\", \"b\"]`, or \
                 `dialect = \"sqlite|postgres|mysql\"`",
            ));
        }
        input.parse::<Token![,]>()?;
    }
    Ok((aliases, dialect))
}

/// One named parameter binding for `sql!` (`name` or `name = expr`).
pub struct DialectBinding {
    /// Parameter name matching `:name`.
    pub name: syn::Ident,
    /// Value expression.
    pub expr: Expr,
}

impl Parse for DialectBinding {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let name: syn::Ident = input.parse()?;
        let expr = if input.parse::<Option<Token![=]>>()?.is_some() {
            input.parse::<Expr>()?
        } else {
            syn::parse_quote!(#name)
        };
        Ok(Self { name, expr })
    }
}

/// `sql!("SELECT ... :name ...", name = expr, ...)` input.
pub struct DialectInput {
    /// Neutral SQL template.
    pub sql: LitStr,
    /// Named placeholder bindings.
    pub bindings: Vec<DialectBinding>,
}

impl Parse for DialectInput {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let sql: LitStr = input.parse()?;
        let mut bindings = Vec::new();
        if input.parse::<Option<Token![,]>>()?.is_some() {
            let parse = List::<DialectBinding, Token![,]>::parse_terminated;
            let rest = parse(input)?;
            bindings.extend(rest);
        }
        Ok(Self { sql, bindings })
    }
}

/// One `name: Type` parameter declaration in `#[siderite::sql_query(...)]`.
pub struct ParamDecl {
    /// Method parameter name.
    pub name: syn::Ident,
    /// Method parameter type.
    pub ty: Type,
}

impl Parse for ParamDecl {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let name: syn::Ident = input.parse()?;
        input.parse::<Token![:]>()?;
        let ty: Type = input.parse()?;
        Ok(Self { name, ty })
    }
}

/// Attribute arguments of `#[siderite::sql_query(...)]`.
pub struct SqlQueryArgs {
    /// Optional `db` / `dbs` targets.
    pub aliases: Vec<LitStr>,
    /// True when `file = "path.sql"` replaces an inline SQL literal.
    pub is_file: bool,
    /// Inline SQL literal or `.sql` file path literal.
    pub source: LitStr,
    /// Parameter declarations in placeholder order.
    pub params: Vec<ParamDecl>,
}

impl Parse for SqlQueryArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut aliases = Vec::new();
        let mut seen_target = false;
        let mut is_file = false;
        let mut source = None;

        while input.peek(syn::Ident) && input.peek2(Token![=]) {
            let key: syn::Ident = input.parse()?;
            input.parse::<Token![=]>()?;
            if key == "db" {
                if seen_target {
                    return Err(syn::Error::new(
                        key.span(),
                        "duplicate `db` or `dbs` option",
                    ));
                }
                seen_target = true;
                aliases = vec![input.parse::<LitStr>()?];
            } else if key == "dbs" {
                if seen_target {
                    return Err(syn::Error::new(
                        key.span(),
                        "duplicate `db` or `dbs` option",
                    ));
                }
                seen_target = true;
                let inner;
                bracketed!(inner in input);
                let parse = List::<LitStr, Token![,]>::parse_terminated;
                let items = parse(&inner)?;
                let list: Vec<LitStr> = items.into_iter().collect();
                if list.is_empty() {
                    return Err(syn::Error::new(
                        key.span(),
                        "expected at least one alias in `dbs = [...]`",
                    ));
                }
                aliases = list;
            } else if key == "file" {
                is_file = true;
                source = Some(input.parse::<LitStr>()?);
                let _ = input.parse::<Option<Token![,]>>()?;
                break;
            } else {
                return Err(syn::Error::new(
                    key.span(),
                    "expected `db`, `dbs`, or `file`",
                ));
            }
            if input.parse::<Option<Token![,]>>()?.is_none() {
                break;
            }
        }
        let source = match source {
            Some(lit) => lit,
            None => {
                let lit: LitStr = input.parse()?;
                let _ = input.parse::<Option<Token![,]>>()?;
                lit
            }
        };
        let rest = List::<ParamDecl, Token![,]>::parse_terminated(input)?;
        Ok(Self {
            aliases,
            is_file,
            source,
            params: rest.into_iter().collect(),
        })
    }
}

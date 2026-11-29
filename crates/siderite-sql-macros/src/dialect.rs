//! Compile-time SQL placeholder scanning and `sql!` dialect translation.

use crate::input::DialectInput;
use proc_macro2::TokenStream;
use quote::quote;
use std::collections::{HashMap, HashSet};

/// Expand `sql!("... :id ...", id = expr, ...)`.
pub fn expand(input: TokenStream) -> TokenStream {
    match syn::parse2::<DialectInput>(input).and_then(expand_parsed) {
        Ok(tokens) => tokens,
        Err(err) => err.to_compile_error(),
    }
}

fn expand_parsed(input: DialectInput) -> syn::Result<TokenStream> {
    let raw = input.sql.value();
    let bad_sql = |msg| syn::Error::new(input.sql.span(), msg);
    let translated = translate(&raw).map_err(bad_sql)?;
    let mut provided = HashMap::new();
    for binding in &input.bindings {
        let name = binding.name.to_string();
        if provided.insert(name.clone(), &binding.expr).is_some() {
            return Err(syn::Error::new(
                binding.name.span(),
                format!("duplicate placeholder argument `{name}`"),
            ));
        }
    }
    let names = &translated.names;
    let known: HashSet<&str> = names.iter().map(String::as_str).collect();
    for binding in &input.bindings {
        let name = binding.name.to_string();
        if !known.contains(name.as_str()) {
            let reason = format!("no `:{name}` placeholder in SQL");
            let msg = format!("unused argument `{name}`: {reason}");
            return Err(syn::Error::new(binding.name.span(), msg));
        }
    }
    let mut ordered_exprs = Vec::with_capacity(translated.names.len());
    for name in &translated.names {
        let expr = provided.get(name).ok_or_else(|| {
            syn::Error::new(
                input.sql.span(),
                format!("missing argument for placeholder `:{name}`"),
            )
        })?;
        ordered_exprs.push(*expr);
    }
    let pg = &translated.postgres;
    let positional = &translated.positional;
    let order = &translated.order;
    Ok(quote! {
        ::siderite::orm::typed::DialectQuery::new(
            #pg,
            #positional,
            #positional,
            ::std::vec![
                #(::siderite::orm::typed::any_param(&(#ordered_exprs))),*
            ],
            &[#(#order),*],
        )
    })
}

/// Target SQL dialect for `*_unchecked!` scanning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// No `dialect = ...` specified; diagnose ambiguous tokens.
    Unspecified,
    /// SQLite (`?`, `?NNN`, no `#` comments or backslash escapes).
    Sqlite,
    /// PostgreSQL (`$n`, `E'...'`, `$$...$$`, JSONB operators).
    Postgres,
    /// MySQL (`?`, `#` comments, backslash string escapes).
    MySql,
}

/// Parse `dialect = "..."`.
pub fn parse_dialect(lit: &syn::LitStr) -> syn::Result<Dialect> {
    match lit.value().as_str() {
        "sqlite" => Ok(Dialect::Sqlite),
        "postgres" | "postgresql" => Ok(Dialect::Postgres),
        "mysql" => Ok(Dialect::MySql),
        other => Err(syn::Error::new(
            lit.span(),
            format!(
                "unknown dialect `{other}` (expected \"sqlite\", \
                 \"postgres\", or \"mysql\")"
            ),
        )),
    }
}

/// Result of translating neutral `:name` placeholders into dialect forms.
#[derive(Debug, PartialEq, Eq)]
pub struct Translated {
    pub postgres: String,
    pub positional: String,
    pub names: Vec<String>,
    pub order: Vec<usize>,
}

/// Translate neutral `:name` placeholders into `$1` (PostgreSQL) and `?`
/// (MySQL/SQLite), leaving strings, identifiers, comments, dollar-quotes
/// and `::casts` untouched.
///
/// # Errors
/// Non-portable backslash-escaped single quotes inside plain `'...'`.
pub fn translate(sql: &str) -> Result<Translated, String> {
    let bytes = sql.as_bytes();
    let mut postgres = String::with_capacity(sql.len());
    let mut positional = String::with_capacity(sql.len());
    let mut names: Vec<String> = Vec::new();
    let mut by_name: HashMap<String, usize> = HashMap::new();
    let mut order = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let d = Dialect::Unspecified;
        if let Some(end) = skip_non_code(bytes, i, d, true)? {
            let chunk = &sql[i..end];
            postgres.push_str(chunk);
            positional.push_str(chunk);
            i = end;
            continue;
        }
        let prev = i.checked_sub(1).and_then(|p| bytes.get(p)).copied();
        let next = bytes.get(i + 1).copied();
        let ident_before = prev.is_some_and(is_ident_cont);
        let has_num = next.is_some_and(|b| b.is_ascii_digit());
        if bytes[i] == b'$' && !ident_before && has_num {
            let msg = "native `$n` placeholder cannot be used in `sql!`; use \
                       `:name`";
            return Err(msg.into());
        }
        let is_pair = prev == Some(b'?');
        let json_q = is_pair || matches!(next, Some(b'?' | b'|' | b'&'));
        if bytes[i] == b'?' && !json_q {
            let msg = "native `?` placeholder cannot be used in `sql!`; use \
                       `:name`";
            return Err(msg.into());
        }
        if bytes[i] == b':'
            && prev != Some(b':')
            && bytes.get(i + 1).is_some_and(|b| is_ident_start(*b))
        {
            let mut end = i + 2;
            while bytes.get(end).is_some_and(|b| is_ident_cont(*b)) {
                end += 1;
            }
            let name = &sql[i + 1..end];
            let idx = *by_name.entry(name.to_owned()).or_insert_with(|| {
                let next = names.len();
                names.push(name.to_owned());
                next
            });
            use std::fmt::Write;
            let _ = write!(postgres, "${}", idx + 1);
            positional.push('?');
            order.push(idx);
            i = end;
            continue;
        }
        let ch = sql[i..].chars().next().unwrap_or('\0');
        postgres.push(ch);
        positional.push(ch);
        i += ch.len_utf8();
    }
    Ok(Translated {
        postgres,
        positional,
        names,
        order,
    })
}

/// Count SQL placeholders for `*_unchecked!` arity verification.
pub fn count_placeholders(
    sql: &str,
    // Target dialect hint.
    dialect: Dialect,
) -> Result<usize, String> {
    let bytes = sql.as_bytes();
    let mut max_dollar = 0usize;
    let mut saw_dollar = false;
    let mut q_max = 0usize;
    let mut saw_q = false;
    let mut i = 0;

    while i < bytes.len() {
        let strict = dialect == Dialect::Unspecified;
        if let Some(end) = skip_non_code(bytes, i, dialect, strict)? {
            i = end;
            continue;
        }
        if dialect == Dialect::Unspecified && bytes[i] == b'#' {
            let msg = "ambiguous `#` token (PostgreSQL JSON operator vs MySQL \
                       comment); pass `dialect = \"postgres\"` or \
                       `dialect = \"mysql\"`";
            return Err(msg.into());
        }
        let prev = i.checked_sub(1).and_then(|p| bytes.get(p)).copied();
        let ident_before = prev.is_some_and(is_ident_cont);
        if bytes[i] == b'$' && !ident_before && dialect != Dialect::MySql {
            let mut end = i + 1;
            while bytes.get(end).is_some_and(u8::is_ascii_digit) {
                end += 1;
            }
            if end > i + 1
                && let Ok(n) = sql[i + 1..end].parse::<usize>()
            {
                saw_dollar = true;
                max_dollar = max_dollar.max(n);
                i = end;
                continue;
            }
        }
        if bytes[i] == b'?' && dialect != Dialect::Postgres {
            if matches!(dialect, Dialect::Sqlite | Dialect::Unspecified) {
                let mut digits_end = i + 1;
                while bytes.get(digits_end).is_some_and(u8::is_ascii_digit) {
                    digits_end += 1;
                }
                if digits_end > i + 1
                    && let Ok(n) = sql[i + 1..digits_end].parse::<usize>()
                    && n > 0
                {
                    saw_q = true;
                    q_max = q_max.max(n);
                    i = digits_end;
                    continue;
                }
            }
            let prev = i.checked_sub(1).and_then(|p| bytes.get(p)).copied();
            let next = bytes.get(i + 1).copied();
            let is_pair = prev == Some(b'?');
            let has_pair = matches!(next, Some(b'?' | b'|' | b'&'));
            if dialect == Dialect::Unspecified && (is_pair || has_pair) {
                let msg = "PostgreSQL JSON operator (`?|`, `?&`, `??`) \
                           requires `dialect = \"postgres\"`";
                return Err(msg.into());
            }
            let is_unspec = dialect == Dialect::Unspecified;
            if is_unspec && looks_like_pg_json_q(bytes, i) {
                let msg = "ambiguous `?` (placeholder vs PostgreSQL JSON \
                           operator); pass `dialect = \"postgres\"`, \
                           \"sqlite\", or \"mysql\"";
                return Err(msg.into());
            }
            saw_q = true;
            q_max += 1;
        }
        i += 1;
    }
    if dialect == Dialect::Unspecified && saw_dollar && saw_q {
        return Err("ambiguous mix of `$n` and `?` placeholders; pass \
             `dialect = \"...\"`"
            .into());
    }
    Ok(if saw_dollar { max_dollar } else { q_max })
}

fn looks_like_pg_json_q(bytes: &[u8], q_pos: usize) -> bool {
    let mut after = q_pos + 1;
    while after < bytes.len() && bytes[after].is_ascii_whitespace() {
        after += 1;
    }
    if bytes.get(after) == Some(&b'\'') {
        return true;
    }
    if q_pos > 0 {
        let mut before = q_pos;
        while before > 0 && bytes[before - 1].is_ascii_whitespace() {
            before -= 1;
        }
        let delim = before
            .checked_sub(1)
            .and_then(|idx| bytes.get(idx))
            .copied();
        if matches!(delim, Some(b')' | b']' | b'\'' | b'"')) {
            return true;
        }
    }
    false
}

fn skip_non_code(
    bytes: &[u8],
    start: usize,
    dialect: Dialect,
    // Reject ambiguous `\'` inside plain quotes.
    strict_quotes: bool,
) -> Result<Option<usize>, String> {
    let b = bytes[start];
    let next = bytes.get(start + 1).copied();
    let ident_before = start > 0 && is_ident_cont(bytes[start - 1]);
    let is_e_str = matches!(b, b'e' | b'E') && next == Some(b'\'');
    if dialect != Dialect::MySql && is_e_str && !ident_before {
        return Ok(Some(skip_escaped_quoted(bytes, start + 1, b'\'')));
    }
    match (b, next) {
        (b'\'' | b'"', _) if dialect == Dialect::MySql => {
            Ok(Some(skip_escaped_quoted(bytes, start, b)))
        }
        (b'\'' | b'"' | b'`', _) => {
            let end = skip_quoted(bytes, start, strict_quotes && b != b'`')?;
            Ok(Some(end))
        }
        (b'[', _) if dialect == Dialect::Sqlite => {
            let end = skip_bracket_ident(bytes, start + 1);
            Ok(Some(end))
        }
        (b'-', Some(b'-'))
            if dialect != Dialect::MySql
                || bytes.get(start + 2).is_none_or(u8::is_ascii_whitespace) =>
        {
            Ok(Some(skip_line(bytes, start + 2)))
        }
        (b'#', _) if dialect == Dialect::MySql => {
            let end = skip_line(bytes, start + 1);
            Ok(Some(end))
        }
        (b'/', Some(b'*')) => Ok(Some(skip_block_comment(bytes, start + 2))),
        (b'$', _) if dialect != Dialect::MySql => {
            let end = skip_dollar_quote(bytes, start);
            Ok(end)
        }
        _ => Ok(None),
    }
}

fn skip_bracket_ident(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        if bytes[i] == b']' {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn skip_escaped_quoted(bytes: &[u8], start: usize, quote: u8) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        let doubled = bytes[i] == quote && bytes.get(i + 1) == Some(&quote);
        if bytes[i] == b'\\' || doubled {
            i += 2;
        } else if bytes[i] == quote {
            return i + 1;
        } else {
            i += 1;
        }
    }
    bytes.len()
}

fn skip_quoted(
    bytes: &[u8],
    start: usize,
    // Reject ambiguous `\'` / `\"` inside `'...'` / `"..."`.
    reject_backslash_quote: bool,
) -> Result<usize, String> {
    let quote = bytes[start];
    let mut i = start + 1;
    let mut backslashes = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            backslashes += 1;
            i += 1;
            continue;
        }
        if bytes[i] == quote {
            if reject_backslash_quote && backslashes % 2 == 1 {
                let msg = "backslash-escaped quote inside `'...'` / `\"...\"` \
                           is not portable; use `''` or `dialect = \"mysql\"`";
                return Err(msg.into());
            }
            if bytes.get(i + 1) == Some(&quote) {
                backslashes = 0;
                i += 2;
                continue;
            }
            return Ok(i + 1);
        }
        backslashes = 0;
        i += 1;
    }
    Ok(bytes.len())
}

fn skip_line(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn skip_block_comment(bytes: &[u8], mut i: usize) -> usize {
    let mut depth = 1usize;
    while i + 1 < bytes.len() {
        if bytes[i] == b'/' && bytes[i + 1] == b'*' {
            depth += 1;
            i += 2;
        } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return i;
            }
        } else {
            i += 1;
        }
    }
    bytes.len()
}

fn skip_dollar_quote(bytes: &[u8], start: usize) -> Option<usize> {
    let mut end = start + 1;
    if bytes
        .get(end)
        .is_some_and(|b| !is_ident_start(*b) && *b != b'$')
    {
        return None;
    }
    while end < bytes.len() {
        if bytes[end] == b'$' {
            let tag = &bytes[start..=end];
            if let Some(pos) = find_subslice(bytes, end + 1, tag) {
                return Some(pos + tag.len());
            }
            return Some(bytes.len());
        }
        if !is_ident_cont(bytes[end]) {
            return None;
        }
        end += 1;
    }
    None
}

fn find_subslice(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    bytes
        .get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|offset| from + offset)
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

#[cfg(test)]
mod tests {
    use super::{Dialect, count_placeholders, translate};

    #[test]
    fn translates_placeholders_and_preserves_casts_and_literals() {
        let sql = "SELECT ':skip', a::int, :id::text, $$:quoted$$, \
                   payload #>> '{a}', E'x\\'y' \
                   FROM t WHERE (id = :id OR tag = :tag) -- :comment";
        let got = translate(sql).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            got.postgres,
            "SELECT ':skip', a::int, $1::text, $$:quoted$$, \
             payload #>> '{a}', E'x\\'y' \
             FROM t WHERE (id = $1 OR tag = $2) -- :comment"
        );
        assert_eq!(
            got.positional,
            "SELECT ':skip', a::int, ?::text, $$:quoted$$, \
             payload #>> '{a}', E'x\\'y' \
             FROM t WHERE (id = ? OR tag = ?) -- :comment"
        );
        assert_eq!(got.names, ["id", "tag"]);
        assert_eq!(got.order, [0, 0, 1]);
        assert!(translate("SELECT '\\':id'").is_err());
        assert!(translate("SELECT $1, :id").is_err());
        assert!(translate("SELECT ?, :id").is_err());
    }

    #[test]
    fn counts_placeholders_across_dialects_and_rejects_ambiguity() {
        let u = Dialect::Unspecified;
        assert_eq!(
            count_placeholders("SELECT '?' FROM t WHERE id = ?", u),
            Ok(1)
        );
        assert_eq!(
            count_placeholders("SELECT ?5, ?2, ?", Dialect::Sqlite),
            Ok(6)
        );
        assert_eq!(count_placeholders("SELECT ?5, ?2, ?", u), Ok(6));
        let pg_q = "SELECT data ? 'k' FROM t WHERE id = $1";
        assert_eq!(count_placeholders(pg_q, Dialect::Postgres), Ok(1));
        let pg_q0 = "SELECT data ? 'k' FROM t";
        assert_eq!(count_placeholders(pg_q0, Dialect::Postgres), Ok(0));
        let pg_bs = "SELECT 'x\\' FROM t WHERE id = $1";
        assert_eq!(count_placeholders(pg_bs, Dialect::Postgres), Ok(1));
        let my_sql = "SELECT 'it\\'s' FROM t WHERE id = ? # ?";
        assert_eq!(count_placeholders(my_sql, Dialect::MySql), Ok(1));
        assert!(count_placeholders("SELECT data ? 'k' FROM t", u).is_err());
        assert!(count_placeholders("SELECT 1 # comment", u).is_err());
        let my_amb = "SELECT 'it\\'s' WHERE id = ?";
        assert!(count_placeholders(my_amb, u).is_err());
        assert!(count_placeholders("SELECT $1 AND ?", u).is_err());
        assert_eq!(count_placeholders("SELECT 1--?", Dialect::MySql), Ok(1));
        assert_eq!(count_placeholders("SELECT 1-- ?", Dialect::MySql), Ok(0));
        assert_eq!(count_placeholders("SELECT ?|1", Dialect::Sqlite), Ok(1));
        assert_eq!(count_placeholders("SELECT ?|1", Dialect::MySql), Ok(1));
    }
}

//! Rewrite raw-SQL placeholders for the backend [`any`](super) connected.
//!
//! Compiled plans never come through here. The scan skips strings,
//! comments, identifiers and dollar quotes, so a `?` inside them stays
//! text. On PostgreSQL, `@?`, `?|` and `?&` stay operators. A bare `?`
//! there is a placeholder when the statement has no `$n`.

use siderite_orm::{BackendKind, OrmError, QueryError, Value};
use std::borrow::Cow;

/// SQL and binds after an optional rewrite.
pub(super) struct RawSql<'a> {
    pub(super) sql: Cow<'a, str>,
    pub(super) params: Vec<Value>,
}

/// Adapt `sql` to `kind`.
///
/// `?` becomes `$1`, `$2`, ... on PostgreSQL. `$n` becomes `?` on
/// SQLite and MySQL, and the binds are reordered to match. A statement
/// that needs no change keeps `sql`'s buffer.
///
/// # Errors
/// [`QueryError::InvalidPlan`] when the placeholders and `params` do
/// not agree, or when both forms appear on SQLite or MySQL.
pub(super) fn rewrite<'a>(
    kind: BackendKind,
    sql: &'a str,
    params: Vec<Value>,
) -> Result<RawSql<'a>, OrmError> {
    let bytes = sql.as_bytes();
    if !bytes.contains(&b'?') && !bytes.contains(&b'$') {
        return Ok(unchanged(sql, params));
    }
    apply(kind, sql, params, scan(sql, kind)?)
}

fn unchanged(sql: &str, params: Vec<Value>) -> RawSql<'_> {
    RawSql {
        sql: Cow::Borrowed(sql),
        params,
    }
}

fn apply<'a>(
    kind: BackendKind,
    sql: &'a str,
    params: Vec<Value>,
    found: Found,
) -> Result<RawSql<'a>, OrmError> {
    let questions = !found.questions.is_empty();
    let dollars = !found.dollars.is_empty();
    let on_sqlite = kind == BackendKind::Sqlite;
    let sqlite_numbered = found.numbered && on_sqlite && !dollars;
    if found.numbered && !sqlite_numbered {
        return Err(invalid(
            "numbered `?NNN` placeholders are not rewritten; use `?` or `$n`",
        ));
    }
    if sqlite_numbered {
        return Ok(unchanged(sql, params));
    }
    if questions && dollars {
        if kind == BackendKind::Postgres {
            return Ok(unchanged(sql, params));
        }
        return Err(invalid(
            "raw SQL mixes `?` and `$n` placeholders; use one form",
        ));
    }
    if questions && kind == BackendKind::Postgres {
        return rewrite_questions(sql, params, &found.questions);
    }
    if dollars && kind != BackendKind::Postgres {
        return rewrite_dollars(sql, params, &found.dollars);
    }
    Ok(unchanged(sql, params))
}

fn rewrite_questions<'a>(
    sql: &'a str,
    params: Vec<Value>,
    questions: &[usize],
) -> Result<RawSql<'a>, OrmError> {
    if questions.len() != params.len() {
        return Err(question_count(questions.len(), params.len()));
    }
    let mut out = String::with_capacity(sql.len() + questions.len());
    let mut cursor = 0usize;
    for (index, at) in questions.iter().copied().enumerate() {
        out.push_str(&sql[cursor..at]);
        out.push('$');
        push_usize(&mut out, index + 1);
        cursor = at + 1;
    }
    out.push_str(&sql[cursor..]);
    Ok(RawSql {
        sql: Cow::Owned(out),
        params,
    })
}

fn rewrite_dollars<'a>(
    sql: &'a str,
    params: Vec<Value>,
    dollars: &[Dollar],
) -> Result<RawSql<'a>, OrmError> {
    let bound = reorder(params, dollars)?;
    let mut out = String::with_capacity(sql.len());
    let mut cursor = 0usize;
    for dollar in dollars {
        out.push_str(&sql[cursor..dollar.at]);
        out.push('?');
        cursor = dollar.end;
    }
    out.push_str(&sql[cursor..]);
    Ok(RawSql {
        sql: Cow::Owned(out),
        params: bound,
    })
}

/// Reordered binds, or why they do not match the placeholders.
type Binds = Result<Vec<Value>, OrmError>;

/// Binds in `?` order for `dollars`.
///
/// Every parameter must be referenced, as PostgreSQL requires, so a
/// statement fails the same way on every engine. `$1..$n` used once each
/// in order moves `params` without cloning.
fn reorder(params: Vec<Value>, dollars: &[Dollar]) -> Binds {
    let mut used = vec![false; params.len()];
    for dollar in dollars {
        let slot = dollar.n.checked_sub(1).and_then(|at| used.get_mut(at));
        let Some(slot) = slot else {
            return Err(dollar_range(dollar.n, params.len()));
        };
        *slot = true;
    }
    if let Some(at) = used.iter().position(|seen| !seen) {
        return Err(dollar_unused(at + 1, params.len()));
    }
    let sequential = dollars.iter().zip(1..).all(|(dollar, n)| dollar.n == n);
    let in_order = sequential && dollars.len() == params.len();
    if in_order {
        return Ok(params);
    }
    // Every `n` was range-checked above.
    let pick = |dollar: &Dollar| params.get(dollar.n - 1).cloned();
    Ok(dollars.iter().filter_map(pick).collect())
}

fn question_count(found: usize, given: usize) -> OrmError {
    let mut message = format!("raw SQL has {found} `?` placeholders");
    let rest = format!(" and {given} parameters");
    message.push_str(&rest);
    message.push_str(
        "; a bare `?` is a placeholder (use jsonb_exists for the \
         JSON exists operator)",
    );
    invalid(message)
}

fn dollar_range(index: usize, len: usize) -> OrmError {
    if index == 0 {
        return invalid("raw SQL placeholder `$0` is not valid");
    }
    invalid(format!(
        "raw SQL placeholder `${index}` is outside the {len} bound \
         parameters"
    ))
}

fn dollar_unused(index: usize, len: usize) -> OrmError {
    invalid(format!(
        "raw SQL never uses `${index}` of its {len} bound parameters"
    ))
}

fn invalid(message: impl Into<String>) -> OrmError {
    QueryError::InvalidPlan(message.into()).into()
}

fn push_usize(out: &mut String, mut n: usize) {
    let mut digits = [0u8; 20];
    let mut used = 0usize;
    while n > 0 {
        digits[used] = b'0' + (n % 10) as u8;
        used += 1;
        n /= 10;
    }
    while used > 0 {
        used -= 1;
        out.push(char::from(digits[used]));
    }
}

struct Dollar {
    at: usize,
    end: usize,
    n: usize,
}

struct Found {
    questions: Vec<usize>,
    dollars: Vec<Dollar>,
    numbered: bool,
}

fn scan(sql: &str, kind: BackendKind) -> Result<Found, OrmError> {
    let bytes = sql.as_bytes();
    let mut found = Found {
        questions: Vec::new(),
        dollars: Vec::new(),
        numbered: false,
    };
    let postgres = kind == BackendKind::Postgres;
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some(end) = skip_non_code(bytes, i, kind)? {
            i = end;
            continue;
        }
        if bytes[i] == b'?' {
            i = take_question(bytes, i, &mut found, postgres);
            continue;
        }
        if bytes[i] == b'$'
            && let Some(dollar) = take_dollar(sql, i)
        {
            i = dollar.end;
            found.dollars.push(dollar);
            continue;
        }
        i += 1;
    }
    Ok(found)
}

/// Advance past one `?`, recording a placeholder when it is one.
fn take_question(bytes: &[u8], at: usize, out: &mut Found, pg: bool) -> usize {
    let next = bytes.get(at + 1).copied();
    if pg {
        // `@?` is one jsonpath operator. `?|` and `?&` are too; `?||` is not.
        if at > 0 && bytes[at - 1] == b'@' {
            return at + 1;
        }
        let third = bytes.get(at + 2).copied();
        let pair = matches!(next, Some(b'|' | b'&'));
        let longer = matches!(third, Some(b'|' | b'&'));
        if pair && !longer {
            return at + 2;
        }
    }
    if next.is_some_and(|byte| byte.is_ascii_digit()) {
        out.numbered = true;
        return skip_digits(bytes, at + 1);
    }
    out.questions.push(at);
    at + 1
}

fn take_dollar(sql: &str, at: usize) -> Option<Dollar> {
    let bytes = sql.as_bytes();
    let glued = at > 0 && is_ident_cont(bytes[at - 1]);
    let digit = bytes.get(at + 1).is_some_and(|b| b.is_ascii_digit());
    if glued || !digit {
        return None;
    }
    let end = skip_digits(bytes, at + 1);
    let n = sql[at + 1..end].parse().ok()?;
    Some(Dollar { at, end, n })
}

fn skip_digits(bytes: &[u8], mut i: usize) -> usize {
    while bytes.get(i).is_some_and(|byte| byte.is_ascii_digit()) {
        i += 1;
    }
    i
}

type Skip = Result<Option<usize>, OrmError>;

fn skip_non_code(bytes: &[u8], start: usize, kind: BackendKind) -> Skip {
    let b = bytes[start];
    let next = bytes.get(start + 1).copied();
    let ident_before = start > 0 && is_ident_cont(bytes[start - 1]);
    let mysql = kind == BackendKind::MySql;
    let postgres = kind == BackendKind::Postgres;
    let sqlite = kind == BackendKind::Sqlite;
    let executable = mysql && mysql_executable(bytes, start);
    // `E'...'` is an escape string on PostgreSQL only. SQLite tokenizes
    // the `E` as an identifier and the quote as an ordinary string.
    let escaped = postgres && matches!(b, b'e' | b'E') && next == Some(b'\'');
    if escaped && !ident_before {
        let end = skip_escaped(bytes, start + 1, b'\'');
        return Ok(Some(end));
    }
    match (b, next) {
        (b'\'' | b'"' | b'`', _) if mysql => to(skip_escaped(bytes, start, b)),
        (b'\'' | b'"', _) => Ok(Some(skip_standard(bytes, start))),
        (b'`', _) if sqlite => Ok(Some(skip_standard(bytes, start))),
        (b'[', _) if sqlite => Ok(Some(skip_bracket(bytes, start + 1))),
        (b'-', Some(b'-')) if line_comment(bytes, start, kind) => {
            Ok(Some(skip_line(bytes, start + 2)))
        }
        (b'#', _) if mysql => Ok(Some(skip_line(bytes, start + 1))),
        (b'/', Some(b'*')) if executable => Ok(None),
        (b'/', Some(b'*')) => Ok(Some(skip_block(bytes, start + 2, !mysql))),
        (b'$', _) if !mysql => Ok(skip_dollar_quote(bytes, start)),
        _ => Ok(None),
    }
}

/// MySQL runs `/*! ... */` and `/*!12345 ... */` when the server is new
/// enough.
fn mysql_executable(bytes: &[u8], start: usize) -> bool {
    bytes.get(start + 2) == Some(&b'!')
}

fn to(end: usize) -> Skip {
    Ok(Some(end))
}

/// MySQL treats `--` as a comment only when whitespace follows it.
fn line_comment(bytes: &[u8], start: usize, kind: BackendKind) -> bool {
    if kind == BackendKind::MySql {
        let next = bytes.get(start + 2);
        return next.is_none_or(|byte| byte.is_ascii_whitespace());
    }
    true
}

fn skip_escaped(bytes: &[u8], start: usize, quote: u8) -> usize {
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

/// Quote that ends on an undoubled delimiter. `\` is an ordinary byte.
fn skip_standard(bytes: &[u8], start: usize) -> usize {
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == quote {
            if bytes.get(i + 1) == Some(&quote) {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn skip_bracket(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        if bytes[i] == b']' {
            if bytes.get(i + 1) == Some(&b']') {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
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

fn skip_block(bytes: &[u8], mut i: usize, nest: bool) -> usize {
    if !nest {
        while i + 1 < bytes.len() {
            if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                return i + 2;
            }
            i += 1;
        }
        return bytes.len();
    }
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
            if let Some(pos) = find_slice(bytes, end + 1, tag) {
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

fn find_slice(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    bytes
        .get(from..)?
        .windows(needle.len())
        .position(|window| window == needle)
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
    #![allow(clippy::unwrap_used)]

    use super::{rewrite, unchanged};
    use siderite_orm::BackendKind::{MySql, Postgres, Sqlite};
    use siderite_orm::{BackendKind, OrmError, QueryError, Value};
    use std::borrow::Cow;

    fn ints(values: &[i64]) -> Vec<Value> {
        values.iter().copied().map(Value::Int).collect()
    }

    fn run(
        kind: BackendKind,
        sql: &str,
        values: &[i64],
    ) -> Result<(String, bool, Vec<i64>), OrmError> {
        let raw = rewrite(kind, sql, ints(values))?;
        let borrowed = matches!(raw.sql, Cow::Borrowed(_));
        let nums = raw
            .params
            .iter()
            .map(|value| match value {
                Value::Int(n) => *n,
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        Ok((raw.sql.into_owned(), borrowed, nums))
    }

    fn plan_error(kind: BackendKind, sql: &str, values: &[i64]) -> String {
        let err = run(kind, sql, values).unwrap_err();
        match err {
            OrmError::Query(QueryError::InvalidPlan(message)) => message,
            other => panic!("unexpected {other}"),
        }
    }

    #[test]
    fn leaves_text_comments_and_operators_alone() {
        let pg = Postgres;
        let cases = [
            "SELECT '?' ",
            "SELECT 'it''s ?' ",
            "SELECT E'x\\'?' ",
            "SELECT $$ ? $$",
            "SELECT $q$ ? $q$",
            "SELECT 1 -- ?\n",
            "SELECT /* ? */ 1",
            "SELECT /* /* */ ? */ 1",
            "SELECT data ?| tags",
            "SELECT data ?& tags",
            "SELECT col$1",
            "SELECT 1",
        ];
        for sql in cases {
            let (out, borrowed, params) = run(pg, sql, &[]).unwrap();
            assert_eq!(out, sql, "{sql}");
            assert!(borrowed, "{sql}");
            assert!(params.is_empty(), "{sql}");
        }
    }

    #[test]
    fn rewrites_question_marks_for_postgres() {
        let sql = "SELECT ?::int, '?' WHERE id = ? -- ?";
        let got = run(Postgres, sql, &[3, 4]);
        let (out, borrowed, params) = got.unwrap();
        assert!(!borrowed);
        assert_eq!(out, "SELECT $1::int, '?' WHERE id = $2 -- ?");
        assert_eq!(params, [3, 4]);
    }

    #[test]
    fn reorders_dollar_placeholders_for_mysql_and_sqlite() {
        let sql = "SELECT $2, $1, $1";
        for kind in [MySql, Sqlite] {
            let got = run(kind, sql, &[10, 20]);
            let (out, borrowed, params) = got.unwrap();
            assert!(!borrowed);
            assert_eq!(out, "SELECT ?, ?, ?");
            assert_eq!(params, [20, 10, 10]);
        }
    }

    #[test]
    fn passes_native_placeholders_through() {
        let native = run(Postgres, "SELECT $2, $1", &[10, 20]);
        let (pg, borrowed, params) = native.unwrap();
        assert!(borrowed);
        assert_eq!(pg, "SELECT $2, $1");
        assert_eq!(params, [10, 20]);
        let mine = run(MySql, "SELECT ?, ?", &[1, 2]);
        let (my, borrowed, _) = mine.unwrap();
        assert!(borrowed);
        assert_eq!(my, "SELECT ?, ?");
        let numbered = run(Sqlite, "SELECT ?1, ?", &[1]);
        let (lite, borrowed, _) = numbered.unwrap();
        assert!(borrowed);
        assert_eq!(lite, "SELECT ?1, ?");
    }

    #[test]
    fn postgres_keeps_json_question_beside_dollar_placeholders() {
        let sql = "SELECT $1::jsonb ? 'a'";
        let got = run(Postgres, sql, &[1]);
        let (out, borrowed, params) = got.unwrap();
        assert!(borrowed);
        assert_eq!(out, sql);
        assert_eq!(params, [1]);
        let message = plan_error(MySql, sql, &[1]);
        assert!(message.contains("mixes"), "{message}");
    }

    #[test]
    fn rejects_counts_that_do_not_match() {
        let pg = plan_error(Postgres, "SELECT ?", &[]);
        assert!(pg.contains("jsonb_exists"), "{pg}");
        let range = plan_error(Sqlite, "SELECT $3", &[1, 2]);
        assert!(range.contains("$3"), "{range}");
        let zero = plan_error(MySql, "SELECT $0", &[]);
        assert!(zero.contains("$0"), "{zero}");
        let numbered = plan_error(Postgres, "SELECT ?1", &[1]);
        assert!(numbered.contains("?NNN"), "{numbered}");
    }

    #[test]
    fn rejects_dollar_parameters_the_statement_never_uses() {
        for kind in [MySql, Sqlite] {
            let skipped = plan_error(kind, "SELECT $2", &[1, 2]);
            assert!(skipped.contains("`$1`"), "{skipped}");
            let extra = plan_error(kind, "SELECT $1", &[1, 2]);
            assert!(extra.contains("`$2`"), "{extra}");
        }
    }

    #[test]
    fn in_order_dollars_keep_every_bind() {
        let got = run(Sqlite, "SELECT $1, $2, $3", &[4, 5, 6]);
        let (out, _, params) = got.unwrap();
        assert_eq!(out, "SELECT ?, ?, ?");
        assert_eq!(params, [4, 5, 6]);
    }

    #[test]
    fn mysql_comments_hide_placeholders_postgres_does_not() {
        let got = run(MySql, "SELECT $1 # $2", &[7]);
        let (out, _, params) = got.unwrap();
        assert_eq!(out, "SELECT ? # $2");
        assert_eq!(params, [7]);
        let hash = plan_error(Postgres, "SELECT 1 # ?", &[]);
        assert!(hash.contains("1 `?`"), "{hash}");
        let mysql_line = plan_error(MySql, "SELECT $1--?", &[1]);
        assert!(mysql_line.contains("mixes"), "{mysql_line}");
        let spaced = run(MySql, "SELECT $1-- ?", &[4]);
        let (out, borrowed, _) = spaced.unwrap();
        assert!(!borrowed);
        assert_eq!(out, "SELECT ?-- ?");
        let dashed = run(Postgres, "SELECT 1--?", &[]);
        let (out, borrowed, _) = dashed.unwrap();
        assert!(borrowed);
        assert_eq!(out, "SELECT 1--?");
    }

    #[test]
    fn mysql_backslash_strings_hide_dollars() {
        let sql = "SELECT 'it\\'s $1'";
        let got = run(MySql, sql, &[]);
        let (out, borrowed, params) = got.unwrap();
        assert!(borrowed, "{out}");
        assert_eq!(out, sql);
        assert!(params.is_empty());
        // `\` is literal on PostgreSQL, so the `?` after the closer is a bind.
        let sql = "SELECT 'C:\\temp\\' , ?";
        let (out, _, params) = run(Postgres, sql, &[1]).unwrap();
        assert_eq!(out, "SELECT 'C:\\temp\\' , $1");
        assert_eq!(params, [1]);
        let (lite, _, params) = run(Sqlite, sql, &[1]).unwrap();
        assert_eq!(lite, sql);
        assert_eq!(params, [1]);
    }

    #[test]
    fn postgres_at_question_is_the_jsonpath_operator() {
        let sql = "SELECT data @? '$.a'";
        let (out, borrowed, params) = run(Postgres, sql, &[]).unwrap();
        assert!(borrowed, "{out}");
        assert_eq!(out, sql);
        assert!(params.is_empty());
        let both = "SELECT data @? '$.a' AND id = ?";
        let (out, _, params) = run(Postgres, both, &[3]).unwrap();
        assert_eq!(out, "SELECT data @? '$.a' AND id = $1");
        assert_eq!(params, [3]);
    }

    #[test]
    fn question_bar_is_a_placeholder_except_the_postgres_operator() {
        let mixed = "SELECT name LIKE ?||'%' AND id = $1";
        let err = plan_error(Sqlite, mixed, &[1, 7]);
        assert!(err.contains("mixes"), "{err}");
        let bits = "SELECT flags = ?&mask AND id = $1";
        let err = plan_error(MySql, bits, &[1, 7]);
        assert!(err.contains("mixes"), "{err}");
        let kept = "SELECT data ?| tags AND id = $1";
        let (out, borrowed, params) = run(Postgres, kept, &[4]).unwrap();
        assert!(borrowed, "{out}");
        assert_eq!(out, kept);
        assert_eq!(params, [4]);
        let concat = "SELECT ?||'%'";
        let (out, _, params) = run(Postgres, concat, &[1]).unwrap();
        assert_eq!(out, "SELECT $1||'%'");
        assert_eq!(params, [1]);
    }

    #[test]
    fn mysql_block_comments_do_not_nest() {
        let got = run(MySql, "SELECT /* note /* */ $1", &[7]);
        let (out, _, params) = got.unwrap();
        assert_eq!(out, "SELECT /* note /* */ ?");
        assert_eq!(params, [7]);
        let exec = run(MySql, "SELECT /*! $1 */", &[7]).unwrap();
        assert_eq!(exec.0, "SELECT /*! ? */");
        assert_eq!(exec.2, [7]);
        let versioned = run(MySql, "SELECT /*!50700 $1 */", &[7]);
        let (out, _, params) = versioned.unwrap();
        assert_eq!(out, "SELECT /*!50700 ? */");
        assert_eq!(params, [7]);
        let nested = "SELECT /* note /* $1 */ 1";
        let (out, borrowed, _) = run(Postgres, nested, &[]).unwrap();
        assert!(borrowed, "{out}");
        assert_eq!(out, nested);
    }

    #[test]
    fn sqlite_identifiers_keep_placeholders_inside_them() {
        let bracket = "SELECT [a]] $1] FROM t WHERE id = $1";
        let (out, _, params) = run(Sqlite, bracket, &[5]).unwrap();
        assert_eq!(out, "SELECT [a]] $1] FROM t WHERE id = ?");
        assert_eq!(params, [5]);
        let tick = "SELECT `a`` $1` FROM t WHERE id = $1";
        let (out, _, params) = run(Sqlite, tick, &[3]).unwrap();
        assert_eq!(out, "SELECT `a`` $1` FROM t WHERE id = ?");
        assert_eq!(params, [3]);
    }

    #[test]
    fn escape_strings_and_backticks_follow_the_dialect() {
        let sql = "SELECT E'foo\\' , $1";
        let (out, borrowed, params) = run(Sqlite, sql, &[4]).unwrap();
        assert!(!borrowed, "{out}");
        assert_eq!(out, "SELECT E'foo\\' , ?");
        assert_eq!(params, [4]);
        let pg = run(Postgres, sql, &[4]).unwrap();
        assert!(pg.1, "{}", pg.0);
        assert_eq!(pg.0, sql);
        assert_eq!(pg.2, [4]);
        let mysql = "SELECT `a\\` $1`";
        let (out, borrowed, params) = run(MySql, mysql, &[]).unwrap();
        assert!(borrowed, "{out}");
        assert_eq!(out, mysql);
        assert!(params.is_empty());
        let (out, _, params) = run(Postgres, "SELECT `?`", &[1]).unwrap();
        assert_eq!(out, "SELECT `$1`");
        assert_eq!(params, [1]);
    }

    #[test]
    fn unchanged_borrows_when_nothing_to_scan() {
        let raw = unchanged("SELECT 1", ints(&[1]));
        assert!(matches!(raw.sql, Cow::Borrowed(_)));
    }
}

//! Running statements on a connection: binding, stepping, decoding, and
//! where the work runs ([`Dispatch`]).
//!
//! Statement semantics follow SQLx's SQLite driver, so both backends answer
//! the same SQL the same way:
//!
//! - SQL holding several statements runs all of them. Anonymous `?`
//!   parameters are numbered across the statements; `?NNN` and `$NNN` name
//!   an absolute position. Missing parameters bind `NULL` and surplus ones
//!   are ignored.
//! - Every statement is stepped to the end, rows and all. The affected-row
//!   count is the sum of `sqlite3_changes()` after each statement that can
//!   write; a read-only statement counts zero (it does not reset
//!   `sqlite3_changes()`, which would repeat the previous write's count).
//! - Fetched rows share the column header of the first row.
//! - Cells decode by storage class: `INTEGER` to [`Value::Int`], `REAL` to
//!   [`Value::Float`], `TEXT` to [`Value::Text`], `BLOB` to
//!   [`Value::Bytes`], `NULL` to [`Value::Null`].

use super::error;
use super::pool::Lease;
use super::{Dispatch, Res};
use crate::results::{affected_result, returning_result};
use crate::sqlite::param::Stored;
use rusqlite::fallible_iterator::FallibleIterator as _;
use rusqlite::types::{Null, ValueRef};
use rusqlite::{Batch, Connection, Statement};
use siderite_orm::{BackendError, Cells, ExecResult, OrmError, QueryError};
use siderite_orm::{QueryResult, Row, RowSink, Value};
use std::sync::Arc;

/// One operation on a connection: SQL and its parameters in, `T` out.
pub(super) type Run<T> = fn(&Connection, &str, Vec<Value>) -> Res<T>;

/// What decoding a driver row or cell returns.
type Decoded<T> = Result<T, QueryError>;

/// Run `run` on `lease`'s connection where `mode` says, then hand the lease
/// back.
pub(super) async fn dispatch<T: Send + 'static>(
    mode: Dispatch,
    lease: Lease,
    sql: &str,
    params: Vec<Value>,
    run: Run<T>,
) -> Result<T, OrmError> {
    match mode {
        Dispatch::Inline => run(lease.conn()?, sql, params),
        Dispatch::Blocking => {
            let sql = sql.to_owned();
            blocking(move || run(lease.conn()?, &sql, params)).await
        }
    }
}

/// Run `work` on Tokio's blocking pool. A panic resumes on the caller.
pub(super) async fn blocking<T, F>(work: F) -> Result<T, OrmError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, OrmError> + Send + 'static,
{
    match tokio::task::spawn_blocking(work).await {
        Ok(done) => done,
        Err(failure) => match failure.try_into_panic() {
            Ok(panic) => std::panic::resume_unwind(panic),
            Err(failure) => Err(BackendError::Database(format!(
                "SQLite blocking task did not finish: {failure}"
            ))
            .into()),
        },
    }
}

/// Fetch every row `sql` produces.
pub(super) fn fetch_rows(
    conn: &Connection,
    sql: &str,
    params: Vec<Value>,
) -> Result<QueryResult, OrmError> {
    let mut rows = Collect::default();
    statements(conn, sql, &stored(params), true, |row| rows.push(row))?;
    Ok(QueryResult { rows: rows.rows })
}

/// Run `sql`, handing every row `sql` produces to `sink` straight from the
/// driver, without building [`Row`]s.
pub(super) fn fetch_into(
    conn: &Connection,
    sql: &str,
    params: Vec<Value>,
    sink: &mut dyn RowSink,
) -> Result<(), OrmError> {
    let mut names = None;
    statements(conn, sql, &stored(params), true, |row| {
        let names = shared_header(&mut names, row)?;
        sink.push(&mut DriverCells { names, row })
    })
    .map(drop)
}

/// [`fetch_into`] where `mode` says. Off the calling task the sink cannot
/// follow, so the rows are fetched there and handed over afterwards.
pub(super) async fn dispatch_into(
    mode: Dispatch,
    lease: Lease,
    sql: &str,
    params: Vec<Value>,
    sink: &mut dyn RowSink,
) -> Result<(), OrmError> {
    match mode {
        Dispatch::Inline => fetch_into(lease.conn()?, sql, params, sink),
        Dispatch::Blocking => {
            let rows = dispatch(mode, lease, sql, params, fetch_rows);
            for mut row in rows.await?.rows {
                sink.push(&mut row)?;
            }
            Ok(())
        }
    }
}

/// Run `sql` and return the number of rows it changed.
pub(super) fn execute_rows(
    conn: &Connection,
    sql: &str,
    params: Vec<Value>,
) -> Result<u64, OrmError> {
    statements(conn, sql, &stored(params), true, |_| Ok(()))
}

/// Run a script (several statements, nothing cached).
pub(super) fn script(conn: &Connection, sql: &str, params: Vec<Value>) -> Res {
    statements(conn, sql, &stored(params), false, |_| Ok(())).map(drop)
}

/// The write runner: `RETURNING` rows are the outcome when there are any.
pub(super) fn write_fn(returning: bool) -> Run<ExecResult> {
    if returning {
        write_returning
    } else {
        write_affected
    }
}

fn write_returning(
    conn: &Connection,
    sql: &str,
    params: Vec<Value>,
) -> Result<ExecResult, OrmError> {
    Ok(returning_result(fetch_rows(conn, sql, params)?.rows))
}

fn write_affected(
    conn: &Connection,
    sql: &str,
    params: Vec<Value>,
) -> Result<ExecResult, OrmError> {
    Ok(affected_result(execute_rows(conn, sql, params)?))
}

fn stored(params: Vec<Value>) -> Vec<Stored> {
    params.into_iter().map(Stored::from).collect()
}

/// Run every statement in `sql`, handing each row to `on_row`, and return
/// the summed change count.
///
/// SQL that is a single statement goes through the connection's statement
/// cache when `cache` is set. Anything else (several statements, or a bare
/// comment) is split with [`Batch`] and prepared each time.
///
/// A row `on_row` rejects does not stop the statements, which run to the end
/// as they would without the rejection; the first rejection is returned
/// afterwards.
fn statements(
    conn: &Connection,
    sql: &str,
    params: &[Stored],
    cache: bool,
    mut on_row: impl FnMut(&rusqlite::Row<'_>) -> Result<(), QueryError>,
) -> Result<u64, OrmError> {
    let mut rejected = None;
    let mut visit = |row: &rusqlite::Row<'_>| {
        if rejected.is_none()
            && let Err(err) = on_row(row)
        {
            rejected = Some(err);
        }
    };
    let changes = if cache && single_statement(sql) {
        let mut statement = conn.prepare_cached(sql).map_err(error::map)?;
        bind(&mut statement, sql, params, 0)?;
        step(&mut statement, &mut visit)?;
        changes(conn, &statement)
    } else {
        let mut batch = Batch::new(conn, sql);
        let (mut used, mut changes) = (0, 0);
        let mut rest = sql;
        while let Some(mut statement) = batch.next().map_err(error::map)? {
            let stmt_sql = take_statement(conn, &statement, &mut rest);
            used += bind(&mut statement, stmt_sql, params, used)?;
            step(&mut statement, &mut visit)?;
            changes += self::changes(conn, &statement);
        }
        changes
    };
    match rejected {
        Some(err) => Err(err.into()),
        None => Ok(changes),
    }
}

/// Rows `statement` changed: zero for a read-only statement.
///
/// Args:
///     conn: Connection the statement ran on.
///     statement: Statement that was just stepped to the end.
///
/// Returns:
///     The statement's change count.
fn changes(conn: &Connection, statement: &Statement<'_>) -> u64 {
    if statement.readonly() {
        0
    } else {
        conn.changes()
    }
}

/// Whether `sql` is exactly one statement, so the statement cache applies.
/// Errs towards `false`: a `;` inside a literal only costs the cache.
fn single_statement(sql: &str) -> bool {
    let body = sql
        .trim_end_matches(|c: char| c == ';' || c.is_ascii_whitespace())
        .trim_start();
    let comment = body.starts_with("--") || body.starts_with("/*");
    !body.is_empty() && !body.contains(';') && !comment
}

fn step(
    statement: &mut Statement<'_>,
    visit: &mut impl FnMut(&rusqlite::Row<'_>),
) -> Result<(), OrmError> {
    let mut rows = statement.raw_query();
    while let Some(row) = rows.next().map_err(error::map)? {
        visit(row);
    }
    Ok(())
}

fn statement_matches(a: &Statement<'_>, b: &Statement<'_>) -> bool {
    let count = b.parameter_count();
    a.parameter_count() == count
        && a.is_explain() == b.is_explain()
        && a.readonly() == b.readonly()
        && (1..=count).all(|i| a.parameter_name(i) == b.parameter_name(i))
}

fn take_statement<'a>(
    conn: &Connection,
    // Already compiled by `Batch`; matched against prefix slices.
    statement: &Statement<'_>,
    rest: &mut &'a str,
) -> &'a str {
    let bytes = rest.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    let mut has_code = false;
    while i < bytes.len() {
        let next = skip_non_code(bytes, i);
        if next > i {
            i = next;
            if !has_code {
                start = i;
            }
            continue;
        }
        let ws = whitespace_len(bytes, i);
        if ws > 0 {
            i += ws;
            if !has_code {
                start = i;
            }
            continue;
        }
        if bytes[i] == b';' {
            if !has_code {
                i += 1;
                start = i;
                continue;
            }
            let slice = &rest[start..i];
            if let Ok(cand) = conn.prepare(slice)
                && statement_matches(&cand, statement)
            {
                *rest = &rest[i + 1..];
                return slice;
            }
            i += 1;
            continue;
        }
        if matches!(bytes[i], b'$' | b'@' | b':' | b'#')
            && let Some(end) = named_var_end(bytes, i)
        {
            has_code = true;
            i = end;
            continue;
        }
        if is_id_start(bytes[i]) || bytes[i].is_ascii_digit() {
            has_code = true;
            i = skip_ident(bytes, i);
            continue;
        }
        has_code = true;
        i += 1;
    }
    let slice = &rest[start..];
    *rest = "";
    slice
}

fn whitespace_len(bytes: &[u8], i: usize) -> usize {
    if bytes[i].is_ascii_whitespace() {
        1
    } else if bytes[i..].starts_with(&[0xEF, 0xBB, 0xBF]) {
        3
    } else {
        0
    }
}

fn skip_ident(bytes: &[u8], mut i: usize) -> usize {
    while bytes.get(i).is_some_and(|ch| is_id_cont(*ch)) {
        i += 1;
    }
    i
}

fn is_id_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

fn is_id_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$') || b >= 0x80
}

fn skip_non_code(bytes: &[u8], i: usize) -> usize {
    match bytes[i] {
        b'\'' | b'"' | b'`' => {
            let q = bytes[i];
            let mut j = i + 1;
            while j < bytes.len() {
                if bytes[j] == q {
                    if bytes.get(j + 1) == Some(&q) {
                        j += 2;
                        continue;
                    }
                    return j + 1;
                }
                j += 1;
            }
            bytes.len()
        }
        b'[' => {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j] != b']' {
                j += 1;
            }
            (j + 1).min(bytes.len())
        }
        b'-' if bytes.get(i + 1) == Some(&b'-') => {
            let mut j = i + 2;
            while j < bytes.len() && bytes[j] != b'\n' {
                j += 1;
            }
            (j + 1).min(bytes.len())
        }
        b'/' if bytes.get(i + 1) == Some(&b'*') => {
            let mut j = i + 2;
            while j + 1 < bytes.len() {
                if bytes[j] == b'*' && bytes[j + 1] == b'/' {
                    return j + 2;
                }
                j += 1;
            }
            bytes.len()
        }
        _ => i,
    }
}

/// Bind `params` to `statement`'s placeholders the way SQLx does, starting
/// anonymous placeholders after `offset` values. Returns how many anonymous
/// positions the statement consumed.
fn bind(
    statement: &mut Statement<'_>,
    stmt_sql: &str,
    params: &[Stored],
    offset: usize,
) -> Result<usize, OrmError> {
    let count = statement.parameter_count();
    let has_numbered_q = (1..=count).any(|i| {
        statement
            .parameter_name(i)
            .is_some_and(|name| name.starts_with('?'))
    });
    let anon_mask = if has_numbered_q {
        Some(real_question_slots(stmt_sql, count))
    } else {
        None
    };
    let mut next = offset;
    for index in 1..=count {
        let position = match statement.parameter_name(index) {
            None => {
                if let Some(mask) = anon_mask.as_deref() {
                    if !mask.get(index).copied().unwrap_or(false) {
                        continue;
                    }
                    next = offset + index;
                    next
                } else {
                    next += 1;
                    next
                }
            }
            Some(name) => named_position(name)?,
        };
        // Missing values stay unbound, which SQLite reads as NULL.
        let at = position.checked_sub(1);
        let Some(value) = at.and_then(|at| params.get(at)) else {
            continue;
        };
        let bound = match value {
            Stored::Null => statement.raw_bind_parameter(index, Null),
            Stored::Integer(i) => statement.raw_bind_parameter(index, i),
            Stored::Real(f) => statement.raw_bind_parameter(index, f),
            Stored::Text(s) => statement.raw_bind_parameter(index, s.as_str()),
            Stored::Blob(b) => statement.raw_bind_parameter(index, &b[..]),
        };
        bound.map_err(error::map)?;
    }
    Ok(next - offset)
}

fn named_var_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut end = start + 1;
    let mut has_id = false;
    while let Some(&b) = bytes.get(end) {
        if is_id_cont(b) {
            has_id = true;
            end += 1;
        } else if b == b'(' && has_id {
            let mut k = end + 1;
            while let Some(&c) = bytes.get(k)
                && !c.is_ascii_whitespace()
                && c != b')'
            {
                k += 1;
            }
            if bytes.get(k) == Some(&b')') {
                end = k + 1;
            }
            break;
        } else if b == b':' && bytes.get(end + 1) == Some(&b':') {
            end += 2;
        } else {
            break;
        }
    }
    has_id.then_some(end)
}

fn real_question_slots(sql: &str, count: usize) -> Vec<bool> {
    let bytes = sql.as_bytes();
    let mut is_real = vec![false; count + 1];
    let mut seen_named: Vec<&str> = Vec::new();
    let mut slot = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let skipped = skip_non_code(bytes, i);
        if skipped > i {
            i = skipped;
            continue;
        }
        let ws = whitespace_len(bytes, i);
        if ws > 0 {
            i += ws;
            continue;
        }
        match bytes[i] {
            b'?' => {
                let mut end = i + 1;
                while bytes.get(end).is_some_and(u8::is_ascii_digit) {
                    end += 1;
                }
                if end > i + 1
                    && let Ok(n) = sql[i + 1..end].parse::<usize>()
                    && n > 0
                {
                    slot = slot.max(n);
                    i = end;
                    continue;
                }
                slot += 1;
                if let Some(mark) = is_real.get_mut(slot) {
                    *mark = true;
                }
            }
            b'$' | b'@' | b':' | b'#' => {
                if let Some(end) = named_var_end(bytes, i) {
                    let tok = &sql[i..end];
                    if !seen_named.contains(&tok) {
                        seen_named.push(tok);
                        slot += 1;
                    }
                    i = end;
                    continue;
                }
            }
            b if is_id_start(b) || b.is_ascii_digit() => {
                i = skip_ident(bytes, i);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    is_real
}

/// The 1-based value position a `?NNN` or `$NNN` placeholder names.
fn named_position(name: &str) -> Result<usize, OrmError> {
    let number = |digits: &str| -> usize {
        let end = digits
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(digits.len());
        digits.get(..end).and_then(|n| n.parse().ok()).unwrap_or(0)
    };
    if let Some(digits) = name.strip_prefix('?') {
        return Ok(number(digits));
    }
    let message = match name.strip_prefix('$') {
        Some(digits) if digits.starts_with(|c: char| c.is_ascii_digit()) => {
            return Ok(number(digits));
        }
        Some(digits) => format!(
            "parameters with non-integer names are not currently \
             supported: {digits}"
        ),
        None => format!("unsupported SQL parameter format: {name}"),
    };
    let text = format!("encountered unexpected or invalid data: {message}");
    Err(BackendError::Database(text).into())
}

/// Rows decoded against one shared header.
#[derive(Default)]
struct Collect {
    names: Option<Arc<[String]>>,
    rows: Vec<Row>,
}

impl Collect {
    fn push(&mut self, row: &rusqlite::Row<'_>) -> Result<(), QueryError> {
        let names = shared_header(&mut self.names, row)?;
        self.rows.push(DriverCells { names, row }.to_row()?);
        Ok(())
    }
}

/// The header every row of a fetch shares: built from the first row.
fn shared_header<'a>(
    names: &'a mut Option<Arc<[String]>>,
    row: &rusqlite::Row<'_>,
) -> Result<&'a Arc<[String]>, QueryError> {
    match names {
        Some(names) => Ok(names),
        None => Ok(names.insert(header(row)?)),
    }
}

/// A driver row read against the fetch's shared header.
struct DriverCells<'a, 'stmt> {
    names: &'a Arc<[String]>,
    row: &'a rusqlite::Row<'stmt>,
}

impl Cells for DriverCells<'_, '_> {
    fn columns(&self) -> &Arc<[String]> {
        self.names
    }

    fn take(&mut self, index: usize, out: &mut Value) -> Decoded<bool> {
        let Some(name) = self.names.get(index) else {
            return Ok(false);
        };
        *out = cell(self.row, index).map_err(|reason| QueryError::Decode {
            column: name.clone(),
            reason,
        })?;
        Ok(true)
    }

    fn to_row(&mut self) -> Decoded<Row> {
        let values = (0..self.names.len())
            .map(|index| {
                let mut value = Value::Null;
                self.take(index, &mut value)?;
                Ok(value)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Row::with_columns(Arc::clone(self.names), values))
    }
}

/// The column names of `row`'s statement.
fn header(row: &rusqlite::Row<'_>) -> Result<Arc<[String]>, QueryError> {
    let statement = row.as_ref();
    (0..statement.column_count())
        .map(|index| {
            statement
                .column_name(index)
                .map(str::to_owned)
                .map_err(|e| QueryError::Decode {
                    column: index.to_string(),
                    reason: e.to_string(),
                })
        })
        .collect()
}

/// Decode one cell by its storage class.
fn cell(row: &rusqlite::Row<'_>, index: usize) -> Result<Value, String> {
    Ok(match row.get_ref(index).map_err(|e| e.to_string())? {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::Int(i),
        ValueRef::Real(f) => Value::Float(f),
        ValueRef::Text(text) => Value::Text(
            std::str::from_utf8(text)
                .map_err(|e| e.to_string())?
                .to_owned(),
        ),
        ValueRef::Blob(bytes) => Value::Bytes(bytes.to_vec()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_statement_detection() {
        assert!(single_statement("SELECT 1"));
        assert!(single_statement("  SELECT 1 ;  \n"));
        assert!(single_statement("SELECT 1 -- trailing"));
        assert!(!single_statement("SELECT 1; SELECT 2"));
        assert!(!single_statement("-- only a comment"));
        assert!(!single_statement("/* only */"));
        assert!(!single_statement("   "));
    }

    #[test]
    fn named_positions_follow_sqlx() {
        assert_eq!(named_position("?3").ok(), Some(3));
        assert_eq!(named_position("$12").ok(), Some(12));
        let named = named_position(":name").map_err(|e| e.to_string());
        assert_eq!(
            named,
            Err("database error: encountered unexpected or invalid data: \
                 unsupported SQL parameter format: :name"
                .into())
        );
        assert!(named_position("$abc").is_err());
    }

    fn cell(rows: &[Row], row: usize, idx: usize) -> Option<&Value> {
        rows[row].iter().nth(idx).map(|(_, v)| v)
    }

    #[test]
    fn dollar_and_numbered_q_bind() -> Result<(), OrmError> {
        let conn = Connection::open_in_memory().map_err(error::map)?;
        let vals = vec![Value::Int(10), Value::Int(20)];
        let res = fetch_rows(&conn, "SELECT $2, ?", vals)?;
        assert_eq!(cell(&res.rows, 0, 0), Some(&Value::Int(20)));
        assert_eq!(cell(&res.rows, 0, 1), Some(&Value::Int(10)));

        let batch = fetch_rows(
            &conn,
            "SELECT $2; SELECT ?",
            vec![Value::Int(10), Value::Int(20)],
        )?;
        assert_eq!(cell(&batch.rows, 0, 0), Some(&Value::Int(20)));
        assert_eq!(cell(&batch.rows, 1, 0), Some(&Value::Int(10)));

        let gaps = fetch_rows(
            &conn,
            "SELECT ?5 + ?2 + ?",
            vec![
                Value::Int(0),
                Value::Int(10),
                Value::Int(0),
                Value::Int(0),
                Value::Int(20),
                Value::Int(12),
            ],
        )?;
        assert_eq!(cell(&gaps.rows, 0, 0), Some(&Value::Int(42)));

        let trigger_batch = fetch_rows(
            &conn,
            "CREATE TEMP TABLE t (end INTEGER); \
             CREATE TEMP TRIGGER tr AFTER INSERT ON t \
             BEGIN UPDATE t SET end = 1; DELETE FROM t; END; \
             SELECT ?2 + ?",
            vec![Value::Int(10), Value::Int(20), Value::Int(5)],
        )?;
        assert_eq!(cell(&trigger_batch.rows, 0, 0), Some(&Value::Int(25)));

        let ident_dollar = fetch_rows(
            &conn,
            "SELECT ?5, col$1, ? FROM (SELECT 12 AS col$1)",
            vec![
                Value::Int(1),
                Value::Int(2),
                Value::Int(3),
                Value::Int(4),
                Value::Int(5),
                Value::Int(99),
            ],
        )?;
        assert_eq!(cell(&ident_dollar.rows, 0, 0), Some(&Value::Int(5)));
        assert_eq!(cell(&ident_dollar.rows, 0, 1), Some(&Value::Int(12)));
        assert_eq!(cell(&ident_dollar.rows, 0, 2), Some(&Value::Int(99)));

        let vals = [10, 20, 5].map(Value::Int).to_vec();
        let params = stored(vals);
        let mut explain_got = None;
        statements(
            &conn,
            "EXPLAIN CREATE TEMP TRIGGER tr2 AFTER INSERT ON t \
             BEGIN UPDATE t SET end = 1; DELETE FROM t; END; \
             SELECT ?2 + ?",
            &params,
            false,
            |row| {
                if row.as_ref().column_count() == 1 {
                    explain_got = row.get::<_, i64>(0).ok();
                }
                Ok(())
            },
        )?;
        assert_eq!(explain_got, Some(25));

        let qual = fetch_rows(
            &conn,
            "SELECT ?5, $2::a, $2::b, ?",
            (1..=8).map(Value::Int).collect(),
        )?;
        assert_eq!(cell(&qual.rows, 0, 0), Some(&Value::Int(5)));
        assert_eq!(cell(&qual.rows, 0, 1), Some(&Value::Int(2)));
        assert_eq!(cell(&qual.rows, 0, 2), Some(&Value::Int(2)));
        assert_eq!(cell(&qual.rows, 0, 3), Some(&Value::Int(8)));

        let quote_var = fetch_rows(
            &conn,
            "SELECT $2(x'); SELECT ?2 + ?;",
            [10, 20, 5].map(Value::Int).to_vec(),
        )?;
        assert_eq!(cell(&quote_var.rows, 0, 0), Some(&Value::Int(20)));
        assert_eq!(cell(&quote_var.rows, 1, 0), Some(&Value::Int(25)));

        let quote_slots = fetch_rows(
            &conn,
            "SELECT ?5, $2(x'), ?;",
            (1..=7).map(Value::Int).collect(),
        )?;
        assert_eq!(cell(&quote_slots.rows, 0, 0), Some(&Value::Int(5)));
        assert_eq!(cell(&quote_slots.rows, 0, 1), Some(&Value::Int(2)));
        assert_eq!(cell(&quote_slots.rows, 0, 2), Some(&Value::Int(7)));

        let bom = fetch_rows(
            &conn,
            "SELECT ?5, \u{FEFF}$2, ?",
            (1..=7).map(Value::Int).collect(),
        )?;
        assert_eq!(cell(&bom.rows, 0, 0), Some(&Value::Int(5)));
        assert_eq!(cell(&bom.rows, 0, 1), Some(&Value::Int(2)));
        assert_eq!(cell(&bom.rows, 0, 2), Some(&Value::Int(7)));

        let bom_batch = fetch_rows(
            &conn,
            "SELECT \u{FEFF}$2(x'); SELECT ?2 + ?;",
            [10, 20, 5].map(Value::Int).to_vec(),
        )?;
        assert_eq!(cell(&bom_batch.rows, 0, 0), Some(&Value::Int(20)));
        assert_eq!(cell(&bom_batch.rows, 1, 0), Some(&Value::Int(25)));
        Ok(())
    }
}

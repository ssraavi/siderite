//! Lexical checks on raw statement text: the keywords outside literals,
//! quoted identifiers and comments.
//!
//! These checks only steer optimisations (nullability of described
//! columns, reuse of a MySQL connection after raw SQL), so every
//! uncertainty resolves to the conservative answer.

/// The keywords of a statement, upper-cased, and the hazards the scan met.
#[derive(Debug, Default)]
struct Scan {
    /// Bare words, upper-cased, in order.
    words: Vec<String>,
    /// A `:=` assignment outside literals.
    assigns: bool,
    /// Text the scan cannot see through: an unterminated literal or
    /// comment, or a MySQL executable comment (`/*! ... */`).
    opaque: bool,
}

/// Split `sql` into bare words, skipping literals, quoted identifiers
/// and comments.
///
/// Args:
///     sql: Statement text.
///     mysql: MySQL lexing: a backslash escapes the next character
///         inside quotes and `#` starts a comment.
///
/// Returns:
///     The words and the hazards found.
fn scan(sql: &str, mysql: bool) -> Scan {
    let bytes = sql.as_bytes();
    let mut scan = Scan::default();
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        let next = bytes.get(index + 1).copied();
        index = match (byte, next) {
            (b'\'' | b'"' | b'`', _) => {
                let end = quoted(bytes, index, mysql);
                scan.opaque |= end.is_none();
                end.unwrap_or(bytes.len())
            }
            (b'-', Some(b'-')) => line_end(bytes, index),
            (b'#', _) if mysql => line_end(bytes, index),
            (b'/', Some(b'*')) => {
                scan.opaque |= bytes.get(index + 2) == Some(&b'!');
                let end = find(bytes, index + 2, b"*/");
                scan.opaque |= end.is_none();
                end.map_or(bytes.len(), |end| end + 2)
            }
            (b':', Some(b'=')) => {
                scan.assigns = true;
                index + 2
            }
            _ if is_word(byte) => {
                let end = bytes[index..]
                    .iter()
                    .position(|&b| !is_word(b))
                    .map_or(bytes.len(), |offset| index + offset);
                scan.words.push(sql[index..end].to_ascii_uppercase());
                end
            }
            _ => index + 1,
        };
    }
    scan
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// The index just past the closing quote of the literal at `start`.
fn quoted(bytes: &[u8], start: usize, backslash: bool) -> Option<usize> {
    let quote = bytes[start];
    let mut index = start + 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' if backslash => index += 2,
            // A doubled quote is an escaped quote.
            b if b == quote && bytes.get(index + 1) == Some(&quote) => {
                index += 2;
            }
            b if b == quote => return Some(index + 1),
            _ => index += 1,
        }
    }
    None
}

fn line_end(bytes: &[u8], start: usize) -> usize {
    find(bytes, start, b"\n").map_or(bytes.len(), |end| end + 1)
}

fn find(bytes: &[u8], start: usize, needle: &[u8]) -> Option<usize> {
    bytes
        .get(start..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|offset| start + offset)
}

/// Whether `sql` has an outer join, whose optional side makes otherwise
/// `NOT NULL` columns nullable. Errs towards `true`.
///
/// Args:
///     sql: Statement text (PostgreSQL or SQLite quoting).
///
/// Returns:
///     `true` when a `LEFT`, `RIGHT` or `FULL` join appears, or the text
///     cannot be scanned.
#[cfg(any(feature = "sqlite-native", feature = "postgres-native"))]
pub(crate) fn has_outer_join(sql: &str) -> bool {
    let scan = scan(sql, false);
    scan.opaque
        || scan.words.windows(2).any(|pair| {
            matches!(pair[0].as_str(), "LEFT" | "RIGHT" | "FULL")
                && matches!(pair[1].as_str(), "JOIN" | "OUTER")
        })
}

/// Words that start a statement which only reads.
#[cfg(feature = "mysql-native")]
const READS: [&str; 4] = ["SELECT", "WITH", "TABLE", "VALUES"];

/// Words that write, take session locks or set session state from inside
/// a read (`SELECT ... INTO @v`, `WITH ... UPDATE`, `GET_LOCK(..)`).
#[cfg(feature = "mysql-native")]
const SESSION_EFFECTS: [&str; 10] = [
    "INTO",
    "INSERT",
    "UPDATE",
    "DELETE",
    "REPLACE",
    "SET",
    "GET_LOCK",
    "RELEASE_LOCK",
    "RELEASE_ALL_LOCKS",
    "LOCK",
];

/// Whether MySQL `sql` is a plain read: it cannot change the schema, the
/// session's variables or its locks, so its connection stays reusable and
/// the table metadata cache stays valid.
///
/// Args:
///     sql: MySQL statement text.
///
/// Returns:
///     `true` only for a lone `SELECT`/`WITH`/`TABLE`/`VALUES` statement
///     free of session effects.
#[cfg(feature = "mysql-native")]
pub(crate) fn is_plain_read(sql: &str) -> bool {
    let trimmed = sql.trim_end().trim_end_matches(';');
    if trimmed.contains(';') {
        return false;
    }
    let scan = scan(trimmed, true);
    let starts_read = scan
        .words
        .first()
        .is_some_and(|word| READS.contains(&word.as_str()));
    starts_read
        && !scan.opaque
        && !scan.assigns
        && !scan
            .words
            .iter()
            .any(|word| SESSION_EFFECTS.contains(&word.as_str()))
}

#[cfg(test)]
mod tests {
    use super::scan;

    #[test]
    fn literals_and_comments_are_skipped() {
        let words = |sql| scan(sql, false).words;
        assert_eq!(
            words("SELECT 'left join', \"LEFT\" -- left join\n FROM t"),
            ["SELECT", "FROM", "T"]
        );
        assert_eq!(words("SELECT /* full join */ 1"), ["SELECT", "1"]);
        assert_eq!(scan("SELECT 1 # x", true).words, ["SELECT", "1"]);
        assert_eq!(words("SELECT 1 # 2"), ["SELECT", "1", "2"]);
        assert_eq!(words("SELECT 'it''s' AS a"), ["SELECT", "AS", "A"]);
        assert!(scan("SELECT 'open", false).opaque);
        assert!(scan("SELECT /*! 1 */", false).opaque);
        assert!(scan("SELECT 'a\\' x'", true).words == ["SELECT"]);
    }

    #[cfg(any(feature = "sqlite-native", feature = "postgres-native"))]
    #[test]
    fn outer_joins_are_found() {
        use super::has_outer_join;
        assert!(has_outer_join("SELECT * FROM a LEFT JOIN b ON 1"));
        assert!(has_outer_join("select * from a full outer join b on 1"));
        assert!(!has_outer_join("SELECT * FROM a JOIN b ON 1"));
        assert!(!has_outer_join("SELECT left_hand FROM joins"));
        assert!(!has_outer_join("SELECT 'LEFT JOIN' FROM a -- left join"));
        assert!(has_outer_join("SELECT 'unterminated FROM a"));
    }

    #[cfg(feature = "mysql-native")]
    #[test]
    fn plain_reads_are_recognised() {
        use super::is_plain_read;
        for sql in [
            "SELECT id FROM t WHERE name = ?",
            "  with c AS (SELECT 1) SELECT * FROM c;",
            "SELECT 'insert into' AS label",
            "TABLE t",
        ] {
            assert!(is_plain_read(sql), "{sql}");
        }
        for sql in [
            "SELECT id INTO @x FROM t",
            "SELECT @x := 1",
            "SELECT GET_LOCK('k', 1)",
            "WITH c AS (SELECT 1) UPDATE t SET a = 1",
            "SELECT 1; DROP TABLE t",
            "SELECT /*! SQL_NO_CACHE */ 1",
            "SELECT * FROM t FOR UPDATE",
            "SELECT * FROM t LOCK IN SHARE MODE",
            "SHOW TABLES",
            "SET @a = 1",
        ] {
            assert!(!is_plain_read(sql), "{sql}");
        }
    }
}

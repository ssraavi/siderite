//! Where and how to open connections: the database URL, open flags and the
//! per-connection setup.
//!
//! URLs go through SQLx's own parser first, so the native backend accepts
//! and rejects exactly what
//! [`SqliteBackend::connect`](crate::sqlite::SqliteBackend::connect) does,
//! with the same error messages.

use super::NativeSqliteOptions;
use rusqlite::{Batch, Connection, OpenFlags};
use siderite_orm::BackendError;
use sqlx::sqlite::SqliteConnectOptions;
use std::time::Duration;

/// A parsed database location plus the setup every connection gets.
#[derive(Debug)]
pub(super) struct Target {
    /// File name, or a `file:` URI when `immutable` or `vfs` was given.
    path: String,
    flags: OpenFlags,
    memory: bool,
    /// `PRAGMA` statements run on every new connection.
    setup: String,
    busy_timeout: Duration,
    statement_cache: usize,
}

impl Target {
    /// Parse `url` the way the SQLx backend does and combine it with the
    /// connection options.
    pub(super) fn parse(url: &str, options: &NativeSqliteOptions) -> Parsed {
        let parsed: SqliteConnectOptions = url.parse().map_err(refused)?;
        let (database, query) = split(url);
        let mut memory = database == ":memory:";
        let (mut read_only, mut create, mut shared) = (false, false, memory);
        let (mut immutable, mut vfs) = (false, None);
        // SQLx has already rejected unknown keys and values.
        for (key, value) in query_pairs(query) {
            match (key.as_str(), value.as_str()) {
                ("mode", "ro") => read_only = true,
                ("mode", "rwc") => create = true,
                ("mode", "memory") => (memory, shared) = (true, true),
                ("cache", cache) => shared = cache == "shared",
                ("immutable", on) => immutable = matches!(on, "true" | "1"),
                ("vfs", _) => vfs = Some(value),
                _ => {}
            }
        }
        let mut flags = OpenFlags::SQLITE_OPEN_URI;
        flags |= OpenFlags::SQLITE_OPEN_NO_MUTEX;
        flags |= if read_only {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        } else if create || memory {
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        };
        // One connection holds an in-memory database, so it never shares a
        // cache with anything.
        flags |= if shared && !memory {
            OpenFlags::SQLITE_OPEN_SHARED_CACHE
        } else {
            OpenFlags::SQLITE_OPEN_PRIVATE_CACHE
        };
        if options.single_process && !memory {
            vfs = Some(single_process_vfs(vfs, read_only, immutable)?);
        }
        let path = if memory {
            ":memory:".to_owned()
        } else {
            let Some(file) = parsed.get_filename().to_str() else {
                let reason = "filename passed to SQLite must be valid UTF-8";
                return Err(BackendError::Connection(reason.into()));
            };
            file_uri(file, immutable, vfs.as_deref())
        };
        Ok(Self {
            path,
            flags,
            memory,
            setup: setup(options),
            busy_timeout: options.busy_timeout,
            statement_cache: options.statement_cache,
        })
    }

    /// Whether this is an in-memory database (one connection holds it).
    pub(super) fn in_memory(&self) -> bool {
        self.memory
    }

    /// Open and configure one connection. Blocking: file I/O and pragmas.
    pub(super) fn open(&self) -> rusqlite::Result<Connection> {
        let conn = if self.memory {
            Connection::open_in_memory_with_flags(self.flags)?
        } else {
            Connection::open_with_flags(&self.path, self.flags)?
        };
        conn.busy_timeout(self.busy_timeout)?;
        conn.set_prepared_statement_cache_capacity(self.statement_cache);
        run_script(&conn, &self.setup)?;
        Ok(conn)
    }
}

/// What [`Target::parse`] returns.
type Parsed = Result<Target, BackendError>;

/// A URL SQLx rejected, with SQLx's message.
fn refused(error: sqlx::Error) -> BackendError {
    BackendError::Connection(error.to_string())
}

/// Run a parameterless script and drop its rows, reporting driver errors
/// as they are (connection setup).
fn run_script(conn: &Connection, sql: &str) -> rusqlite::Result<()> {
    let mut batch = Batch::new(conn, sql);
    while let Some(mut statement) = batch.next()? {
        let mut rows = statement.raw_query();
        while rows.next()?.is_some() {}
    }
    Ok(())
}

/// The VFS [`NativeSqliteOptions::single_process`] opens through, checked
/// against the rest of the URL: the handle must take SQLite's file locks,
/// and a `vfs` the URL already names must be that one.
fn single_process_vfs(
    named: Option<String>,
    read_only: bool,
    immutable: bool,
) -> Result<String, BackendError> {
    let refusal = if read_only {
        // SQLite takes no process-wide lock on a read-only handle, so the
        // option would silently do nothing.
        Some("single-process SQLite needs a writable database, not mode=ro")
    } else if immutable {
        // `immutable=true` turns locking off, so the exclusive lock that
        // keeps other processes out would never be taken.
        Some("single-process SQLite needs file locking, not immutable=true")
    } else if !cfg!(unix) {
        Some(
            "single-process SQLite needs the unix-excl VFS, \
             which only exists on Unix",
        )
    } else {
        None
    };
    if let Some(reason) = refusal {
        return Err(BackendError::Connection(reason.into()));
    }
    if let Some(vfs) = named.filter(|vfs| vfs != SINGLE_PROCESS_VFS) {
        return Err(BackendError::Connection(format!(
            "single-process SQLite opens through the {SINGLE_PROCESS_VFS} \
             VFS, but the URL names vfs={vfs}"
        )));
    }
    Ok(SINGLE_PROCESS_VFS.to_owned())
}

/// SQLite's Unix VFS that locks the file once for the whole process and
/// keeps the WAL index in heap memory.
const SINGLE_PROCESS_VFS: &str = "unix-excl";

/// The pragmas for every connection, in the order SQLx applies them,
/// followed by the native backend's own.
fn setup(options: &NativeSqliteOptions) -> String {
    let mut sql = String::new();
    if let Some(mode) = options.journal_mode {
        sql.push_str("PRAGMA journal_mode = ");
        sql.push_str(mode.as_sql());
        sql.push_str("; ");
    }
    sql.push_str(if options.foreign_keys {
        "PRAGMA foreign_keys = ON; "
    } else {
        "PRAGMA foreign_keys = OFF; "
    });
    if let Some(level) = options.synchronous {
        sql.push_str("PRAGMA synchronous = ");
        sql.push_str(level.as_sql());
        sql.push_str("; ");
    }
    if options.single_process {
        // Reads the header, which takes the process-wide lock now: a
        // database another process has open fails here, not on a later
        // query. (Harmless for an in-memory database.)
        sql.push_str("PRAGMA schema_version; ");
    }
    sql
}

/// The database part and the query string of a SQLite URL, as SQLx splits
/// them.
fn split(url: &str) -> (&str, Option<&str>) {
    let rest = url
        .trim_start_matches("sqlite://")
        .trim_start_matches("sqlite:");
    match rest.split_once('?') {
        Some((database, query)) => (database, Some(query)),
        None => (rest, None),
    }
}

/// `application/x-www-form-urlencoded` pairs, decoded.
fn query_pairs(query: Option<&str>) -> impl Iterator<Item = (String, String)> {
    query
        .unwrap_or_default()
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (decode(key), decode(value))
        })
}

/// Percent-decode `text`, with `+` as a space. Invalid escapes stay as they
/// are; invalid UTF-8 is replaced.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        let escaped = bytes
            .get(i + 1..i + 3)
            .filter(|_| byte == b'%')
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match (escaped, byte) {
            (Some(decoded), _) => {
                out.push(decoded);
                i += 3;
            }
            (None, b'+') => {
                out.push(b' ');
                i += 1;
            }
            (None, other) => {
                out.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `file` as SQLite opens it: as is, or as a `file:` URI carrying
/// `immutable` and `vfs`, encoded the way SQLx encodes them.
fn file_uri(file: &str, immutable: bool, vfs: Option<&str>) -> String {
    if !immutable && vfs.is_none() {
        return file.to_owned();
    }
    let mut uri = String::from("file:");
    encode(&mut uri, file);
    let mut separator = '?';
    if immutable {
        uri.push_str("?immutable=true");
        separator = '&';
    }
    if let Some(vfs) = vfs {
        uri.push(separator);
        uri.push_str("vfs=");
        encode(&mut uri, vfs);
    }
    uri
}

/// Append `text` with every byte but ASCII letters and digits escaped.
fn encode(out: &mut String, text: &str) {
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() {
            out.push(char::from(byte));
        } else {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0xF)]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(url: &str) -> Result<Target, BackendError> {
        Target::parse(url, &NativeSqliteOptions::default())
    }

    #[test]
    fn accepts_the_sqlx_url_forms() -> Result<(), BackendError> {
        for url in [
            "sqlite::memory:",
            "sqlite://:memory:",
            "sqlite://?mode=memory",
        ] {
            assert!(target(url)?.in_memory(), "{url}");
        }
        let file = target("sqlite://data/app.db?mode=rwc")?;
        assert!(!file.in_memory());
        assert_eq!(file.path, "data/app.db");
        assert!(file.flags.contains(OpenFlags::SQLITE_OPEN_CREATE));
        let read_only = target("sqlite:app.db?mode=ro&cache=shared")?;
        assert!(read_only.flags.contains(OpenFlags::SQLITE_OPEN_READ_ONLY));
        assert!(
            read_only
                .flags
                .contains(OpenFlags::SQLITE_OPEN_SHARED_CACHE)
        );
        let spaced = target("sqlite://my%20app.db")?;
        assert_eq!(spaced.path, "my app.db");
        let uri = target("sqlite://a b.db?immutable=true&vfs=unix-none")?;
        assert_eq!(uri.path, "file:a%20b%2Edb?immutable=true&vfs=unix%2Dnone");
        Ok(())
    }

    #[test]
    fn rejects_what_sqlx_rejects() {
        for query in ["mode=bogus", "colour=red"] {
            let url = format!("sqlite://app.db?{query}");
            let Err(BackendError::Connection(message)) = target(&url) else {
                panic!("{url} was accepted");
            };
            let sqlx = url
                .parse::<SqliteConnectOptions>()
                .err()
                .map(|e| e.to_string());
            assert_eq!(Some(message), sqlx);
        }
    }

    #[test]
    #[cfg(unix)]
    fn single_process_opens_through_unix_excl() -> Result<(), BackendError> {
        let options = NativeSqliteOptions {
            single_process: true,
            ..NativeSqliteOptions::default()
        };
        let parse = |url: &str| Target::parse(url, &options);
        assert_eq!(
            parse("sqlite://app.db?mode=rwc")?.path,
            "file:app%2Edb?vfs=unix%2Dexcl"
        );
        assert_eq!(
            parse("sqlite://app.db?vfs=unix-excl")?.path,
            "file:app%2Edb?vfs=unix%2Dexcl"
        );
        assert_eq!(parse("sqlite::memory:")?.path, ":memory:");
        let refused = |url: &str| match parse(url) {
            Err(BackendError::Connection(message)) => message,
            other => format!("accepted: {other:?}"),
        };
        assert_eq!(
            refused("sqlite://app.db?vfs=unix-none"),
            "single-process SQLite opens through the unix-excl VFS, \
             but the URL names vfs=unix-none"
        );
        assert_eq!(
            refused("sqlite://app.db?mode=ro"),
            "single-process SQLite needs a writable database, not mode=ro"
        );
        Ok(())
    }

    #[test]
    fn single_process_refuses_an_immutable_file() {
        let options = NativeSqliteOptions {
            single_process: true,
            ..NativeSqliteOptions::default()
        };
        let expected = "single-process SQLite needs file locking, \
                        not immutable=true";
        for url in [
            "sqlite://app.db?immutable=true",
            "sqlite://app.db?mode=rwc&immutable=1",
        ] {
            let message = match Target::parse(url, &options) {
                Err(BackendError::Connection(message)) => message,
                other => format!("accepted: {other:?}"),
            };
            assert_eq!(message, expected, "{url}");
        }
        // Immutable files stay open to the default locking mode, and an
        // in-memory database ignores the option.
        assert!(target("sqlite://app.db?immutable=true").is_ok());
        assert!(Target::parse("sqlite::memory:", &options).is_ok());
    }

    #[test]
    fn non_unix_hosts_refuse_single_process() {
        let options = NativeSqliteOptions {
            single_process: true,
            ..NativeSqliteOptions::default()
        };
        let parsed = Target::parse("sqlite://app.db?mode=rwc", &options);
        assert_eq!(parsed.is_ok(), cfg!(unix));
    }

    #[test]
    fn setup_follows_the_options() {
        let options = NativeSqliteOptions {
            journal_mode: Some(super::super::JournalMode::Wal),
            synchronous: Some(super::super::Synchronous::Normal),
            foreign_keys: false,
            ..NativeSqliteOptions::default()
        };
        assert_eq!(
            setup(&options),
            "PRAGMA journal_mode = WAL; PRAGMA foreign_keys = OFF; \
             PRAGMA synchronous = NORMAL; "
        );
        assert_eq!(
            setup(&NativeSqliteOptions::default()),
            "PRAGMA foreign_keys = ON; "
        );
        let tuned = NativeSqliteOptions {
            single_process: true,
            ..NativeSqliteOptions::default()
        };
        assert_eq!(
            setup(&tuned),
            "PRAGMA foreign_keys = ON; PRAGMA schema_version; "
        );
    }
}

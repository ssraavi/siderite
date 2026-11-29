//! Where a statement's [`Describe`] comes from: a live database when one
//! is configured and the build is not offline, otherwise the offline
//! cache.
//!
//! - Database URL: `SIDERITE_DATABASE_URL`, then `DATABASE_URL`; for
//!   `db = "alias"`, `SIDERITE_DATABASE_URL_<ALIAS>`.
//! - `SIDERITE_OFFLINE=true` (or `1`) never connects.
//! - `SIDERITE_PREPARE=1` writes the cache entry of every described
//!   statement (what `siderite sql prepare` sets).
//! - Cache: `SIDERITE_OFFLINE_DIR`, else the nearest existing `.siderite/`
//!   above the crate, else `.siderite/` beside the nearest `Cargo.lock`
//!   (the workspace root); one `query-<sha256>.json` per statement.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use siderite_orm::typed::Describe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Format version of cache entries.
const VERSION: u32 = 1;

/// One cached statement.
#[derive(Debug, Serialize, Deserialize)]
pub struct Entry {
    /// [`VERSION`].
    pub version: u32,
    /// Database alias the statement was checked against (`default`).
    pub alias: String,
    /// Database kind (`sqlite`, `postgres`, `mysql`).
    pub db: String,
    /// The statement.
    pub sql: String,
    /// What the database reported.
    pub describe: Describe,
}

/// A described statement and the cache file the expansion depends on.
pub struct Described {
    /// The description.
    pub describe: Describe,
    /// Cache file to `include_bytes!`, when one exists.
    pub file: Option<PathBuf>,
}

/// Describe `sql` for database `alias`.
///
/// # Errors
/// A message for the macro to report at the SQL literal.
pub fn describe(alias: &str, sql: &str) -> Result<Described, String> {
    let file = cache_dir()?.join(format!("query-{}.json", key(alias, sql)));
    let url = database_url(alias);
    if let (Some(url), false) = (url, offline()) {
        let (db, describe) = live(&url, sql)?;
        if prepare() {
            let entry = Entry {
                version: VERSION,
                alias: alias.to_owned(),
                db,
                sql: sql.to_owned(),
                describe,
            };
            write(&file, &entry)?;
            return Ok(Described {
                describe: entry.describe,
                file: Some(file),
            });
        }
        let file = file.exists().then_some(file);
        return Ok(Described { describe, file });
    }
    let text = std::fs::read_to_string(&file).map_err(|_| {
        format!(
            "no database to check this query against and no offline entry \
             {}; set DATABASE_URL (or SIDERITE_DATABASE_URL{}) or run \
             `siderite sql prepare`",
            file.display(),
            suffix(alias)
        )
    })?;
    let invalid = |e: serde_json::Error| format!("{}: {e}", file.display());
    let entry: Entry = serde_json::from_str(&text).map_err(invalid)?;
    if entry.version != VERSION || entry.sql != sql {
        return Err(format!(
            "stale offline entry {}; run `siderite sql prepare`",
            file.display()
        ));
    }
    Ok(Described {
        describe: entry.describe,
        file: Some(file),
    })
}

/// The cache key of `sql` on `alias`.
fn key(alias: &str, sql: &str) -> String {
    let digest = Sha256::digest(format!("{alias}\0{sql}").as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn suffix(alias: &str) -> String {
    if alias == "default" {
        String::new()
    } else {
        format!("_{}", alias.to_ascii_uppercase())
    }
}

fn database_url(alias: &str) -> Option<String> {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    if alias == "default" {
        var("SIDERITE_DATABASE_URL").or_else(|| var("DATABASE_URL"))
    } else {
        var(&format!("SIDERITE_DATABASE_URL{}", suffix(alias)))
    }
}

fn flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| matches!(v.as_str(), "1" | "true"))
}

fn offline() -> bool {
    flag("SIDERITE_OFFLINE")
}

fn prepare() -> bool {
    flag("SIDERITE_PREPARE")
}

/// The cache directory.
fn cache_dir() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("SIDERITE_OFFLINE_DIR") {
        return Ok(PathBuf::from(dir));
    }
    let manifest = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .ok_or("CARGO_MANIFEST_DIR is not set")?;
    if let Some(existing) = manifest
        .ancestors()
        .map(|dir| dir.join(".siderite"))
        .find(|dir| dir.is_dir())
    {
        return Ok(existing);
    }
    let root = manifest
        .ancestors()
        .find(|dir| dir.join("Cargo.lock").exists())
        .unwrap_or(&manifest);
    Ok(root.join(".siderite"))
}

/// Write `entry` to `file` atomically, leaving an unchanged file alone.
///
/// The text goes to a hidden temporary file beside `file` and is renamed
/// over it, so a build that compiles the same statement in parallel never
/// reads a partial entry.
///
/// Args:
///     file: The entry's cache file.
///     entry: What to store.
///
/// Returns:
///     Nothing on success.
///
/// # Errors
/// A message naming the file that could not be written.
fn write(file: &Path, entry: &Entry) -> Result<(), String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let failed = |e: std::io::Error| format!("{}: {e}", file.display());
    let text = serde_json::to_string_pretty(entry);
    let mut text = text.map_err(|e| e.to_string())?;
    text.push('\n');
    if std::fs::read_to_string(file).is_ok_and(|old| old == text) {
        return Ok(());
    }
    let dir = file.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir).map_err(failed)?;
    let name = file.file_name().map_or_else(
        || "entry".into(),
        |name| name.to_string_lossy().into_owned(),
    );
    let count = NEXT.fetch_add(1, Ordering::Relaxed);
    let temp = dir.join(format!(".{name}.{}.{count}.tmp", std::process::id()));
    std::fs::write(&temp, text).map_err(failed)?;
    std::fs::rename(&temp, file).map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        failed(e)
    })
}

/// Describe against the live database.
#[cfg(feature = "live")]
fn live(url: &str, sql: &str) -> Result<(String, Describe), String> {
    live::describe(url, sql)
}

#[cfg(not(feature = "live"))]
fn live(_url: &str, _sql: &str) -> Result<(String, Describe), String> {
    Err(
        "siderite-sql-macros was built without a database driver; enable \
         its `sqlite`, `postgres` or `mysql` feature, or set \
         SIDERITE_OFFLINE=true to use the offline cache"
            .into(),
    )
}

#[cfg(feature = "live")]
mod live {
    use siderite_backends::any;
    use siderite_orm::typed::{Describe, Introspect};
    use siderite_orm::{BackendKind, OrmError};
    use std::collections::HashMap;
    use std::sync::{Arc, LazyLock, Mutex};
    use tokio::runtime::Runtime;

    type Cached = (String, Arc<dyn Introspect>);

    /// One runtime and one connection per URL for the whole compiler
    /// process (rustc or rust-analyzer's proc-macro server), shared by
    /// every expansion. A connection whose describe fails is dropped.
    static RUNTIME: LazyLock<Result<Runtime, String>> = LazyLock::new(|| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())
    });
    static BACKENDS: LazyLock<Mutex<HashMap<String, Cached>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    /// The database kind and the statement's description.
    type Described = (String, Describe);

    pub(super) fn describe(url: &str, sql: &str) -> Result<Described, String> {
        let runtime = RUNTIME.as_ref().map_err(Clone::clone)?;
        let known = BACKENDS
            .lock()
            .map_err(|e| e.to_string())?
            .get(url)
            .cloned();
        let (db, backend) = match known {
            Some(cached) => cached,
            None => {
                let (kind, backend) = runtime
                    .block_on(any::introspector(url))
                    .map_err(|e| format!("cannot describe the query: {e}"))?;
                let cached = (name(kind).to_owned(), backend);
                if let Ok(mut backends) = BACKENDS.lock() {
                    backends.insert(url.to_owned(), cached.clone());
                }
                cached
            }
        };
        let described = runtime.block_on(backend.describe(sql));
        if described.is_err() {
            // The connection may be the problem (a restarted server, a
            // dropped socket): the next expansion opens a fresh one.
            evict(url, &backend);
        }
        let described = described.map_err(rejected)?;
        Ok((db, described))
    }

    /// The message for a statement the database would not describe.
    fn rejected(failure: OrmError) -> String {
        format!("the database rejected the query: {failure}")
    }

    /// Forget the cached connection to `url` if it is still `backend`.
    fn evict(url: &str, backend: &Arc<dyn Introspect>) {
        if let Ok(mut backends) = BACKENDS.lock()
            && backends
                .get(url)
                .is_some_and(|(_, cached)| Arc::ptr_eq(cached, backend))
        {
            backends.remove(url);
        }
    }

    fn name(kind: BackendKind) -> &'static str {
        match kind {
            BackendKind::Postgres => "postgres",
            BackendKind::MySql => "mysql",
            _ => "sqlite",
        }
    }
}

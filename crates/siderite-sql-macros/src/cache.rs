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
    /// Schema fingerprint recorded when prepared (`sha256:...`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_fingerprint: Option<String>,
    /// What the database reported.
    pub describe: Describe,
}

/// A described statement and the cache files the expansion depends on.
pub struct Described {
    /// The description.
    pub describe: Describe,
    /// Cache/fingerprint files to `include_bytes!`, when they exist.
    pub files: Vec<PathBuf>,
}

/// Describe `sql` for database `alias`.
///
/// # Errors
/// A message for the macro to report at the SQL literal.
pub fn describe(alias: &str, sql: &str) -> Result<Described, String> {
    let dir = cache_dir()?;
    let url = database_url(alias);
    describe_at(&dir, alias, sql, url.as_deref(), offline(), prepare())
}

fn describe_at(
    dir: &Path,
    alias: &str,
    sql: &str,
    url: Option<&str>,
    is_offline: bool,
    is_prepare: bool,
) -> Result<Described, String> {
    let file = dir.join(format!("query-{}.json", key(alias, sql)));
    let fp_file = fingerprint_file(dir, alias);
    if let (Some(url), false) = (url, is_offline) {
        let (db, describe, schema_fingerprint) = live(url, sql, is_prepare)?;
        if is_prepare {
            let entry = Entry {
                version: VERSION,
                alias: alias.to_owned(),
                db,
                sql: sql.to_owned(),
                schema_fingerprint: Some(schema_fingerprint.clone()),
                describe,
            };
            write(&file, &entry)?;
            write_text(&fp_file, &format!("{schema_fingerprint}\n"))?;
            return Ok(Described {
                describe: entry.describe,
                files: vec![file, fp_file],
            });
        }
        let mut files = Vec::new();
        if file.exists() {
            files.push(file);
        }
        if fp_file.exists() {
            files.push(fp_file);
        }
        return Ok(Described { describe, files });
    }
    read_offline(dir, &file, &fp_file, alias, sql)
}

fn is_readonly_err(err: &std::io::Error) -> bool {
    use std::io::ErrorKind;
    matches!(
        err.kind(),
        ErrorKind::ReadOnlyFilesystem | ErrorKind::PermissionDenied
    )
}

fn open_ro(path: &Path) -> std::io::Result<Option<std::fs::File>> {
    match std::fs::File::open(path) {
        Ok(file) => Ok(Some(file)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn lock_shared(dir: &Path) -> Result<Option<std::fs::File>, String> {
    if !dir.is_dir() {
        return Ok(None);
    }
    let lock_path = siderite_orm::typed::cache_lock_path(dir);
    let display = lock_path.display();
    let err = |e: std::io::Error| format!("cannot lock {display}: {e}");
    let file = if let Some(file) = open_ro(&lock_path).map_err(err)? {
        file
    } else {
        let open = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path);
        match open {
            Ok(file) => file,
            Err(e) if is_readonly_err(&e) => {
                let Some(file) = open_ro(&lock_path).map_err(err)? else {
                    return Ok(None);
                };
                file
            }
            Err(e) => return Err(err(e)),
        }
    };
    file.lock_shared().map_err(err)?;
    Ok(Some(file))
}

fn read_offline(
    dir: &Path,
    file: &Path,
    fp_file: &Path,
    alias: &str,
    // The SQL string being verified.
    sql: &str,
) -> Result<Described, String> {
    let _guard = lock_shared(dir)?;
    let text = std::fs::read_to_string(file).map_err(|_| {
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
    if entry.version != VERSION || entry.sql != sql || entry.alias != alias {
        return Err(format!(
            "stale offline entry {}; run `siderite sql prepare`",
            file.display()
        ));
    }
    let Some(entry_fp) = entry.schema_fingerprint.as_deref() else {
        return Err(format!(
            "stale offline entry {} (missing schema fingerprint); run \
             `siderite sql prepare`",
            file.display()
        ));
    };
    let current_fp = std::fs::read_to_string(fp_file)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            format!(
                "stale offline entry {} (missing {}); run \
                 `siderite sql prepare`",
                file.display(),
                fp_file.display()
            )
        })?;
    if entry_fp != current_fp {
        return Err(format!(
            "stale offline entry {} (schema fingerprint changed); run \
             `siderite sql prepare`",
            file.display()
        ));
    }
    Ok(Described {
        describe: entry.describe,
        files: vec![file.to_path_buf(), fp_file.to_path_buf()],
    })
}

fn fingerprint_file(dir: &Path, alias: &str) -> PathBuf {
    if alias == "default" {
        dir.join("schema.fingerprint")
    } else {
        dir.join(format!("schema-{alias}.fingerprint"))
    }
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
    let text = serde_json::to_string_pretty(entry);
    let mut text = text.map_err(|e| e.to_string())?;
    text.push('\n');
    write_text(file, &text)
}

fn write_text(file: &Path, text: &str) -> Result<(), String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let failed = |e: std::io::Error| format!("{}: {e}", file.display());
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
fn live(
    url: &str,
    sql: &str,
    with_fingerprint: bool,
) -> Result<(String, Describe, String), String> {
    live::describe(url, sql, with_fingerprint)
}

#[cfg(not(feature = "live"))]
fn live(
    _url: &str,
    _sql: &str,
    _with_fingerprint: bool,
) -> Result<(String, Describe, String), String> {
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

    /// The database kind, the description, and the schema fingerprint.
    type Described = (String, Describe, String);

    pub(super) fn describe(
        url: &str,
        sql: &str,
        with_fingerprint: bool,
    ) -> Result<Described, String> {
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
        if !with_fingerprint {
            let described = describe_once(runtime, url, &backend, sql)?;
            return Ok((db, described, String::new()));
        }
        for _ in 0..3 {
            let fp_before = fetch_fp(runtime, url, &backend)?;
            let described = describe_once(runtime, url, &backend, sql)?;
            let fp_after = fetch_fp(runtime, url, &backend)?;
            if fp_before == fp_after {
                return Ok((db, described, fp_after));
            }
        }
        Err("database schema changed while describing query; rerun \
             `siderite sql prepare`"
            .into())
    }

    fn describe_once(
        runtime: &Runtime,
        url: &str,
        backend: &Arc<dyn Introspect>,
        sql: &str,
    ) -> Result<Describe, String> {
        let described = runtime.block_on(backend.describe(sql));
        if described.is_err() {
            // The connection may be the problem (a restarted server, a
            // dropped socket): the next expansion opens a fresh one.
            evict(url, backend);
        }
        described.map_err(rejected)
    }

    fn fetch_fp(
        runtime: &Runtime,
        url: &str,
        backend: &Arc<dyn Introspect>,
    ) -> Result<String, String> {
        let res = runtime.block_on(backend.schema_fingerprint());
        if res.is_err() {
            evict(url, backend);
        }
        res.map_err(|e| format!("cannot fingerprint the schema: {e}"))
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

#[cfg(test)]
mod tests {
    use super::*;
    use siderite_orm::typed::{ColumnInfo, Kind};

    fn sample_describe() -> Describe {
        Describe {
            params: vec![Kind::Int],
            columns: vec![ColumnInfo {
                name: "id".into(),
                kind: Kind::Int,
                nullable: false,
            }],
        }
    }

    #[test]
    fn offline_entry_rejects_schema_fingerprint_mismatch() {
        let tmp = std::env::temp_dir();
        let dir = tmp.join(format!("siderite-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sql = "SELECT id FROM todos WHERE id = ?";
        let file = dir.join(format!("query-{}.json", key("default", sql)));
        let fp = fingerprint_file(&dir, "default");
        let entry = Entry {
            version: VERSION,
            alias: "default".into(),
            db: "sqlite".into(),
            sql: sql.into(),
            schema_fingerprint: Some("sha256:aaa".into()),
            describe: sample_describe(),
        };
        assert!(write(&file, &entry).is_ok());
        assert!(write_text(&fp, "sha256:aaa\n").is_ok());
        assert!(describe_at(&dir, "default", sql, None, true, false).is_ok());

        assert!(write_text(&fp, "sha256:bbb\n").is_ok());
        let err = describe_at(&dir, "default", sql, None, true, false)
            .err()
            .unwrap_or_default();
        assert!(err.contains("schema fingerprint changed"), "{err}");
        let _ = std::fs::remove_file(&fp);
        let missing = describe_at(&dir, "default", sql, None, true, false)
            .err()
            .unwrap_or_default();
        assert!(missing.contains("missing"), "{missing}");

        assert!(write_text(&fp, "   \n").is_ok());
        let empty = describe_at(&dir, "default", sql, None, true, false)
            .err()
            .unwrap_or_default();
        assert!(empty.contains("missing"), "{empty}");

        let legacy = Entry {
            version: VERSION,
            alias: "default".into(),
            db: "sqlite".into(),
            sql: sql.into(),
            schema_fingerprint: None,
            describe: sample_describe(),
        };
        assert!(write(&file, &legacy).is_ok());
        assert!(write_text(&fp, "sha256:aaa\n").is_ok());
        let leg_err = describe_at(&dir, "default", sql, None, true, false)
            .err()
            .unwrap_or_default();
        assert!(leg_err.contains("missing schema fingerprint"), "{leg_err}");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::remove_file(dir.join(".lock"));
            assert!(write(&file, &entry).is_ok());
            assert!(write_text(&fp, "sha256:aaa\n").is_ok());
            let ro_dir = std::fs::Permissions::from_mode(0o555);
            std::fs::set_permissions(&dir, ro_dir).ok();
            let got = describe_at(&dir, "default", sql, None, true, false);
            assert!(got.is_ok());
            let rw_dir = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(&dir, rw_dir.clone()).ok();
            let lock_file = dir.join(".lock");
            assert!(std::fs::write(&lock_file, "").is_ok());
            let ro_lock = std::fs::Permissions::from_mode(0o444);
            std::fs::set_permissions(&lock_file, ro_lock).ok();
            let ro_dir = std::fs::Permissions::from_mode(0o555);
            std::fs::set_permissions(&dir, ro_dir).ok();
            let got = describe_at(&dir, "default", sql, None, true, false);
            assert!(got.is_ok());
            std::fs::set_permissions(&dir, rw_dir).ok();
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}

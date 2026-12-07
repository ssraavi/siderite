//! Offline cache entries, locks, and publication.

use crate::error::CliError;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

/// Remove the cache entries of `dir`, creating it if needed.
pub(super) fn clear(dir: &Path) -> Result<(), CliError> {
    let io = io_error(dir);
    std::fs::create_dir_all(dir).map_err(&io)?;
    for name in entries(dir)?.keys() {
        std::fs::remove_file(dir.join(name)).map_err(&io)?;
    }
    Ok(())
}

/// Cache entries by file name, with their contents.
pub(super) type Entries = BTreeMap<String, String>;

/// An I/O error naming `dir`.
pub(super) fn io_error(dir: &Path) -> impl Fn(io::Error) -> CliError + '_ {
    move |e| CliError::Io(format!("{}: {e}", dir.display()))
}

fn is_cache_file(name: &str) -> bool {
    (name.starts_with("query-") && name.ends_with(".json"))
        || name == "schema.fingerprint"
        || (name.starts_with("schema-") && name.ends_with(".fingerprint"))
}

pub(super) fn entries_strict(dir: &Path) -> Result<Entries, CliError> {
    let io = io_error(dir);
    let mut found = BTreeMap::new();
    let listing = std::fs::read_dir(dir).map_err(&io)?;
    for entry in listing {
        let path = entry.map_err(&io)?.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if is_cache_file(name) {
            let text = std::fs::read_to_string(&path).map_err(&io)?;
            found.insert(name.to_owned(), text);
        }
    }
    Ok(found)
}

/// The `query-*.json` and `schema*.fingerprint` entries of `dir` and
/// their contents.
pub(super) fn entries(dir: &Path) -> Result<Entries, CliError> {
    if !dir.exists() {
        return Ok(BTreeMap::new());
    }
    entries_strict(dir)
}

pub(super) fn read_fingerprints(
    // Offline cache directory.
    dir: &Path,
) -> Result<BTreeMap<String, String>, CliError> {
    let mut out = BTreeMap::new();
    for (name, text) in entries(dir)? {
        if name.ends_with(".fingerprint") {
            out.insert(name, text);
        }
    }
    Ok(out)
}

pub(super) async fn lock_cache(dir: &Path) -> Result<File, CliError> {
    let lock_path = siderite_orm::typed::cache_lock_path(dir);
    let err_path = lock_path.clone();
    tokio::task::spawn_blocking(move || {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(io_error(&lock_path))?;
        file.lock().map_err(io_error(&lock_path))?;
        Ok(file)
    })
    .await
    .map_err(|e| CliError::Io(format!("{}: {e}", err_path.display())))?
}

async fn lock_cache_shared(dir: &Path) -> Result<Option<File>, CliError> {
    let lock_path = siderite_orm::typed::cache_lock_path(dir);
    let err_path = lock_path.clone();
    tokio::task::spawn_blocking(move || {
        use std::io::ErrorKind;
        let ro = |e: &std::io::Error| {
            matches!(
                e.kind(),
                ErrorKind::ReadOnlyFilesystem | ErrorKind::PermissionDenied
            )
        };
        let file = match File::open(&lock_path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let open = OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .open(&lock_path);
                match open {
                    Ok(file) => file,
                    Err(e) if ro(&e) => match File::open(&lock_path) {
                        Ok(file) => file,
                        Err(e2) if e2.kind() == ErrorKind::NotFound => {
                            return Ok(None);
                        }
                        Err(e2) => return Err(io_error(&lock_path)(e2)),
                    },
                    Err(e) => return Err(io_error(&lock_path)(e)),
                }
            }
            Err(e) => return Err(io_error(&lock_path)(e)),
        };
        file.lock_shared().map_err(io_error(&lock_path))?;
        Ok(Some(file))
    })
    .await
    .map_err(|e| CliError::Io(format!("{}: {e}", err_path.display())))?
}

pub(super) async fn snapshot_shared(dir: &Path) -> Result<Entries, CliError> {
    if !dir.is_dir() {
        return Ok(BTreeMap::new());
    }
    let _guard = lock_cache_shared(dir).await?;
    entries(dir)
}

#[derive(Deserialize)]
pub(super) struct EntryHeader {
    pub(super) alias: String,
    #[serde(default)]
    pub(super) schema_fingerprint: Option<String>,
}

pub(super) fn fingerprint_filename(alias: &str) -> String {
    if alias == "default" {
        String::from("schema.fingerprint")
    } else {
        format!("schema-{alias}.fingerprint")
    }
}

pub(super) fn check_cache(dir: &Path, set: &Entries) -> Result<(), CliError> {
    for (name, text) in set {
        if !name.starts_with("query-") {
            continue;
        }
        let parse_err = |e| CliError::Io(format!("{name}: invalid JSON: {e}"));
        let header: EntryHeader = serde_json::from_str(text)
            // Keep under 80 columns.
            .map_err(parse_err)?;
        let Some(entry_fp) = header.schema_fingerprint.as_deref() else {
            return Err(CliError::Io(format!(
                "{}: missing schema_fingerprint in {}",
                name,
                dir.display()
            )));
        };
        let fp_name = fingerprint_filename(&header.alias);
        let Some(recorded) = set.get(&fp_name) else {
            return Err(CliError::Io(format!(
                "missing {fp_name} for alias `{}` in {}",
                header.alias,
                dir.display()
            )));
        };
        if recorded.trim() != entry_fp {
            return Err(CliError::Io(format!(
                "{name} recorded schema_fingerprint {entry_fp}, which does \
                 not match {fp_name} ({})",
                recorded.trim()
            )));
        }
    }
    Ok(())
}

fn alias_url(alias: &str) -> Option<String> {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    if alias == "default" {
        var("SIDERITE_DATABASE_URL").or_else(|| var("DATABASE_URL"))
    } else {
        let upper = alias.to_ascii_uppercase();
        let name = format!("SIDERITE_DATABASE_URL_{upper}");
        var(&name)
    }
}

fn alias_from_fp_file(name: &str) -> Option<&str> {
    if name == "schema.fingerprint" {
        return Some("default");
    }
    name.strip_prefix("schema-")
        .and_then(|s| s.strip_suffix(".fingerprint"))
}

async fn verify_live_matches(fresh: &Entries) -> Result<(), CliError> {
    for (name, text) in fresh {
        let Some(alias) = alias_from_fp_file(name) else {
            continue;
        };
        let Some(url) = alias_url(alias) else {
            continue;
        };
        let opened = siderite_backends::any::introspector(&url).await;
        use siderite_backends::any::AnyError;
        let backend = match opened {
            Ok((_, b)) => b,
            Err(AnyError::Disabled { kind, feature }) => {
                let cli_feature = match kind {
                    siderite_orm::BackendKind::Postgres => "postgres",
                    siderite_orm::BackendKind::MySql => "mysql",
                    _ => feature,
                };
                return Err(CliError::Io(format!(
                    "cannot revalidate `{alias}` ({kind:?}): rebuild with \
                     `--features {cli_feature}`"
                )));
            }
            Err(err) => {
                return Err(CliError::Io(format!(
                    "cannot verify schema fingerprint for `{alias}`: {err}"
                )));
            }
        };
        let fp_err = |e| CliError::Io(format!("cannot check `{alias}`: {e}"));
        let live_fp = backend.schema_fingerprint().await.map_err(fp_err)?;
        if live_fp != text.trim() {
            return Err(CliError::Io(format!(
                "database schema for `{alias}` changed while prepare ran; \
                 rerun `siderite sql prepare`"
            )));
        }
    }
    Ok(())
}

pub(super) async fn publish(
    staging: &Path,
    cache: &Path,
    fresh: &Entries,
    pre_fps: &BTreeMap<String, String>,
) -> Result<(), CliError> {
    let io = io_error(cache);
    std::fs::create_dir_all(cache).map_err(&io)?;
    let _guard = lock_cache(cache).await?;
    let current_staging = entries_strict(staging)?;
    if current_staging != *fresh {
        return Err(CliError::Io(
            "staging directory changed during prepare; rerun `siderite sql \
             prepare`"
                .into(),
        ));
    }
    let now_fps = read_fingerprints(cache)?;
    if now_fps != *pre_fps {
        return Err(CliError::Io(
            "offline cache fingerprint changed during prepare; rerun \
             `siderite sql prepare`"
                .into(),
        ));
    }
    verify_live_matches(fresh).await?;
    let backup = entries(cache)?;
    let apply = (|| -> Result<(), CliError> {
        for (name, text) in fresh {
            let dest = cache.join(name);
            crate::fsio::write_atomic(&dest, text.as_bytes(), true)?;
        }
        for old_name in entries(cache)?.keys() {
            if !fresh.contains_key(old_name) {
                std::fs::remove_file(cache.join(old_name)).map_err(&io)?;
            }
        }
        Ok(())
    })();
    if let Err(err) = apply {
        for (name, text) in &backup {
            let dest = cache.join(name);
            let _ = crate::fsio::write_atomic(&dest, text.as_bytes(), true);
        }
        if let Ok(existing) = entries(cache) {
            for extra in existing.keys() {
                if !backup.contains_key(extra) {
                    let _ = std::fs::remove_file(cache.join(extra));
                }
            }
        }
        return Err(err);
    }
    Ok(())
}

/// What differs between the committed cache and a fresh one.
pub(super) fn compare(committed: &Entries, fresh: &Entries) -> Vec<String> {
    let mut problems = Vec::new();
    for (name, text) in fresh {
        match committed.get(name) {
            None => problems.push(format!("missing: {name}")),
            Some(old) if old != text => {
                problems.push(format!("changed: {name}"));
            }
            Some(_) => {}
        }
    }
    for name in committed.keys().filter(|name| !fresh.contains_key(*name)) {
        problems.push(format!("unused: {name}"));
    }
    problems
}

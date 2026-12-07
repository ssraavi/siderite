//! Refresh the offline schema fingerprint after migrations.

use super::cache::{EntryHeader, fingerprint_filename, io_error, lock_cache};
use crate::error::CliError;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

fn is_in_memory_sqlite(url: &str) -> bool {
    let Some(kind) = siderite_backends::any::backend_kind(url) else {
        return false;
    };
    if kind != siderite_orm::BackendKind::Sqlite {
        return false;
    }
    let after_scheme = url.split_once(':').map_or(url, |(_, rest)| rest);
    let path = after_scheme.split('?').next().unwrap_or("");
    let trimmed = path.strip_prefix("//").unwrap_or(path);
    let has_mem_param = url.split_once('?').is_some_and(|(_, q)| {
        // Explicit URI `mode=memory`.
        q.split('&').any(|pair| pair == "mode=memory")
    });
    trimmed.is_empty() || trimmed == ":memory:" || has_mem_param
}

/// Write the live database's schema fingerprint into `.siderite/` when
/// an offline cache exists (or `offline_dir` is given), so later macro
/// builds recompile against the updated schema.
pub(crate) async fn refresh_fingerprint(
    app_dir: Option<&Path>,
    migrations_dir: &Path,
    offline_dir: Option<&Path>,
    alias: Option<&str>,
    url: &str,
) -> Result<(), CliError> {
    if is_in_memory_sqlite(url) {
        return Ok(());
    }
    let dir = match offline_dir {
        Some(dir) => dir.to_path_buf(),
        None => {
            let Some(existing) = find_cache_dir(app_dir, migrations_dir) else {
                return Ok(());
            };
            existing
        }
    };
    std::fs::create_dir_all(&dir).map_err(io_error(&dir))?;
    let _guard = lock_cache(&dir).await?;
    let introspector = match siderite_backends::any::introspector(url).await {
        Ok((_, backend)) => backend,
        Err(
            siderite_backends::any::AnyError::Unsupported { .. }
            | siderite_backends::any::AnyError::Disabled { .. },
        ) => return Ok(()),
        Err(err) => {
            return Err(CliError::Io(format!(
                "cannot refresh schema fingerprint: {err}"
            )));
        }
    };
    let fp_err = |e| {
        let msg = format!("cannot refresh schema fingerprint: {e}");
        CliError::Io(msg)
    };
    let fingerprint = introspector.schema_fingerprint().await.map_err(fp_err)?;
    let alias_key = alias.unwrap_or("default");
    let name = fingerprint_filename(alias_key);
    let target = dir.join(name);
    let content = format!("{fingerprint}\n");
    if !std::fs::read_to_string(&target).is_ok_and(|old| old == content) {
        crate::fsio::write_atomic(&target, content.as_bytes(), true)?;
    }
    invalidate_legacy_entries(&dir, alias_key)?;
    Ok(())
}

fn invalidate_legacy_entries(dir: &Path, alias: &str) -> Result<(), CliError> {
    let io = io_error(dir);
    let Ok(listing) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    let now = SystemTime::now();
    for item in listing {
        let path = item.map_err(&io)?.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !(name.starts_with("query-") && name.ends_with(".json")) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(header) = serde_json::from_str::<EntryHeader>(&text) else {
            continue;
        };
        if header.alias == alias
            && header.schema_fingerprint.is_none()
            && let Ok(file) = OpenOptions::new().write(true).open(&path)
        {
            let _ = file.set_modified(now);
        }
    }
    Ok(())
}

fn find_cache_dir(
    app_dir: Option<&Path>,
    // Migration files directory.
    migrations_dir: &Path,
) -> Option<PathBuf> {
    if let Some(app) = app_dir
        && let Some(found) = app
            .ancestors()
            .map(|ancestor| ancestor.join(".siderite"))
            .find(|candidate| candidate.is_dir())
    {
        return Some(found);
    }
    let from_migrations = if migrations_dir.is_absolute() {
        migrations_dir
            .parent()
            .unwrap_or(migrations_dir)
            .to_path_buf()
    } else {
        app_dir?
            .join(migrations_dir)
            .parent()
            .map(Path::to_path_buf)?
    };
    from_migrations
        .ancestors()
        .map(|ancestor| ancestor.join(".siderite"))
        .find(|candidate| candidate.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn refresh_fingerprint_updates_cache() -> Result<(), CliError> {
        let tmp = std::env::temp_dir();
        let root = tmp.join(format!("siderite-fp-cli-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let migrations = root.join("migrations");
        let cache = root.join(".siderite");
        std::fs::create_dir_all(&migrations).map_err(io_error(&migrations))?;
        std::fs::create_dir_all(&cache).map_err(io_error(&cache))?;

        let db_file = root.join("app.db");
        let url = format!("sqlite://{}?mode=rwc", db_file.display());
        let db = siderite_backends::any::connect(&url)
            .await
            .map_err(|e| CliError::Io(e.to_string()))?;
        db.execute_script("CREATE TABLE items (id INTEGER PRIMARY KEY);")
            .await
            .map_err(|e| CliError::Io(e.to_string()))?;

        refresh_fingerprint(Some(&root), &migrations, None, None, &url).await?;
        let fp_path = cache.join("schema.fingerprint");
        let read_fp = || std::fs::read_to_string(&fp_path);
        let first = read_fp().map_err(io_error(&fp_path))?;
        assert!(first.trim().starts_with("sha256:"), "{first}");

        refresh_fingerprint(
            Some(&root),
            &migrations,
            Some(&cache),
            None,
            "sqlite::memory:",
        )
        .await?;
        assert_eq!(read_fp().map_err(io_error(&fp_path))?, first);

        let ext = root.join("ext");
        let ext_mig = ext.join("migrations");
        let ext_cache = ext.join(".siderite");
        std::fs::create_dir_all(&ext_mig).map_err(io_error(&ext_mig))?;
        std::fs::create_dir_all(&ext_cache).map_err(io_error(&ext_cache))?;
        assert_eq!(find_cache_dir(Some(&root), &ext_mig), Some(cache.clone()));

        db.execute_script("ALTER TABLE items ADD COLUMN title TEXT;")
            .await
            .map_err(|e| CliError::Io(e.to_string()))?;
        refresh_fingerprint(Some(&root), &migrations, None, None, &url).await?;
        let second = read_fp().map_err(io_error(&fp_path))?;
        assert_ne!(first, second);

        let legacy_path = cache.join("query-legacy.json");
        std::fs::write(&legacy_path, r#"{"alias":"default","sql":"SELECT 1"}"#)
            .map_err(io_error(&legacy_path))?;
        let past = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(10);
        OpenOptions::new()
            .write(true)
            .open(&legacy_path)
            .and_then(|f| f.set_modified(past))
            .map_err(io_error(&legacy_path))?;
        refresh_fingerprint(Some(&root), &migrations, None, None, &url).await?;
        let updated_mtime = std::fs::metadata(&legacy_path)
            .and_then(|m| m.modified())
            .map_err(io_error(&legacy_path))?;
        assert!(updated_mtime > past);

        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }
}

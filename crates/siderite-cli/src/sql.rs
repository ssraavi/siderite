//! `siderite sql prepare [--check]`: refresh, or verify, the offline cache
//! the `query!` macros compile from.
//!
//! `prepare` runs `cargo check` into a per-run staging directory under the
//! target directory with `SIDERITE_PREPARE=1`, checks that every entry agrees
//! with a single schema fingerprint per alias (and that neither the cache
//! nor the live database changed mid-run), and publishes into `.siderite/`
//! (or `SIDERITE_OFFLINE_DIR`) under a lock shared with offline builds,
//! removing obsolete entries.
//!
//! `--check` prepares into a scratch directory under the target directory
//! and compares: a missing, changed or unused entry fails with exit code 1
//! and leaves `.siderite/` untouched, for CI.

use crate::error::CliError;
use crate::target::ProjectArgs;
use crate::workspace::{self, Workspace};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

/// The command line `siderite sql` accepts.
const USAGE: &str = "usage: siderite [--manifest-path PATH] sql prepare \
                     [--check] [-- CARGO_ARGS]";

/// `siderite sql prepare --help`.
const HELP: &str = "Refresh the query! offline cache (.siderite/).

Describes every query!, query_as! and query_scalar! statement against the
configured database (DATABASE_URL, SIDERITE_DATABASE_URL[_ALIAS]) and
rewrites the cache entries. Arguments after `--` go to `cargo check`.

Options:
  --check               Compare with a fresh cache instead; exit 1 on drift
  --manifest-path PATH  Workspace or package manifest to prepare
  -h, --help            Show this help";

/// The packages whose dependencies make them use the SQL macros.
const MACRO_USERS: [&str; 2] = ["siderite-web", "siderite-sql-macros"];

/// Run `siderite sql ...`.
///
/// Args:
///     raw: Arguments after `siderite`, project flags removed.
///     cwd: Working directory.
///     project: `--manifest-path` (`--package` and `--bin` do not apply).
///
/// Returns:
///     The exit code.
///
/// # Errors
/// Usage errors, or a failure to run Cargo.
pub async fn run(
    // Arguments after `siderite`.
    raw: &[String],
    cwd: &Path,
    project: &ProjectArgs,
) -> Result<u8, CliError> {
    let offline = std::env::var_os("SIDERITE_OFFLINE_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    run_at(raw, cwd, project, offline.as_deref()).await
}

async fn run_at(
    raw: &[String],
    cwd: &Path,
    project: &ProjectArgs,
    offline_dir: Option<&Path>,
) -> Result<u8, CliError> {
    let args: Vec<&str> = raw.iter().skip(1).map(String::as_str).collect();
    let (check, forwarded) = match args.as_slice() {
        ["prepare", rest @ ..] => match split_flags(rest)? {
            Flags::Help => {
                println!("{HELP}");
                return Ok(0);
            }
            Flags::Run { check, forwarded } => (check, forwarded),
        },
        [] | ["--help" | "-h"] => {
            println!("{USAGE}\n\n{HELP}");
            return Ok(0);
        }
        _ => return Err(CliError::usage(USAGE)),
    };
    if project.package.is_some() || project.bin.is_some() {
        return Err(CliError::usage(
            "--package and --bin do not apply to `sql prepare`; it covers \
             the whole workspace (use --manifest-path to pick one)",
        ));
    }
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let manifest = project.manifest_path.as_deref();
    let workspace = workspace::load(&cargo, cwd, manifest)?;
    let root = workspace.root.clone().unwrap_or_else(|| cwd.to_path_buf());
    let default_dir = root.join(".siderite");
    let cache = offline_dir.map_or(default_dir, Path::to_path_buf);
    let target = workspace
        .target_dir
        .clone()
        .unwrap_or_else(|| root.join("target"));
    let users = macro_users(&workspace);
    if !check {
        let dir_name = crate::fsio::unique_name("siderite-sql-prepare", "");
        let staging = TempDir::new(&target.join(dir_name))?;
        let pre_fps = read_fingerprints(&cache)?;
        let count = prepare(&cargo, &root, &staging.0, &users, &forwarded)?;
        let fresh = entries_strict(&staging.0)?;
        verify_consistent(&staging.0, &fresh)?;
        publish(&staging.0, &cache, &fresh, &pre_fps).await?;
        println!(
            "wrote {count} query entr{} to {}",
            plural(count),
            cache.display()
        );
        return Ok(0);
    }
    let check_name = crate::fsio::unique_name("siderite-sql-check", "");
    let scratch = TempDir::new(&target.join(check_name))?;
    prepare(&cargo, &root, &scratch.0, &users, &forwarded)?;
    let fresh = entries_strict(&scratch.0)?;
    verify_consistent(&scratch.0, &fresh)?;
    let committed = snapshot_cache_shared(&cache).await?;
    let problems = compare(&committed, &fresh);
    if problems.is_empty() {
        println!("{} is up to date", cache.display());
        return Ok(0);
    }
    for problem in &problems {
        println!("{problem}");
    }
    println!("run `siderite sql prepare` to refresh {}", cache.display());
    Ok(1)
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "y" } else { "ies" }
}

/// What `sql prepare`'s own flags ask for.
#[derive(Debug, PartialEq, Eq)]
enum Flags {
    /// `--help` or `-h` before any `--`.
    Help,
    /// Prepare (or `--check`), forwarding the arguments after `--`.
    Run {
        /// `--check` was given.
        check: bool,
        /// Arguments for `cargo check`.
        forwarded: Vec<String>,
    },
}

/// Parse `sql prepare`'s flags.
///
/// Args:
///     rest: Arguments after `prepare`.
///
/// Returns:
///     Help, or the run settings.
///
/// # Errors
/// An unknown flag before `--`.
fn split_flags(rest: &[&str]) -> Result<Flags, CliError> {
    let mut check = false;
    let mut iter = rest.iter();
    for arg in iter.by_ref() {
        match *arg {
            "--check" => check = true,
            "--help" | "-h" => return Ok(Flags::Help),
            "--" => break,
            other => {
                return Err(CliError::usage(format!(
                    "unknown argument `{other}` for `sql prepare`\n{USAGE}"
                )));
            }
        }
    }
    let forwarded = iter.map(|arg| (*arg).to_owned()).collect();
    Ok(Flags::Run { check, forwarded })
}

/// Workspace packages that depend on the macros, directly or through the
/// framework.
fn macro_users(workspace: &Workspace) -> Vec<String> {
    workspace
        .packages
        .iter()
        .filter(|package| {
            package
                .dependencies
                .iter()
                .any(|dep| MACRO_USERS.contains(&dep.as_str()))
        })
        .map(|package| package.name.clone())
        .collect()
}

/// Regenerate every entry into `dir`.
///
/// Returns:
///     How many entries were written.
fn prepare(
    cargo: &str,
    root: &Path,
    dir: &Path,
    users: &[String],
    forwarded: &[String],
) -> Result<usize, CliError> {
    clear(dir)?;
    for package in users {
        // The macros only run when their crate compiles again.
        cargo_run(cargo, root, &["clean", "-q", "-p", package], dir)?;
    }
    let mut check = vec!["check", "--workspace", "--all-targets"];
    check.extend(forwarded.iter().map(String::as_str));
    cargo_run(cargo, root, &check, dir)?;
    let count = entries(dir)?
        .keys()
        .filter(|name| name.starts_with("query-"))
        .count();
    Ok(count)
}

/// Remove the cache entries of `dir`, creating it if needed.
fn clear(dir: &Path) -> Result<(), CliError> {
    let io = io_error(dir);
    std::fs::create_dir_all(dir).map_err(&io)?;
    for name in entries(dir)?.keys() {
        std::fs::remove_file(dir.join(name)).map_err(&io)?;
    }
    Ok(())
}

fn cargo_run(
    // The Cargo executable.
    cargo: &str,
    root: &Path,
    args: &[&str],
    dir: &Path,
) -> Result<(), CliError> {
    let status = Command::new(cargo)
        .args(args)
        .current_dir(root)
        .env("SIDERITE_PREPARE", "1")
        .env("SIDERITE_OFFLINE_DIR", dir)
        .env_remove("SIDERITE_OFFLINE")
        .status()
        .map_err(|err| workspace::spawn_error("cargo", &err))?;
    if status.success() {
        Ok(())
    } else {
        Err(CliError::Io(format!("`cargo {}` failed", args.join(" "))))
    }
}

/// Cache entries by file name, with their contents.
type Entries = BTreeMap<String, String>;

/// An I/O error naming `dir`.
fn io_error(dir: &Path) -> impl Fn(std::io::Error) -> CliError + '_ {
    move |e| CliError::Io(format!("{}: {e}", dir.display()))
}

fn is_cache_file(name: &str) -> bool {
    (name.starts_with("query-") && name.ends_with(".json"))
        || name == "schema.fingerprint"
        || (name.starts_with("schema-") && name.ends_with(".fingerprint"))
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(path: &Path) -> Result<Self, CliError> {
        std::fs::create_dir_all(path).map_err(io_error(path))?;
        Ok(Self(path.to_path_buf()))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn entries_strict(dir: &Path) -> Result<Entries, CliError> {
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
fn entries(dir: &Path) -> Result<Entries, CliError> {
    if !dir.exists() {
        return Ok(BTreeMap::new());
    }
    entries_strict(dir)
}

fn read_fingerprints(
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

fn fingerprint_filename(alias: &str) -> String {
    if alias == "default" {
        String::from("schema.fingerprint")
    } else {
        format!("schema-{alias}.fingerprint")
    }
}

async fn lock_cache(dir: &Path) -> Result<File, CliError> {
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

async fn snapshot_cache_shared(dir: &Path) -> Result<Entries, CliError> {
    if !dir.is_dir() {
        return Ok(BTreeMap::new());
    }
    let _guard = lock_cache_shared(dir).await?;
    entries(dir)
}

#[derive(Deserialize)]
struct EntryHeader {
    alias: String,
    #[serde(default)]
    schema_fingerprint: Option<String>,
}

fn verify_consistent(dir: &Path, found: &Entries) -> Result<(), CliError> {
    for (name, text) in found {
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
        let Some(recorded) = found.get(&fp_name) else {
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

async fn publish(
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

/// What differs between the committed cache and a fresh one.
fn compare(committed: &Entries, fresh: &Entries) -> Vec<String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn compare_names_every_difference() {
        let committed = map(&[("query-a.json", "1"), ("query-b.json", "2")]);
        let fresh = map(&[
            ("query-a.json", "1"),
            ("query-b.json", "3"),
            ("query-c.json", "4"),
        ]);
        assert_eq!(
            compare(&committed, &fresh),
            ["changed: query-b.json", "missing: query-c.json"]
        );
        let unused = compare(&committed, &map(&[("query-a.json", "1")]));
        assert_eq!(unused, ["unused: query-b.json"]);
        assert!(compare(&committed, &committed).is_empty());
    }

    #[test]
    fn flags_and_forwarded_arguments() -> Result<(), CliError> {
        let run = |check, forwarded: &[&str]| Flags::Run {
            check,
            forwarded: forwarded.iter().map(|a| (*a).to_owned()).collect(),
        };
        assert_eq!(split_flags(&["--check"])?, run(true, &[]));
        assert_eq!(
            split_flags(&["--", "--features", "x"])?,
            run(false, &["--features", "x"])
        );
        assert_eq!(split_flags(&["--help"])?, Flags::Help);
        assert_eq!(split_flags(&["--check", "-h"])?, Flags::Help);
        assert_eq!(split_flags(&["--", "--help"])?, run(false, &["--help"]));
        assert!(split_flags(&["--bogus"]).is_err());
        Ok(())
    }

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

    #[tokio::test]
    async fn verify_and_publish_preserve_integrity() -> Result<(), CliError> {
        let tmp = std::env::temp_dir();
        let root = tmp.join(format!("siderite-pub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let staging = root.join("staging");
        let cache = root.join("cache");
        std::fs::create_dir_all(&staging).map_err(io_error(&staging))?;
        std::fs::create_dir_all(&cache).map_err(io_error(&cache))?;

        let stale = cache.join("query-old.json");
        std::fs::write(&stale, "{}").map_err(io_error(&stale))?;

        let fp = staging.join("schema-unit.fingerprint");
        let good = staging.join("query-good.json");
        std::fs::write(&fp, "sha256:111\n").map_err(io_error(&fp))?;
        std::fs::write(
            &good,
            r#"{"alias":"unit","schema_fingerprint":"sha256:111"}"#,
        )
        .map_err(io_error(&good))?;
        let staged = entries_strict(&staging)?;
        verify_consistent(&staging, &staged)?;
        let pre_fps = read_fingerprints(&cache)?;
        publish(&staging, &cache, &staged, &pre_fps).await?;
        assert!(!stale.exists());
        assert!(cache.join("query-good.json").exists());
        assert!(cache.join("schema-unit.fingerprint").exists());

        let stale_fp = "schema-unit.fingerprint";
        let stale_pre = map(&[(stale_fp, "sha256:000\n")]);
        assert!(
            publish(&staging, &cache, &staged, &stale_pre)
                .await
                .is_err()
        );

        let bad = map(&[
            (
                "query-bad.json",
                r#"{"alias":"unit","schema_fingerprint":"sha256:222"}"#,
            ),
            ("schema-unit.fingerprint", "sha256:111\n"),
        ]);
        assert!(verify_consistent(&staging, &bad).is_err());

        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[tokio::test]
    async fn sql_prepare_runs_inside_tokio_runtime() -> Result<(), CliError> {
        let tmp = std::env::temp_dir();
        let pid = std::process::id();
        let root = tmp.join(format!("siderite-prep-rt-{pid}"));
        let _ = std::fs::remove_dir_all(&root);
        let src = root.join("src");
        std::fs::create_dir_all(&src).map_err(io_error(&src))?;
        let toml = root.join("Cargo.toml");
        std::fs::write(
            &toml,
            "[package]\nname = \"prep_smoke\"\nversion = \"0.1.0\"\n\
             edition = \"2024\"\n[workspace]\n",
        )
        .map_err(io_error(&toml))?;
        let lib = src.join("lib.rs");
        std::fs::write(&lib, "pub fn ok() {}\n").map_err(io_error(&lib))?;

        let isolated = root.join("isolated_cache");
        fn make_args(xs: &[&str]) -> Vec<String> {
            xs.iter().map(|s| (*s).to_owned()).collect()
        }
        let proj = ProjectArgs::default();
        let prep_args = make_args(&["sql", "prepare"]);
        let code = run_at(&prep_args, &root, &proj, Some(&isolated)).await?;
        assert_eq!(code, 0);
        assert!(isolated.exists());
        let check_args = make_args(&["sql", "prepare", "--check"]);
        let fut = run_at(&check_args, &root, &proj, Some(&isolated));
        let code_chk = fut.await?;
        assert_eq!(code_chk, 0);

        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }
}

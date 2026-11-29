//! `siderite sql prepare [--check]`: refresh, or verify, the offline cache
//! the `query!` macros compile from.
//!
//! `prepare` empties `.siderite/` (or `SIDERITE_OFFLINE_DIR`), forces the
//! packages that use the macros to rebuild, and runs `cargo check` with
//! `SIDERITE_PREPARE=1`, so every macro describes its statement against the
//! configured database (`DATABASE_URL`, `SIDERITE_DATABASE_URL[_ALIAS]`)
//! and writes its entry. Entries no query uses any more disappear with the
//! old directory.
//!
//! `--check` prepares into a scratch directory under the target directory
//! and compares: a missing, changed or unused entry fails with exit code 1
//! and leaves `.siderite/` untouched, for CI.

use crate::error::CliError;
use crate::workspace::{self, Workspace};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The packages whose dependencies make them use the SQL macros.
const MACRO_USERS: [&str; 2] = ["siderite-web", "siderite-sql-macros"];

/// Run `siderite sql ...`.
///
/// Args:
///     raw: Arguments after `siderite`.
///     cwd: Working directory.
///
/// Returns:
///     The exit code.
///
/// # Errors
/// Usage errors, or a failure to run Cargo.
pub fn run(raw: &[String], cwd: &Path) -> Result<u8, CliError> {
    let args: Vec<&str> = raw.iter().skip(1).map(String::as_str).collect();
    let (check, forwarded) = match args.as_slice() {
        ["prepare", rest @ ..] => split_flags(rest)?,
        _ => {
            return Err(CliError::usage(
                "usage: siderite sql prepare [--check] [-- CARGO_ARGS]",
            ));
        }
    };
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let workspace = workspace::load(&cargo, cwd, None)?;
    let root = workspace.root.clone().unwrap_or_else(|| cwd.to_path_buf());
    let cache = std::env::var_os("SIDERITE_OFFLINE_DIR")
        .map_or_else(|| root.join(".siderite"), PathBuf::from);
    let users = macro_users(&workspace);
    if !check {
        let count = prepare(&cargo, &root, &cache, &users, &forwarded)?;
        println!(
            "wrote {count} query entr{} to {}",
            plural(count),
            cache.display()
        );
        return Ok(0);
    }
    let target = workspace
        .target_dir
        .clone()
        .unwrap_or_else(|| root.join("target"));
    let scratch = target.join("siderite-sql-check");
    prepare(&cargo, &root, &scratch, &users, &forwarded)?;
    let problems = compare(&entries(&cache)?, &entries(&scratch)?);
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

/// `--check`, and the Cargo arguments after `--`.
fn split_flags(rest: &[&str]) -> Result<(bool, Vec<String>), CliError> {
    let mut check = false;
    let mut iter = rest.iter();
    for arg in iter.by_ref() {
        match *arg {
            "--check" => check = true,
            "--" => break,
            other => {
                return Err(CliError::usage(format!(
                    "unknown argument `{other}` for `sql prepare`"
                )));
            }
        }
    }
    Ok((check, iter.map(|arg| (*arg).to_owned()).collect()))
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
    Ok(entries(dir)?.len())
}

/// Remove the cache entries of `dir`, creating it if needed.
fn clear(dir: &Path) -> Result<(), CliError> {
    let io = |e: std::io::Error| CliError::Io(format!("{}: {e}", dir.display()));
    std::fs::create_dir_all(dir).map_err(io)?;
    for name in entries(dir)?.keys() {
        std::fs::remove_file(dir.join(name)).map_err(io)?;
    }
    Ok(())
}

fn cargo_run(cargo: &str, root: &Path, args: &[&str], dir: &Path) -> Result<(), CliError> {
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

/// The `query-*.json` entries of `dir` and their contents.
fn entries(dir: &Path) -> Result<BTreeMap<String, String>, CliError> {
    let io = |e: std::io::Error| CliError::Io(format!("{}: {e}", dir.display()));
    let mut found = BTreeMap::new();
    let Ok(listing) = std::fs::read_dir(dir) else {
        return Ok(found);
    };
    for entry in listing {
        let path = entry.map_err(io)?.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with("query-") && name.ends_with(".json") {
            let text = std::fs::read_to_string(&path).map_err(io)?;
            found.insert(name.to_owned(), text);
        }
    }
    Ok(found)
}

/// What differs between the committed cache and a fresh one.
fn compare(committed: &BTreeMap<String, String>, fresh: &BTreeMap<String, String>) -> Vec<String> {
    let mut problems = Vec::new();
    for (name, text) in fresh {
        match committed.get(name) {
            None => problems.push(format!("missing: {name}")),
            Some(old) if old != text => problems.push(format!("changed: {name}")),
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
        assert_eq!(split_flags(&["--check"])?, (true, Vec::new()));
        assert_eq!(
            split_flags(&["--", "--features", "x"])?,
            (false, vec!["--features".to_owned(), "x".to_owned()])
        );
        assert!(split_flags(&["--bogus"]).is_err());
        Ok(())
    }
}

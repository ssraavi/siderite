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
use crate::target::ProjectArgs;
use crate::workspace::{self, Workspace};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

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
pub fn run(
    // Arguments after `siderite`.
    raw: &[String],
    cwd: &Path,
    project: &ProjectArgs,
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
    Ok(entries(dir)?.len())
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

/// The `query-*.json` entries of `dir` and their contents.
fn entries(dir: &Path) -> Result<Entries, CliError> {
    let io = io_error(dir);
    let mut found = BTreeMap::new();
    let Ok(listing) = std::fs::read_dir(dir) else {
        return Ok(found);
    };
    for entry in listing {
        let path = entry.map_err(&io)?.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with("query-") && name.ends_with(".json") {
            let text = std::fs::read_to_string(&path).map_err(&io)?;
            found.insert(name.to_owned(), text);
        }
    }
    Ok(found)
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
}

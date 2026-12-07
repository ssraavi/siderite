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
use std::path::{Path, PathBuf};
use std::process::Command;

mod cache;
mod fingerprint;
use cache::{check_cache, clear, compare, entries, entries_strict, io_error};
use cache::{publish, read_fingerprints, snapshot_shared};
pub(crate) use fingerprint::refresh_fingerprint;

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
        check_cache(&staging.0, &fresh)?;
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
    check_cache(&scratch.0, &fresh)?;
    let committed = snapshot_shared(&cache).await?;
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

#[cfg(test)]
mod tests;

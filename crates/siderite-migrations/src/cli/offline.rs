//! Commands that only read and write migration files (feature
//! `autodetect`): `makemigrations` and `squashmigrations`.

use super::{ExitCode, Parsed, command, load_graph, prepare};
use crate::autodetector;
use crate::error::MigrationError;
use crate::loader::{self, MigrationGraph};
use crate::migration::{Migration, next_id, sanitize_slug, slug_from_operations};
use crate::squash;
use crate::state::ProjectState;
use siderite_orm::ModelMeta;
use std::path::Path;

/// Run a command that never touches a database: `makemigrations` or
/// `squashmigrations`. Takes the same arguments as [`super::run`], so
/// callers need no database handle (and no database driver) for them.
///
/// # Errors
/// As [`super::run`]; a usage error for a command that needs a
/// database.
pub fn run_offline(
    models: &[&'static ModelMeta],
    dir: &Path,
    args: impl IntoIterator<Item = String>,
) -> Result<ExitCode, MigrationError> {
    match prepare(args)? {
        Some(parsed) => offline(models, dir, &parsed),
        None => Ok(ExitCode::SUCCESS),
    }
}

/// `makemigrations` and `squashmigrations`.
pub(super) fn offline(
    models: &[&'static ModelMeta],
    dir: &Path,
    parsed: &Parsed,
) -> Result<ExitCode, MigrationError> {
    match command(parsed)? {
        "makemigrations" => cmd_makemigrations(models, dir, parsed),
        "squashmigrations" => cmd_squash(dir, parsed),
        other => Err(MigrationError::usage(format!(
            "unknown command `{other}` (try --help)"
        ))),
    }
}

/// Generate a migration from compiled metadata without going through argv.
///
/// # Errors
/// Graph, IO or JSON errors.
pub fn make_migrations(
    models: &[&'static ModelMeta],
    dir: &Path,
    name: Option<&str>,
    empty: bool,
) -> Result<Option<Migration>, MigrationError> {
    let migration = plan(models, dir, name, empty)?;
    if let Some(migration) = &migration {
        loader::write_migration(dir, migration)?;
    }
    Ok(migration)
}

/// The next migration for `models`, or `None` when nothing changed
/// (never `None` for an `empty` migration).
///
/// Args:
///     models: The compiled model metadata.
///     dir: The migrations directory.
///     name: The slug to use instead of one derived from the operations.
///     empty: Write no operations.
///
/// Returns:
///     The migration, not yet written.
fn plan(
    models: &[&'static ModelMeta],
    dir: &Path,
    name: Option<&str>,
    empty: bool,
) -> Result<Option<Migration>, MigrationError> {
    let loaded = loader::load_dir(dir)?;
    let graph = if loaded.is_empty() {
        None
    } else {
        Some(MigrationGraph::build(loaded.clone())?)
    };
    let from = match &graph {
        Some(g) => g.project_state()?,
        None => ProjectState::new(),
    };
    let operations = if empty {
        Vec::new()
    } else {
        autodetector::diff(&from, &ProjectState::from_metas(models))?
    };
    if operations.is_empty() && !empty {
        return Ok(None);
    }
    let slug = match name {
        Some(n) => sanitize_slug(n),
        None => slug_from_operations(&operations, loaded.is_empty()),
    };
    let deps = graph
        .as_ref()
        .and_then(|g| g.order.last().cloned())
        .into_iter()
        .collect();
    let id = next_id(&loaded, &slug);
    Migration::new(id, deps, operations, true, Vec::new()).map(Some)
}

fn cmd_makemigrations(
    models: &[&'static ModelMeta],
    dir: &Path,
    parsed: &Parsed,
) -> Result<ExitCode, MigrationError> {
    let name = parsed.name.as_deref();
    let Some(migration) = plan(models, dir, name, parsed.empty)? else {
        println!("No changes detected.");
        return Ok(ExitCode::SUCCESS);
    };
    if parsed.dry_run {
        println!("Would create {}:", migration.id);
        for op in &migration.operations {
            println!("  {}", op.summary());
        }
        return Ok(ExitCode::SUCCESS);
    }
    let path = loader::write_migration(dir, &migration)?;
    println!("Created {}", path.display());
    for op in &migration.operations {
        println!("  {}", op.summary());
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_squash(dir: &Path, parsed: &Parsed) -> Result<ExitCode, MigrationError> {
    if parsed.positional.len() < 2 {
        return Err(MigrationError::usage(
            "squashmigrations requires FROM and TO ids",
        ));
    }
    let graph = load_graph(dir)?;
    let migration = squash::squash(
        &graph,
        &parsed.positional[0],
        &parsed.positional[1],
        parsed.name.as_deref(),
    )?;
    if parsed.dry_run {
        println!(
            "Would create {} replacing {:?}:",
            migration.id, migration.replaces
        );
        for op in &migration.operations {
            println!("  {}", op.summary());
        }
        return Ok(ExitCode::SUCCESS);
    }
    let path = loader::write_migration(dir, &migration)?;
    println!(
        "Created {} (replaces {:?})",
        path.display(),
        migration.replaces
    );
    Ok(ExitCode::SUCCESS)
}

//! Embedded migrations load exactly as the same files on disk.

use siderite_migrations::{EmbeddedFile, MigrationError, MigrationGraph};
use siderite_migrations::{embed_migrations, load_dir, load_embedded};
use std::path::Path;

const EMBEDDED: &[EmbeddedFile] = embed_migrations!("tests/fixtures/embedded");

#[test]
fn embedded_files_match_the_directory() -> Result<(), MigrationError> {
    let names: Vec<&str> = EMBEDDED.iter().map(|file| file.name).collect();
    assert_eq!(names, ["0001_initial.json", "0002_noop.json"]);
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = root.join("tests/fixtures/embedded");
    let from_disk = load_dir(&dir)?;
    let embedded = load_embedded(EMBEDDED)?;
    assert_eq!(embedded, from_disk);
    let graph = MigrationGraph::build(embedded)?;
    assert_eq!(graph.order, ["0001_initial", "0002_noop"]);
    Ok(())
}

#[test]
fn load_order_follows_file_names() -> Result<(), MigrationError> {
    let mut reversed = EMBEDDED.to_vec();
    reversed.reverse();
    let ids: Vec<String> = load_embedded(&reversed)?
        .into_iter()
        .map(|migration| migration.id)
        .collect();
    assert_eq!(ids, ["0001_initial", "0002_noop"]);
    Ok(())
}

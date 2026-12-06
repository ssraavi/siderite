//! FSEvents can deliver pending writes from before watch registration.

use super::{Inputs, canonical};
use notify::Event;
use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

pub(super) struct Snapshot(BTreeMap<PathBuf, FileStamp>);

impl Snapshot {
    pub(super) fn capture(inputs: &Inputs) -> Self {
        let mut files = BTreeMap::new();
        for path in &inputs.files {
            if let Some(stamp) = FileStamp::read(path) {
                files.insert(path.clone(), stamp);
            }
        }
        for dir in &inputs.dirs {
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(stamp) = FileStamp::read(&path) {
                    files.insert(canonical(&path), stamp);
                }
            }
        }
        Self(files)
    }

    /// Suppress only paths that still match their pre-watch metadata.
    /// Unknown and unreadable paths are left to the normal event filter.
    pub(super) fn is_replay(&self, event: &Event, inputs: &Inputs) -> bool {
        event
            .paths
            .iter()
            .map(|path| canonical(path))
            .filter(|path| inputs.matches_canonical(path))
            .all(|path| {
                let Some(stamp) = self.0.get(&path) else {
                    return false;
                };
                FileStamp::read(&path).as_ref() == Some(stamp)
            })
    }
}

#[derive(PartialEq, Eq)]
struct FileStamp {
    identity: (u64, u64),
    modified: (i64, i64),
    changed: (i64, i64),
    size: u64,
}

impl FileStamp {
    fn read(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Self {
            identity: (meta.dev(), meta.ino()),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
            size: meta.len(),
        })
    }
}

#[cfg(test)]
#[test]
fn queued_writes_require_a_change_since_startup() -> std::io::Result<()> {
    use crate::fixtures::ScratchDir;
    use notify::{EventKind, event::CreateKind};

    let dir = ScratchDir::new("watch-replay");
    let file = dir.path().join("Cargo.toml");
    std::fs::write(&file, "[package]")?;
    let mut inputs = Inputs::default();
    inputs.files.insert(canonical(&file));
    let snapshot = Snapshot::capture(&inputs);
    let kind = EventKind::Create(CreateKind::File);
    let event = Event::new(kind).add_path(file.clone());

    assert!(snapshot.is_replay(&event, &inputs));
    std::fs::write(&file, "[workspace]")?;
    assert!(!snapshot.is_replay(&event, &inputs));
    std::fs::remove_file(file)?;
    assert!(!snapshot.is_replay(&event, &inputs));
    Ok(())
}

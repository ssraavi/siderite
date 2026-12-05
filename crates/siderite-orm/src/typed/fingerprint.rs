//! Canonical schema fingerprint builder for [`super::Introspect`].

use sha2::{Digest, Sha256};

/// Builds a `sha256:<hex>` digest over ordered catalog records.
///
/// Each field is length-prefixed so boundaries cannot shift across records.
#[derive(Default)]
pub struct SchemaHasher {
    hasher: Sha256,
}

impl SchemaHasher {
    /// Start an empty catalog digest.
    pub fn new() -> Self {
        Self::default()
    }

    /// Hash one record of ordered string fields.
    pub fn record(&mut self, fields: &[&str]) {
        self.hasher.update((fields.len() as u64).to_le_bytes());
        for field in fields {
            self.hasher.update((field.len() as u64).to_le_bytes());
            self.hasher.update(field.as_bytes());
        }
    }

    /// Finish and format as `sha256:<64 lowercase hex digits>`.
    pub fn finish(self) -> String {
        let digest = self.hasher.finalize();
        let mut out = String::from("sha256:");
        for byte in digest {
            use std::fmt::Write;
            let _ = write!(out, "{byte:02x}");
        }
        out
    }
}

/// Lock file path tied directly to `dir`, shared by macro readers and CLI
/// writers regardless of `TMPDIR`.
#[doc(hidden)]
pub fn cache_lock_path(dir: &std::path::Path) -> std::path::PathBuf {
    dir.join(".lock")
}

#[cfg(test)]
mod tests {
    use super::SchemaHasher;

    #[test]
    fn records_are_unambiguous_and_deterministic() {
        let mut a = SchemaHasher::new();
        a.record(&["t", "ab", "c"]);
        let mut b = SchemaHasher::new();
        b.record(&["t", "a", "bc"]);
        assert_ne!(a.finish(), b.finish());

        let mut x1 = SchemaHasher::new();
        x1.record(&["table", "todos", "id", "INTEGER"]);
        let mut x2 = SchemaHasher::new();
        x2.record(&["table", "todos", "id", "INTEGER"]);
        assert_eq!(x1.finish(), x2.finish());
    }
}

//! Small, line-based reads of a `Cargo.toml` that need no TOML parser:
//! one table's `key = value` lines, and whether the package declares the
//! `dev` feature `siderite new` writes.

use std::path::Path;

/// The `dev` feature arguments for cargo.
const DEV: [&str; 2] = ["--features", "dev"];

/// The `key = value` lines of the `[header]` table of `manifest`.
///
/// Comments are dropped and single quotes become double quotes, so
/// values compare as TOML text. Inline and dotted tables are not
/// expanded.
///
/// Args:
///     manifest: The text of a `Cargo.toml`.
///     header: The table name without brackets, e.g. `profile.release`.
///
/// Returns:
///     `(key, value)` pairs in file order.
pub(crate) fn table(manifest: &str, header: &str) -> Vec<(String, String)> {
    let wanted = format!("[{header}]");
    let mut inside = false;
    let mut found = Vec::new();
    for line in manifest.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.starts_with('[') {
            inside = line == wanted;
            continue;
        }
        if !inside {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let value = value.trim().replace('\'', "\"");
            found.push((key.trim().to_owned(), value));
        }
    }
    found
}

/// `--features dev` when the package in `dir` declares a `dev` feature
/// (apps from `siderite new` 0.3 do), else nothing: older apps build
/// every command by default.
///
/// Args:
///     dir: The package directory (holding its `Cargo.toml`).
///
/// Returns:
///     The extra cargo arguments.
pub(crate) fn dev_feature_args(dir: &Path) -> &'static [&'static str] {
    let text = std::fs::read_to_string(dir.join("Cargo.toml"));
    let text = text.unwrap_or_default();
    if table(&text, "features").iter().any(|(k, _)| k == "dev") {
        &DEV
    } else {
        &[]
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn reads_one_table() {
        let text = "[package]\nname = 'a' # x\n[features]\n\
                    dev = [\"siderite-cli/dev\"]\n[dependencies]\nb = 1\n";
        let features = table(text, "features");
        assert_eq!(features.len(), 1);
        assert_eq!(features[0].0, "dev");
        assert_eq!(table(text, "package")[0].1, "\"a\"");
        assert!(table(text, "profile.release").is_empty());
    }

    #[test]
    fn dev_features_follow_the_manifest() {
        let dir = crate::fixtures::ScratchDir::new("manifest-dev");
        let path = dir.path().join("Cargo.toml");
        std::fs::write(&path, "[package]\nname = \"a\"\n").unwrap();
        assert!(dev_feature_args(dir.path()).is_empty());
        std::fs::write(&path, "[features]\ndev = []\n").unwrap();
        assert_eq!(dev_feature_args(dir.path()), ["--features", "dev"]);
    }
}

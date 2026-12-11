//! Which `siderite-web` features an app's code uses that its manifest
//! leaves off. `siderite check` and `siderite doctor` report each one as
//! `features.W001` before a build would fail with a bare "cannot find".
//!
//! The scan is textual and errs on the quiet side: it reads the
//! `siderite-web` entry of `Cargo.toml` (an inline table on one line, a
//! version string or a `[dependencies.siderite-web]` table) and looks
//! for a few unambiguous markers in `src/`.

use crate::manifest::table;
use std::path::{Path, PathBuf};

/// The diagnostic code of a missing feature.
pub(crate) const CODE: &str = "features.W001";

/// `siderite-web`'s default features (kept in step by a test).
const DEFAULTS: [&str; 5] = ["http2", "openapi", "orm", "regex", "url"];

/// Features that turn others on.
const IMPLIES: [(&str, &[&str]); 4] = [
    ("compression", &["compression-gzip", "compression-br"]),
    ("sql-sqlite", &["orm"]),
    ("sql-postgres", &["orm"]),
    ("sql-mysql", &["orm"]),
];

/// A source marker: the feature it needs, what it is, and its test.
type Marker = (&'static str, &'static str, fn(&str) -> bool);

/// The markers looked for, one line at a time.
const MARKERS: [Marker; 11] = [
    ("orm", "`#[derive(Model)]`", |l| derives(l, "Model")),
    ("orm", "`siderite::orm`", |l| l.contains("siderite::orm")),
    ("ws", "`#[ws]`", |l| l.contains("#[ws(")),
    ("ws", "`WebSocketUpgrade`", |l| word(l, "WebSocketUpgrade")),
    ("forms", "`Form<T>`", |l| word(l, "Form")),
    ("forms", "`OAuth2PasswordRequestForm`", |l| {
        word(l, "OAuth2PasswordRequestForm")
    }),
    ("multipart", "`Multipart`", |l| word(l, "Multipart")),
    ("compression", "`Compression`", |l| word(l, "Compression")),
    ("static-files", "`App::static_files`", |l| {
        l.contains(".static_files(") || l.contains(".spa(")
    }),
    ("cache", "`siderite::cache`", |l| {
        l.contains("siderite::cache")
    }),
    ("regex", "`#[field(pattern)]`", |l| {
        l.contains("#[field(") && l.contains("pattern")
    }),
];

/// A feature the code uses and the manifest leaves off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Missing {
    /// The `siderite-web` feature to enable.
    pub(crate) feature: &'static str,
    /// What needs it, e.g. "`#[ws]`".
    pub(crate) what: &'static str,
    /// Where it was seen first: `src/lib.rs:12` or `siderite.toml`.
    pub(crate) place: String,
}

impl Missing {
    /// One line naming the use, the place and the feature.
    ///
    /// Returns:
    ///     The warning text.
    pub(crate) fn message(&self) -> String {
        format!(
            "{} uses {} but siderite-web's `{}` feature is off",
            self.place, self.what, self.feature
        )
    }

    /// The manifest change that fixes it.
    ///
    /// Returns:
    ///     The hint text.
    pub(crate) fn hint(&self) -> String {
        format!(
            "add \"{}\" to the `features` of siderite-web in Cargo.toml",
            self.feature
        )
    }
}

/// The features the package in `dir` uses but does not enable.
///
/// Args:
///     dir: The package directory (holding `Cargo.toml` and `src/`).
///
/// Returns:
///     One entry per missing feature, in marker order; empty when the
///     package does not depend on `siderite-web`.
pub(crate) fn missing(dir: &Path) -> Vec<Missing> {
    let manifest = std::fs::read_to_string(dir.join("Cargo.toml"));
    let Some(enabled) = enabled(&manifest.unwrap_or_default()) else {
        return Vec::new();
    };
    let mut found: Vec<Missing> = Vec::new();
    let mut note = |feature, what, place: String| {
        let known = found.iter().any(|m| m.feature == feature);
        if !known && !on(&enabled, feature) {
            found.push(Missing {
                feature,
                what,
                place,
            });
        }
    };
    for file in sources(dir) {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let shown = file.strip_prefix(dir).unwrap_or(&file).display();
        for (number, line) in text.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            for (feature, what, test) in MARKERS {
                if test(line) {
                    note(feature, what, format!("{shown}:{}", number + 1));
                }
            }
        }
    }
    let settings = std::fs::read_to_string(dir.join("siderite.toml"));
    let log = table(&settings.unwrap_or_default(), "log");
    if log.iter().any(|(k, v)| k == "json" && v == "true") {
        let what = "`log.json = true`";
        note("json-logs", what, "siderite.toml".to_owned());
    }
    found
}

/// Print each missing feature to stderr as a warning.
///
/// Args:
///     dir: The package directory.
pub(crate) fn warn(dir: &Path) {
    for missing in missing(dir) {
        eprintln!("warning[{CODE}]: {}", missing.message());
        eprintln!("  hint: {}", missing.hint());
    }
}

/// The `siderite-web` features `manifest` enables, implied ones included.
///
/// Args:
///     manifest: The text of the package's `Cargo.toml`.
///
/// Returns:
///     The features, or `None` without a `siderite-web` dependency.
fn enabled(manifest: &str) -> Option<Vec<String>> {
    let deps = table(manifest, "dependencies");
    let entry = deps.iter().find_map(|(key, value)| match key.as_str() {
        "siderite-web" => Some(value.clone()),
        "siderite-web.workspace" => Some(String::new()),
        _ => None,
    });
    let spec = match entry {
        Some(value) => value,
        None => {
            let lines = table(manifest, "dependencies.siderite-web");
            if lines.is_empty() {
                return None;
            }
            let pairs = lines.iter().map(|(k, v)| format!("{k}={v},"));
            format!("{{{}}}", pairs.collect::<String>())
        }
    };
    let compact: String = spec.split_whitespace().collect();
    let mut features: Vec<String> = Vec::new();
    if !compact.contains("default-features=false") {
        features.extend(DEFAULTS.map(str::to_owned));
    }
    features.extend(listed(&compact));
    let implied = IMPLIES
        .iter()
        .filter(|(name, _)| features.iter().any(|f| f == name))
        .flat_map(|(_, more)| more.iter().map(|f| (*f).to_owned()))
        .collect::<Vec<_>>();
    features.extend(implied);
    Some(features)
}

/// The names in the `features = [...]` array of a compact inline table.
///
/// Args:
///     compact: The table without whitespace.
///
/// Returns:
///     The listed features.
fn listed(compact: &str) -> Vec<String> {
    let start = ["{features=[", ",features=["]
        .iter()
        .find_map(|key| compact.find(key).map(|at| at + key.len()));
    let Some(start) = start else {
        return Vec::new();
    };
    let rest = &compact[start..];
    let end = rest.find(']').unwrap_or(rest.len());
    rest[..end]
        .split(',')
        .map(|f| f.trim_matches('"').to_owned())
        .filter(|f| !f.is_empty())
        .collect()
}

/// Whether `feature` is on; `Compression` needs either encoding.
fn on(enabled: &[String], feature: &str) -> bool {
    let any = |names: &[&str]| enabled.iter().any(|f| names.contains(&&**f));
    match feature {
        "compression" => any(&["compression-gzip", "compression-br"]),
        other => any(&[other]),
    }
}

/// The `.rs` files under `dir/src`.
fn sources(dir: &Path) -> Vec<PathBuf> {
    let mut files = crate::fsio::walk(&dir.join("src"));
    files.retain(|f| f.extension().is_some_and(|e| e == "rs"));
    files.sort();
    files
}

/// Whether `line` contains `name` as a whole identifier.
fn word(line: &str, name: &str) -> bool {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    line.match_indices(name).any(|(at, _)| {
        let before = line[..at].chars().next_back();
        let after = line[at + name.len()..].chars().next();
        !before.is_some_and(ident) && !after.is_some_and(ident)
    })
}

/// Whether `line` is a `#[derive(..)]` naming `name`.
fn derives(line: &str, name: &str) -> bool {
    line.contains("derive(") && word(line, name)
}

#[cfg(test)]
mod tests;

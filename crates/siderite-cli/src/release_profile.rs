//! The size-optimised release profile that `siderite new` writes and
//! `siderite doctor` recommends to existing apps.
//!
//! Unwinding stays on (no `panic = "abort"`), so a panicking handler
//! fails one request instead of the whole server. `opt-level = "z"` and
//! `panic = "abort"` are documented opt-ins.

/// `(key, TOML value)` pairs of the recommended `[profile.release]`.
pub(crate) const SETTINGS: [(&str, &str); 3] = [
    ("lto", "\"fat\""),
    ("codegen-units", "1"),
    ("strip", "\"symbols\""),
];

/// The recommended `[profile.release]` table as TOML.
///
/// Returns:
///     The table, header included, ending in a newline.
pub(crate) fn toml() -> String {
    let mut text = String::from("[profile.release]\n");
    for (key, value) in SETTINGS {
        text.push_str(&format!("{key} = {value}\n"));
    }
    text
}

/// The recommended settings `manifest` lacks or sets otherwise.
///
/// Args:
///     manifest: The text of the workspace root `Cargo.toml`.
///
/// Returns:
///     The keys to add or change, in [`SETTINGS`] order.
pub(crate) fn missing(manifest: &str) -> Vec<&'static str> {
    let found = crate::manifest::table(manifest, "profile.release");
    let set = |key: &str, want: &str| {
        found
            .iter()
            .filter(|(k, _)| k == key)
            .any(|(_, v)| accepts(key, v, want))
    };
    SETTINGS
        .iter()
        .filter(|(key, want)| !set(key, want))
        .map(|(key, _)| *key)
        .collect()
}

/// Whether `value` of `key` is at least as small as `want`.
fn accepts(key: &str, value: &str, want: &str) -> bool {
    match key {
        // `true` is fat LTO.
        "lto" => matches!(value, "\"fat\"" | "true"),
        // `true` strips symbols, as does stripping debuginfo and more.
        "strip" => matches!(value, "\"symbols\"" | "true"),
        _ => value == want,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_the_table() {
        let text = toml();
        assert!(text.starts_with("[profile.release]\n"), "{text}");
        assert!(text.contains("lto = \"fat\"\n"), "{text}");
        assert!(text.contains("codegen-units = 1\n"), "{text}");
        assert!(text.contains("strip = \"symbols\"\n"), "{text}");
        assert!(missing(&text).is_empty());
    }

    #[test]
    fn reports_what_a_manifest_lacks() {
        assert_eq!(
            missing("[package]\nname = \"a\"\n"),
            ["lto", "codegen-units", "strip"]
        );
        let partial = "[profile.release]\nlto = true # fat\n\
                       codegen-units = 16\n[profile.dev]\nstrip = true\n";
        assert_eq!(missing(partial), ["codegen-units", "strip"]);
        let thin = "[profile.release]\nlto = 'thin'\ncodegen-units = 1\n\
                    strip = true\n";
        assert_eq!(missing(thin), ["lto"]);
    }
}

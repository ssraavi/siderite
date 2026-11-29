//! `embed_migrations!("dir")`: JSON migration files baked into the binary.
//!
//! The directory is read at compile time, relative to the calling crate's
//! `Cargo.toml`. Each `*.json` file is embedded with `include_str!`, so
//! editing it rebuilds the crate, and checked here: it must be a JSON object
//! with a string `id`, ids must be unique, and every `dependencies` entry
//! must name an embedded migration (or one a squash `replaces`). The full
//! graph check (cycles, heads, squashes) and checksums run when the files
//! are loaded, as for a directory.

use proc_macro2::{Span, TokenStream};
use quote::quote;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use syn::LitStr;

/// Expand `embed_migrations!("dir")`.
pub fn expand(input: TokenStream) -> TokenStream {
    match syn::parse2::<LitStr>(input).and_then(|dir| embed(&dir)) {
        Ok(tokens) => tokens,
        Err(error) => error.to_compile_error(),
    }
}

/// One embedded file: its name and absolute path.
struct File {
    name: String,
    path: PathBuf,
}

fn embed(dir: &LitStr) -> syn::Result<TokenStream> {
    let span = dir.span();
    let unset = || syn::Error::new(span, "CARGO_MANIFEST_DIR is not set");
    let root = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .ok_or_else(unset)?;
    let files = list(&root.join(dir.value()), span)?;
    check(&files, span)?;
    let entries = files.iter().map(|file| {
        let name = &file.name;
        let path = file.path.to_string_lossy().into_owned();
        quote! {
            ::siderite_migrations::EmbeddedFile {
                name: #name,
                source: ::core::include_str!(#path),
            }
        }
    });
    Ok(quote! {
        {
            const FILES: &[::siderite_migrations::EmbeddedFile] =
                &[#(#entries),*];
            FILES
        }
    })
}

/// The `*.json` files of `dir`, sorted by name.
fn list(dir: &Path, span: Span) -> syn::Result<Vec<File>> {
    let error = |reason: String| syn::Error::new(span, reason);
    let entries = std::fs::read_dir(dir).map_err(|e| {
        error(format!(
            "cannot read migrations directory {}: {e}",
            dir.display()
        ))
    })?;
    let mut files = Vec::new();
    for entry in entries {
        let path = entry.map_err(|e| error(e.to_string()))?.path();
        if path.extension().is_some_and(|ext| ext == "json") {
            let shown = path.display();
            let not_utf8 = || error(format!("{shown} is not UTF-8"));
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(not_utf8)?
                .to_owned();
            files.push(File { name, path });
        }
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(files)
}

/// Check each file's shape and that dependencies resolve.
fn check(files: &[File], span: Span) -> syn::Result<()> {
    let error = |name: &str, reason: &str| {
        let message = format!("migration {name}: {reason}");
        syn::Error::new(span, message)
    };
    let mut ids = BTreeSet::new();
    let mut needed = Vec::new();
    for file in files {
        let unreadable = |e: std::io::Error| error(&file.name, &e.to_string());
        let text = std::fs::read_to_string(&file.path).map_err(unreadable)?;
        let json: serde_json::Value = serde_json::from_str(&text)
            .map_err(|e| error(&file.name, &format!("invalid JSON: {e}")))?;
        let id = json
            .get("id")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| error(&file.name, "missing string `id`"))?;
        if !ids.insert(id.to_owned()) {
            return Err(error(&file.name, &format!("duplicate id `{id}`")));
        }
        let dependencies = json
            .get("dependencies")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str);
        for dependency in dependencies {
            needed.push((file.name.as_str(), dependency.to_owned()));
        }
        // A squash stands in for the ids it replaces.
        let replaces = json
            .get("replaces")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str);
        ids.extend(replaces.map(str::to_owned));
    }
    for (name, dependency) in needed {
        if !ids.contains(&dependency) {
            let reason = format!("depends on missing `{dependency}`");
            return Err(error(name, &reason));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory of `(name, content)` files under the temp directory,
    /// removed on drop.
    struct Dir(PathBuf);

    impl Dir {
        fn new(files: &[(&str, &str)]) -> Self {
            let path = std::env::temp_dir().join(format!(
                "siderite-embed-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            drop(std::fs::remove_dir_all(&path));
            std::fs::create_dir_all(&path).unwrap_or_default();
            for (name, content) in files {
                std::fs::write(path.join(name), content).unwrap_or_default();
            }
            Self(path)
        }

        fn checked(&self) -> Result<Vec<String>, String> {
            let span = Span::call_site();
            let files = list(&self.0, span).map_err(|e| e.to_string())?;
            check(&files, span).map_err(|e| e.to_string())?;
            Ok(files.into_iter().map(|file| file.name).collect())
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            drop(std::fs::remove_dir_all(&self.0));
        }
    }

    const FIRST: &str = r#"{"id": "0001_a", "dependencies": []}"#;

    #[test]
    fn accepts_json_files_in_name_order() {
        let second = r#"{"id": "0002_b", "dependencies": ["0001_a"]}"#;
        let dir = Dir::new(&[
            ("0002_b.json", second),
            ("0001_a.json", FIRST),
            ("notes.txt", "ignored"),
        ]);
        assert_eq!(
            dir.checked(),
            Ok(vec!["0001_a.json".to_owned(), "0002_b.json".to_owned()])
        );
    }

    #[test]
    fn rejects_bad_files() {
        let cases = [
            ("{", "invalid JSON"),
            (r#"{"dependencies": []}"#, "missing string `id`"),
            (r#"{"id": "0001_a"}"#, "duplicate id `0001_a`"),
            (
                r#"{"id": "0002_b", "dependencies": ["0000_x"]}"#,
                "depends on missing `0000_x`",
            ),
        ];
        for (content, reason) in cases {
            let files = [("0001_a.json", FIRST), ("0002_b.json", content)];
            let dir = Dir::new(&files);
            let error = dir.checked().err().unwrap_or_default();
            assert!(error.contains(reason), "{content}: {error}");
        }
    }

    #[test]
    fn squashes_stand_in_for_what_they_replace() {
        let squash = r#"{"id": "0001_squashed", "replaces": ["0001_a"]}"#;
        let later = r#"{"id": "0002_b", "dependencies": ["0001_a"]}"#;
        let files = [("0001_squashed.json", squash), ("0002_b.json", later)];
        let dir = Dir::new(&files);
        assert!(dir.checked().is_ok());
    }
}

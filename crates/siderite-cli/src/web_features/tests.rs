#![allow(clippy::unwrap_used)]

use super::*;
use crate::fixtures::ScratchDir;

/// A package with `dependency` as its siderite-web entry and `lib` as
/// `src/lib.rs`.
fn package(tag: &str, dependency: &str, lib: &str) -> ScratchDir {
    let dir = ScratchDir::new(tag);
    let package = "[package]\nname = \"app\"\n";
    let manifest = format!("{package}\n[dependencies]\n{dependency}\n");
    std::fs::write(dir.path().join("Cargo.toml"), manifest).unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/lib.rs"), lib).unwrap();
    dir
}

fn features(found: &[Missing]) -> Vec<&str> {
    found.iter().map(|m| m.feature).collect()
}

#[test]
fn defaults_match_the_facade() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../siderite/Cargo.toml");
    let manifest = std::fs::read_to_string(path).unwrap();
    let features = table(&manifest, "features");
    let default = features.iter().find(|(k, _)| k == "default").unwrap();
    let quoted = DEFAULTS.map(|f| format!("\"{f}\""));
    let expected = format!("[{}]", quoted.join(", "));
    assert_eq!(default.1, expected);
}

#[test]
fn reads_every_dependency_form() {
    let deps = |entry: &str| enabled(&format!("[dependencies]\n{entry}\n"));
    let version = deps("siderite-web = \"0.3\"").unwrap();
    assert!(version.iter().any(|f| f == "orm"));
    let slim = "siderite-web = { version = \"0.3\", default-features = false, \
                features = [\"http2\", \"compression\"] }";
    let slim = deps(slim).unwrap();
    assert!(!slim.iter().any(|f| f == "orm"));
    assert!(slim.iter().any(|f| f == "compression-br"));
    let workspace = deps("siderite-web.workspace = true").unwrap();
    assert!(workspace.iter().any(|f| f == "openapi"));
    let table = "[dependencies.siderite-web]\nversion = \"0.3\"\n\
                 features = [\"ws\"]\n";
    let table = enabled(table).unwrap();
    assert!(table.iter().any(|f| f == "ws"));
    assert!(table.iter().any(|f| f == "http2"));
    assert_eq!(deps("serde = \"1\""), None);
}

#[test]
fn reports_each_missing_feature_once_with_its_place() {
    let lib = "use siderite::prelude::*;\n\
               // #[ws(\"/old\")] is commented out\n\
               #[ws(\"/chat\")]\n\
               async fn chat(socket: WebSocketUpgrade) {}\n\
               async fn login(Form(body): Form<Login>) {}\n\
               fn app() -> App {\n\
                   App::new().compression(Compression::new())\n\
               }\n";
    let dir = package("features-missing", "siderite-web = \"0.3\"", lib);
    let found = missing(dir.path());
    assert_eq!(features(&found), ["ws", "forms", "compression"]);
    assert_eq!(found[0].place, "src/lib.rs:3");
    assert!(found[0].message().contains("`ws` feature is off"));
    assert!(found[0].hint().contains("\"ws\""));
}

#[test]
fn enabled_features_and_unrelated_names_are_quiet() {
    let lib = "struct LoginForm; struct Multiparts;\n\
               #[derive(Debug, Model)]\nstruct User;\n\
               fn app() -> App {\n\
                   App::new().static_files(\"/\", \"public\")\n\
               }\n";
    let dependency = "siderite-web = { version = \"0.3\", features = \
                      [\"static-files\"] }";
    let dir = package("features-quiet", dependency, lib);
    assert!(missing(dir.path()).is_empty());
    let slim = "siderite-web = { version = \"0.3\", \
                default-features = false }";
    let dir = package("features-orm", slim, lib);
    assert_eq!(features(&missing(dir.path())), ["orm", "static-files"]);
}

#[test]
fn json_logs_come_from_the_settings_file() {
    let dir = package("features-logs", "siderite-web = \"0.3\"", "");
    let settings = dir.path().join("siderite.toml");
    let log = "[log]\nlevel = \"info\"\njson = true\n";
    std::fs::write(&settings, log).unwrap();
    let found = missing(dir.path());
    assert_eq!(features(&found), ["json-logs"]);
    assert_eq!(found[0].place, "siderite.toml");
    let none = package("features-none", "serde = \"1\"", "#[ws(\"/x\")]\n");
    assert!(missing(none.path()).is_empty());
}

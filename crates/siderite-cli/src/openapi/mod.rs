//! `openapi export [--output PATH] [--force]`: the app's OpenAPI document.
//!
//! The document comes from [`App::openapi`], the same call that serves
//! `/openapi.json`, on an app freshly built by the factory: no database
//! is connected, no server is started and no migration runs. It is the
//! raw OpenAPI 3.1 document (not a report envelope), pretty-printed with
//! a trailing newline. Export does not depend on the HTTP docs settings,
//! so it works when `/openapi.json` is disabled.

use std::path::Path;

pub(crate) mod diff;
#[cfg(feature = "dev")]
mod export;
#[cfg(feature = "dev")]
pub(crate) use export::{export, parse};

/// Whether `raw` asks for a file (`--output`), so stdout carries no
/// document.
pub(crate) fn writes_file(raw: &[String]) -> bool {
    raw.iter()
        .any(|a| a == "--output" || a == "-o" || a.starts_with("--output="))
}

/// Make a relative `--output` absolute against `cwd`, the directory the
/// user ran `siderite` in (the application itself runs in its package).
pub(crate) fn absolute_output(raw: &[String], cwd: &Path) -> Vec<String> {
    crate::args::absolutize(raw, cwd, &["--output", "-o"])
}

#[cfg(all(test, feature = "dev"))]
mod tests;

#[cfg(all(test, feature = "dev"))]
mod unit {
    #![allow(clippy::unwrap_used)]

    use super::export::Export;
    use super::*;
    use std::path::PathBuf;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|a| (*a).to_owned()).collect()
    }

    #[test]
    fn parses_output_and_force() {
        let parsed = parse(&args(&["openapi", "export"])).unwrap();
        assert_eq!(parsed, Export::default());
        for list in [
            ["openapi", "export", "--output", "a.json"].as_slice(),
            &["openapi", "export", "-o", "a.json"],
            &["openapi", "export", "--output=a.json"],
        ] {
            let parsed = parse(&args(list)).unwrap();
            assert_eq!(parsed.output, Some(PathBuf::from("a.json")));
        }
        let list = ["openapi", "export", "--force", "-o", "a.json"];
        assert!(parse(&args(&list)).unwrap().force);
    }

    #[test]
    fn bad_arguments_are_usage_errors() {
        for list in [
            ["openapi"].as_slice(),
            &["openapi", "import"],
            &["openapi", "export", "--yaml"],
            &["openapi", "export", "--output"],
            &["openapi", "export", "--output="],
            &["openapi", "export", "--force"],
        ] {
            let err = parse(&args(list)).unwrap_err();
            assert_eq!(err.exit_code(), 2, "{list:?}");
        }
    }

    #[test]
    fn relative_outputs_become_absolute() {
        let cwd = Path::new("/work/dir");
        let raw = args(&["openapi", "export", "-o", "spec.json"]);
        let out = absolute_output(&raw, cwd);
        assert_eq!(out[3], "/work/dir/spec.json");
        let raw = args(&["openapi", "export", "--output=/abs.json"]);
        assert_eq!(absolute_output(&raw, cwd)[2], "--output=/abs.json");
        let raw = args(&["openapi", "export", "--output=a b.json"]);
        let out = absolute_output(&raw, cwd);
        assert_eq!(out[2], "--output=/work/dir/a b.json");
        assert!(writes_file(&raw));
        assert!(!writes_file(&args(&["openapi", "export"])));
    }
}

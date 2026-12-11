//! `openapi export` (feature `dev`): parse its arguments and write the
//! document.

use crate::error::CliError;
use crate::fsio;
use crate::report::channel;
use siderite_core::App;
use std::path::{Path, PathBuf};

/// Parsed `openapi export` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Export {
    /// `--output PATH`; stdout when `None`.
    pub output: Option<PathBuf>,
    /// `--force`: replace an existing output file.
    pub force: bool,
}

const USAGE: &str = "usage: openapi export [--output PATH] [--force]";

/// Parse `rest` (`["openapi", "export", ...]`).
///
/// Errors:
///   A usage error for a missing or unknown subcommand or flag.
pub(crate) fn parse(rest: &[String]) -> Result<Export, CliError> {
    match rest.get(1).map(String::as_str) {
        Some("export") => {}
        Some(other) => {
            let msg = format!("unknown openapi command `{other}`; {USAGE}");
            return Err(CliError::usage(msg));
        }
        None => return Err(CliError::usage(USAGE)),
    }
    let mut export = Export::default();
    let mut args = rest[2..].iter();
    while let Some(arg) = args.next() {
        let value = match arg.as_str() {
            "--force" => {
                export.force = true;
                continue;
            }
            "--output" | "-o" => args.next().ok_or_else(|| missing(arg))?,
            other => other
                .strip_prefix("--output=")
                .ok_or_else(|| unexpected(other))?,
        };
        export.output = Some(output_path(value)?);
    }
    if export.force && export.output.is_none() {
        return Err(CliError::usage("--force needs --output"));
    }
    Ok(export)
}

fn missing(flag: &str) -> CliError {
    CliError::usage(format!("{flag} requires a value"))
}

fn unexpected(arg: &str) -> CliError {
    CliError::usage(format!("unexpected argument `{arg}`; {USAGE}"))
}

fn output_path(value: &str) -> Result<PathBuf, CliError> {
    if value.is_empty() {
        return Err(CliError::usage("--output needs a file path"));
    }
    Ok(PathBuf::from(value))
}

/// The OpenAPI document of `app` as pretty JSON with a trailing newline.
///
/// Errors:
///   [`CliError::OpenApi`] when the document cannot be generated (for
///   example duplicate operation ids).
pub(crate) fn render(app: &App) -> Result<String, CliError> {
    let document = app
        .openapi()
        .map_err(|err| CliError::OpenApi(err.to_string()))?;
    let mut text = serde_json::to_string_pretty(&document)
        .map_err(|err| CliError::OpenApi(err.to_string()))?;
    text.push('\n');
    Ok(text)
}

/// Run `export` for `app`: write the document atomically to its output
/// file, or to the report channel (`report_path`, else stdout).
///
/// Errors:
///   [`CliError::OpenApi`] for a document that cannot be generated, a
///   usage error for an existing output without `--force`, or
///   [`CliError::Io`] when writing fails.
pub(crate) fn export(
    app: &App,
    export: &Export,
    report_path: Option<&Path>,
) -> Result<u8, CliError> {
    let text = render(app)?;
    match &export.output {
        Some(path) => {
            fsio::write_atomic(path, text.as_bytes(), export.force)?;
            eprintln!("Wrote the OpenAPI document to {}", path.display());
        }
        None => channel::emit(&text, report_path)?,
    }
    Ok(0)
}

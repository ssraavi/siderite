//! Generate a model with an auto-assigned `i64` primary key and typed fields.

mod field;

pub(crate) use field::FieldSpec;

use super::ident::{pascal, snake_name};
use crate::error::CliError;
use std::fmt::Write;
use std::path::Path;

/// Parsed `generate model` arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModelOptions {
    /// Module name, snake_case; the type is its PascalCase form.
    pub name: String,
    /// Table name.
    pub table: String,
    /// Fields after `id`, in order.
    pub fields: Vec<FieldSpec>,
}

pub(crate) const USAGE: &str = concat!(
    "generate model NAME [FIELD:TYPE[?][=DEFAULT]]... ",
    "[--table TABLE] [--dry-run]"
);

type Parsed = Result<ModelOptions, CliError>;

/// Parse the words after `generate model`.
pub(crate) fn parse(words: &[String]) -> Parsed {
    parse_options(words, true)
}

/// Resources use scalar fields in their HTTP bodies and test fixtures.
pub(crate) fn parse_resource(words: &[String]) -> Parsed {
    parse_options(words, false)
}

fn parse_options(words: &[String], extended: bool) -> Parsed {
    let usage = if extended {
        USAGE
    } else {
        "generate resource NAME [FIELD:TYPE[?]]... [--table TABLE] [--dry-run]"
    };
    let mut name: Option<String> = None;
    let mut table = None;
    let mut fields: Vec<FieldSpec> = Vec::new();
    let mut args = words.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--table" => {
                let Some(value) = args.next() else {
                    return Err(CliError::usage("expected a table name"));
                };
                table = Some(value.clone());
            }
            flag if flag.starts_with("--table=") => {
                table = Some(flag["--table=".len()..].to_owned());
            }
            flag if flag.starts_with('-') => {
                let msg = format!("unexpected flag `{flag}`; {usage}");
                return Err(CliError::usage(msg));
            }
            spec => {
                if let Some(model) = name.as_deref() {
                    let field = FieldSpec::parse(spec, model, extended)?;
                    field.check_conflicts(&fields)?;
                    fields.push(field);
                } else {
                    snake_name("model", spec)?;
                    name = Some(spec.to_owned());
                }
            }
        }
    }
    let name = name.ok_or_else(|| CliError::usage(format!("usage: {usage}")))?;
    let table = table.unwrap_or_else(|| name.clone());
    snake_name("table", &table)?;
    Ok(ModelOptions {
        name,
        table,
        fields,
    })
}

/// Where the model is written, relative to the package.
pub(crate) fn file(options: &ModelOptions) -> String {
    format!("src/models/{}.rs", options.name)
}

/// The model's source.
pub(crate) fn render(options: &ModelOptions) -> String {
    let ModelOptions { name, table, .. } = options;
    let ty = pascal(name);
    let mut enums = String::new();
    let mut fields = String::new();
    for field in &options.fields {
        field.render_enum(&mut enums);
        let rust = field.rust_type();
        let column = field.column();
        let note = if field.nullable {
            "; `None` is `NULL`"
        } else {
            ""
        };
        let _ = writeln!(fields, "    /// The `{column}` column{note}.");
        if let Some(default) = &field.db_default {
            let _ = writeln!(fields, "    #[field(db_default = {default})]");
        }
        let _ = writeln!(fields, "    pub {}: {rust},", field.name);
    }
    let imports = if enums.is_empty() {
        ""
    } else {
        "use std::{result, string};\n"
    };
    format!(
        "\
//! The `{ty}` model (table `{table}`).

use siderite::prelude::*;
{imports}
{enums}/// A row of `{table}`.
#[derive(Debug, Clone, Model)]
#[model(table = \"{table}\", ordering = [\"id\"])]
pub struct {ty} {{
    /// Database key, assigned on insert.
    #[field(primary_key, auto)]
    pub id: i64,
{fields}}}
"
    )
}

/// The registration steps, which siderite leaves to the user.
/// The `META` expression for `path` (`models::book::Book`) as written in
/// `src/main.rs`, where `AppCli` is built: through the library crate when
/// there is one, and with the `Model` trait named, so it compiles as
/// pasted.
fn meta(dir: &Path, path: &str) -> String {
    let lib = dir.join("src/lib.rs").is_file();
    let krate = package_name(dir).filter(|_| lib);
    let full = match krate {
        Some(krate) => format!("{}::{path}", krate.replace('-', "_")),
        None => path.to_owned(),
    };
    format!("<{full} as siderite::orm::Model>::META")
}

/// `name` of the package's `[package]` table.
fn package_name(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("Cargo.toml")).ok()?;
    let mut in_package = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_package = line == "[package]";
        } else if in_package && let Some(rest) = line.strip_prefix("name") {
            let value = rest.trim_start().strip_prefix('=')?.trim();
            return Some(value.trim_matches('"').to_owned());
        }
    }
    None
}

pub(crate) fn instructions(dir: &Path, options: &ModelOptions) -> String {
    let name = &options.name;
    let ty = pascal(name);
    let parent = ["src/models.rs", "src/models/mod.rs"]
        .into_iter()
        .find(|f| dir.join(f).is_file());
    let root = if dir.join("src/lib.rs").is_file() {
        "src/lib.rs"
    } else {
        "src/main.rs"
    };
    let declare = match parent {
        Some(file) => format!("add `pub mod {name};` to {file}"),
        None => {
            let module = format!("pub mod models {{ pub mod {name}; }}");
            format!("add `{module}` to {root}")
        }
    };
    let meta = meta(dir, &format!("models::{name}::{ty}"));
    format!(
        "Register it (siderite does not edit your code):\n  1. {declare}\n  \
         2. add `{meta}` to `AppCli::models(&[...])`\n\
         Then run `siderite makemigrations` and review the migration.\n"
    )
}

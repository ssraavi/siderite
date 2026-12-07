//! Parse and render the field types supported by generated models.

use super::super::ident::{is_keyword, pascal, snake_name};
use crate::error::CliError;
use std::fmt::Write;

type Parsed<T> = Result<T, CliError>;

const SCALARS: &[&str] = &["i32", "i64", "f64", "bool", "String"];

// Field constants would hide these associated items on the generated model.
const RESERVED: &[&str] = &[
    "id",
    "objects",
    "pk",
    "set_pk",
    "from_row",
    "to_values",
    "is_unsaved",
    "save",
    "delete",
    "refresh",
];

#[derive(Debug, Clone, PartialEq, Eq)]
enum FieldType {
    Scalar(&'static str),
    Relation { kind: &'static str, target: String },
    Enum { name: String, variants: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FieldSpec {
    pub name: String,
    ty: FieldType,
    pub nullable: bool,
    /// A validated Rust literal for the ORM's database default attribute.
    pub db_default: Option<String>,
}

impl FieldSpec {
    pub(super) fn parse(spec: &str, model: &str, allow: bool) -> Parsed<Self> {
        let Some((name, spec)) = spec.split_once(':') else {
            return Err(CliError::usage(format!("`{spec}` is not FIELD:TYPE")));
        };
        snake_name("field", name)?;
        if RESERVED.contains(&name) {
            let msg = format!("field name `{name}` is reserved");
            return Err(CliError::usage(msg));
        }

        let (ty, default) = spec
            .split_once('=')
            .map_or((spec, None), |(ty, value)| (ty, Some(value)));
        let nullable = ty.ends_with('?');
        let ty = ty.strip_suffix('?').unwrap_or(ty);
        let ty = FieldType::parse(ty, model, name)?;
        let scalar = matches!(ty, FieldType::Scalar(_));
        if !allow && (!scalar || default.is_some()) {
            let msg = format!("field `{name}` requires generate model");
            return Err(CliError::usage(msg));
        }
        let db_default = default
            .map(|value| ty.default_literal(value))
            .transpose()
            .map_err(|why| {
                let msg = format!("invalid default for `{name}`: {why}");
                CliError::usage(msg)
            })?;
        Ok(Self {
            name: name.to_owned(),
            ty,
            nullable,
            db_default,
        })
    }

    pub(crate) fn scalar_type(&self) -> Option<&'static str> {
        match self.ty {
            FieldType::Scalar(ty) => Some(ty),
            _ => None,
        }
    }

    pub(crate) fn rust_type(&self) -> String {
        use FieldType::{Enum, Relation, Scalar};
        let ty = match &self.ty {
            Scalar(ty) => (*ty).to_owned(),
            Relation { kind, target } => format!("orm::{kind}<{target}>"),
            Enum { name, .. } => name.clone(),
        };
        if self.nullable {
            format!("Option<{ty}>")
        } else {
            ty
        }
    }

    pub(super) fn column(&self) -> String {
        if matches!(self.ty, FieldType::Relation { .. }) {
            format!("{}_id", self.name)
        } else {
            self.name.clone()
        }
    }

    pub(super) fn check_conflicts(&self, fields: &[Self]) -> Parsed<()> {
        let column = self.column();
        for other in fields {
            if self.name == other.name {
                return Err(CliError::usage(format!(
                    "field `{}` is given twice",
                    self.name
                )));
            }
            if column == other.column() {
                let msg = format!("duplicate column name `{column}`");
                return Err(CliError::usage(msg));
            }
            for (relation, field) in [(self, other), (other, self)] {
                if matches!(relation.ty, FieldType::Relation { .. })
                    && field.name == format!("fetch_{}", relation.name)
                {
                    return Err(CliError::usage(format!(
                        "field `{}` conflicts with a relation method",
                        field.name
                    )));
                }
            }
            if let FieldType::Enum { name, .. } = &self.ty
                && let FieldType::Enum { name: previous, .. } = &other.ty
                && name == previous
            {
                let msg = format!("duplicate enum type `{name}`");
                return Err(CliError::usage(msg));
            }
        }
        Ok(())
    }

    pub(super) fn render_enum(&self, out: &mut String) {
        let FieldType::Enum { name, variants } = &self.ty else {
            return;
        };
        let field = &self.name;
        let _ = write!(
            out,
            "/// Values for the `{field}` column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum {name} {{
"
        );
        for variant in variants {
            let _ = writeln!(out, "    /// Stored as `{variant}`.");
            let _ = writeln!(out, "    {variant},");
        }
        let _ = write!(
            out,
            "}}

impl orm::DbType for {name} {{
    const SQL_TYPE: orm::SqlType = orm::SqlType::Text;

    fn to_value(&self) -> orm::Value {{
        let text = match self {{
"
        );
        for variant in variants {
            let text = format!("Self::{variant} => \"{variant}\",");
            let _ = writeln!(out, "            {text}");
        }
        out.push_str(
            "        };
        orm::Value::Text(text.to_owned())
    }

    fn from_value(value: orm::Value) -> result::Result<Self, string::String> {
        let text = <string::String as orm::DbType>::from_value(value)?;
        match text.as_str() {
",
        );
        for variant in variants {
            let text = format!("\"{variant}\" => Ok(Self::{variant}),");
            let _ = writeln!(out, "            {text}");
        }
        let error = format!("unknown {name} value: {{text:?}}");
        let _ = writeln!(out, "            _ => Err(format!({error:?})),");
        out.push_str("        }\n    }\n}\n\n");
    }
}

impl FieldType {
    fn parse(ty: &str, model: &str, field: &str) -> Parsed<Self> {
        let scalar = SCALARS.iter().copied().find(|scalar| *scalar == ty);
        if let Some(scalar) = scalar {
            return Ok(Self::Scalar(scalar));
        }
        if let Some(variants) = type_argument(ty, "Enum<") {
            let mut names = Vec::new();
            for variant in variants.split(',').map(str::trim) {
                let duplicate = names.iter().any(|name| name == variant);
                if !type_ident(variant) || duplicate {
                    let msg = format!("bad variant `{variant}` in `{field}`");
                    return Err(CliError::usage(msg));
                }
                names.push(variant.to_owned());
            }
            return Ok(Self::Enum {
                name: format!("{}{}", pascal(model), pascal(field)),
                variants: names,
            });
        }
        for kind in ["ForeignKey", "OneToOne"] {
            if let Some(target) = type_argument(ty, &format!("{kind}<")) {
                return Ok(Self::Relation {
                    kind,
                    target: relation_target(target)?,
                });
            }
        }
        Err(CliError::usage(format!(
            "unsupported type `{ty}`; use {}, ForeignKey<Target>, \
             OneToOne<Target> or Enum<First,Second>",
            SCALARS.join(", ")
        )))
    }

    fn default_literal(&self, value: &str) -> Result<String, &'static str> {
        match self {
            Self::Scalar("i32") => value
                .parse::<i32>()
                .map(|value| value.to_string())
                .map_err(|_| "expected a 32-bit integer"),
            Self::Scalar("i64") => value
                .parse::<i64>()
                .map(|value| value.to_string())
                .map_err(|_| "expected a 64-bit integer"),
            Self::Scalar("f64") => value
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
                .map(|value| format!("{value:?}"))
                .ok_or("expected a finite floating-point number"),
            Self::Scalar("bool") => value
                .parse::<bool>()
                .map(|value| value.to_string())
                .map_err(|_| "expected true or false"),
            Self::Scalar("String") => Ok(format!("{value:?}")),
            Self::Enum { variants, .. } => variants
                .iter()
                .find(|variant| *variant == value)
                .map(|variant| format!("{variant:?}"))
                .ok_or("expected one of the enum variants"),
            Self::Relation { .. } => Err("defaults require a scalar or enum"),
            Self::Scalar(_) => Err("unsupported field type"),
        }
    }
}

fn type_argument<'a>(ty: &'a str, prefix: &str) -> Option<&'a str> {
    ty.strip_prefix(prefix)?.strip_suffix('>')
}

fn type_ident(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_uppercase())
        && name.chars().all(|c| c.is_ascii_alphanumeric())
        && !is_keyword(name)
}

fn path_ident(name: &str) -> bool {
    type_ident(name) || snake_name("path", name).is_ok()
}

fn relation_target(target: &str) -> Parsed<String> {
    if snake_name("relation target", target).is_ok() {
        return Ok(format!("super::{target}::{}", pascal(target)));
    }

    let path = target
        .strip_prefix("crate::")
        .or_else(|| target.strip_prefix("self::"))
        .or_else(|| {
            target
                .strip_prefix("super::")
                .map(|path| path.trim_start_matches("super::"))
        })
        .or_else(|| target.strip_prefix("::"));
    if let Some(path) = path {
        let mut parts = path.rsplit("::");
        let valid_type = parts.next().is_some_and(type_ident);
        let valid_path = parts.all(path_ident);
        if valid_type && valid_path {
            return Ok(target.to_owned());
        }
    }

    Err(CliError::usage(format!(
        "invalid target `{target}`; use a sibling module or model path"
    )))
}

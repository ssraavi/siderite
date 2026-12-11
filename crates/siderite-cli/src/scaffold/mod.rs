//! `siderite new`: write a small API crate.

use crate::error::CliError;
use crate::generate::{Plan, ident, preview, rustfmt};
use std::path::{Path, PathBuf};

mod api;

/// This CLI's version: projects made without `--path` depend on the
/// matching crates.io release.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Database engine for a new project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Engine {
    Sqlite,
    Postgres,
    Mysql,
    /// No database: no ORM, driver or migration runner.
    NoDatabase,
}

impl Engine {
    fn parse(value: &str) -> Result<Self, CliError> {
        match value {
            "sqlite" => Ok(Self::Sqlite),
            "postgres" => Ok(Self::Postgres),
            "mysql" => Ok(Self::Mysql),
            "none" => Ok(Self::NoDatabase),
            other => Err(CliError::usage(format!(
                "unknown --database `{other}` (sqlite, postgres, mysql \
                 or none)"
            ))),
        }
    }

    /// The default database URL, if the project has a database.
    fn url(self, crate_name: &str) -> Option<String> {
        let server = "siderite:siderite@127.0.0.1";
        match self {
            Self::Sqlite => Some(format!("sqlite://{crate_name}.db?mode=rwc")),
            Self::Postgres => {
                let port = 5432;
                Some(format!("postgres://{server}:{port}/{crate_name}"))
            }
            Self::Mysql => Some(format!("mysql://{server}:3306/{crate_name}")),
            Self::NoDatabase => None,
        }
    }

    /// The `siderite-cli` feature of this engine's driver, if any.
    const fn cli_feature(self) -> Option<&'static str> {
        match self {
            Self::Sqlite => Some("sqlite"),
            Self::Postgres => Some("postgres"),
            Self::Mysql => Some("mysql"),
            Self::NoDatabase => None,
        }
    }

    /// `siderite-cli` options after its source: the runtime commands
    /// and this engine's driver (which brings `migrate`); `dev` comes
    /// from the app's own feature.
    fn cli_features(self) -> String {
        let engine = self.cli_feature().map(|e| format!(", \"{e}\""));
        let engine = engine.unwrap_or_default();
        format!(
            ", default-features = false, \
             features = [\"runtime\"{engine}]"
        )
    }

    /// `siderite-web` options after its source: what both templates use
    /// (HTTP/2, the docs routes) and the ORM when there is a database.
    /// Anything else (`ws`, `forms`, ...) is added when the app needs it;
    /// `siderite check` names the feature.
    fn web_features(self) -> String {
        let orm = match self {
            Self::NoDatabase => "",
            _ => ", \"orm\"",
        };
        format!(
            ", default-features = false, \
             features = [\"http2\", \"openapi\"{orm}]"
        )
    }

    fn backends_dep(self, loc: &str) -> String {
        match self {
            Self::Sqlite | Self::NoDatabase => String::new(),
            Self::Postgres => {
                format!("siderite-backends = {{ {loc}, features = [\"postgres\"] }}\n")
            }
            Self::Mysql => {
                format!("siderite-backends = {{ {loc}, features = [\"mysql\"] }}\n")
            }
        }
    }
}

/// A project template.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Template {
    /// One route; the original layout.
    Default,
    /// A tested, documented API with a commented configuration.
    Api,
}

impl Template {
    fn parse(value: &str) -> Result<Self, CliError> {
        match value {
            "default" => Ok(Self::Default),
            "api" => Ok(Self::Api),
            other => Err(CliError::usage(format!(
                "unknown --template `{other}` (default or api)"
            ))),
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Api => "api",
        }
    }

    /// Bumped whenever the template's files change.
    const fn version(self) -> u32 {
        match self {
            // 2: `[profile.release]` for small release binaries.
            // 3: slim `siderite-cli` with a `dev` feature.
            // 4: `siderite-web` features chosen by the database.
            Self::Default | Self::Api => 4,
        }
    }
}

/// Parsed `new` arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NewOptions {
    name: String,
    engine: Engine,
    path: Option<PathBuf>,
    template: Template,
}

/// `siderite new NAME [--database ENGINE] [--template T] [--path DIR]
/// [--dry-run]`.
pub fn run(args: &[String]) -> Result<u8, CliError> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return Ok(0);
    }
    let dry_run = args.iter().any(|a| a == "--dry-run");
    let kept = args.iter().filter(|a| *a != "--dry-run").cloned();
    let args: Vec<String> = kept.collect();
    let options = parse(&args)?;
    let name = &options.name;
    let dest = std::env::current_dir()
        .map_err(|err| io_err("read cwd", err))?
        .join(name);
    let plan = project_plan(&dest, &options)?;
    if dry_run {
        print!("{}", preview(&plan.check()?));
        return Ok(0);
    }
    plan.apply()?;
    println!("Created {name}. Next:");
    println!("  cd {name}");
    println!("  siderite run");
    Ok(0)
}

fn parse(args: &[String]) -> Result<NewOptions, CliError> {
    let mut name = None;
    let mut engine = Engine::Sqlite;
    let mut path = None;
    let mut template = Template::Default;
    let mut i = 0;
    // `args` starts at `new`.
    if args.first().map(String::as_str) == Some("new") {
        i = 1;
    }
    while i < args.len() {
        let arg = &args[i];
        i += 1;
        if let Some(v) = flag_value(arg, "--database", args, &mut i)? {
            engine = Engine::parse(&v)?;
            continue;
        }
        if let Some(v) = flag_value(arg, "--template", args, &mut i)? {
            template = Template::parse(&v)?;
            continue;
        }
        if let Some(v) = flag_value(arg, "--path", args, &mut i)? {
            path = Some(PathBuf::from(v));
            continue;
        }
        if arg.starts_with('-') {
            return Err(CliError::usage(format!("unknown flag `{arg}` for `new`")));
        }
        if name.is_some() {
            return Err(CliError::usage("unexpected extra argument for `new`"));
        }
        name = Some(arg.clone());
    }
    let name = name.ok_or_else(|| CliError::usage("usage: siderite new NAME"))?;
    ident::package_name(&name)?;
    Ok(NewOptions {
        name,
        engine,
        path,
        template,
    })
}

/// The value of `flag` when `arg` is `flag VALUE` (the value is the next
/// argument, at `i`) or `flag=VALUE`; `None` for any other argument.
fn flag_value(
    arg: &str,
    flag: &str,
    args: &[String],
    i: &mut usize,
) -> Result<Option<String>, CliError> {
    let inline = arg.strip_prefix(flag).and_then(|r| r.strip_prefix('='));
    if let Some(value) = inline {
        return Ok(Some(value.to_owned()));
    }
    if arg != flag {
        return Ok(None);
    }
    let missing = || CliError::usage(format!("{flag} requires a value"));
    let value = args.get(*i).ok_or_else(missing)?;
    *i += 1;
    Ok(Some(value.clone()))
}

/// The files of a new project in `dest`, which must not exist or be
/// empty.
fn project_plan(dest: &Path, options: &NewOptions) -> Result<Plan, CliError> {
    if dest.exists() {
        let empty = dest
            .read_dir()
            .map(|mut d| d.next().is_none())
            .unwrap_or(false);
        if !empty {
            return Err(CliError::Io(format!(
                "`{}` already exists and is not empty",
                dest.display()
            )));
        }
    }
    let NewOptions {
        name,
        engine,
        template,
        ..
    } = options;
    let deps = Deps::new(*engine, options.path.as_deref())?;
    let ident = name.replace('-', "_");
    let url = engine.url(name);
    let url = url.as_deref();
    let mut files = vec![
        ("Cargo.toml", cargo_toml(name, &deps, *template)),
        ("src/main.rs", main_rs(&ident, url.is_some())),
        (".gitignore", "/target\n*.db\n.env\n".to_owned()),
        (".siderite/template.toml", manifest(*template)),
    ];
    if url.is_some() {
        files.push(("migrations/.gitkeep", String::new()));
    }
    match template {
        Template::Default => files.extend([
            ("siderite.toml", siderite_toml(name, url)),
            ("src/lib.rs", lib_rs(&ident)),
            ("README.md", readme(name)),
        ]),
        Template::Api => files.extend([
            ("siderite.toml", api::siderite_toml(name, url)),
            ("src/lib.rs", api::lib_rs(&ident)),
            ("tests/api.rs", api::tests_rs(&ident)),
            ("README.md", api::readme(name)),
        ]),
    }
    let mut plan = Plan::new(dest);
    for (path, contents) in files {
        // Generated Rust matches `cargo fmt`, so `verify` passes.
        let contents = if path.ends_with(".rs") {
            rustfmt(&contents)
        } else {
            contents
        };
        plan.add(path, contents)?;
    }
    Ok(plan)
}

/// `.siderite/template.toml`: where the project started, for upgrades.
fn manifest(template: Template) -> String {
    let (name, version) = (template.name(), template.version());
    let siderite = VERSION;
    format!(
        "\
# Written by `siderite new`: the template this project started from.
[template]
name = \"{name}\"
version = {version}
siderite = \"{siderite}\"
"
    )
}

/// Where the new project gets its siderite crates from.
struct Deps {
    siderite: String,
    cli: String,
    backends: String,
    testkit: String,
}

impl Deps {
    fn new(engine: Engine, root: Option<&Path>) -> Result<Self, CliError> {
        let Some(root) = root else {
            let registry = format!("version = \"{VERSION}\"");
            return Ok(Self {
                cli: format!("{registry}{}", engine.cli_features()),
                backends: engine.backends_dep(&registry),
                siderite: format!("{registry}{}", engine.web_features()),
                testkit: registry,
            });
        };
        let root = root
            .canonicalize()
            .map_err(|err| io_err("resolve --path", err))?;
        let crate_path = |pkg: &str| {
            let path = root.join("crates").join(pkg);
            format!("path = \"{}\"", path.display()).replace('\\', "/")
        };
        Ok(Self {
            siderite: crate_path("siderite") + &engine.web_features(),
            cli: crate_path("siderite-cli") + &engine.cli_features(),
            backends: engine.backends_dep(&crate_path("siderite-backends")),
            testkit: crate_path("siderite-testkit"),
        })
    }
}

fn cargo_toml(name: &str, deps: &Deps, template: Template) -> String {
    let Deps {
        siderite,
        cli,
        backends,
        testkit,
    } = deps;
    let dev = match template {
        Template::Default => String::new(),
        Template::Api => format!(
            "\n[dev-dependencies]\nsiderite-testkit = {{ {testkit} }}\n\
             serde_json = \"1\"\n"
        ),
    };
    let profile = crate::release_profile::toml();
    format!(
        "\
[package]
name = \"{name}\"
version = \"0.1.0\"
edition = \"2024\"

[dependencies]
# Turn on what the app uses: ws, forms, multipart, compression,
# static-files, cache, json-logs, ... (see the \"Feature flags\" reference;
# `siderite check` names a missing one).
siderite-web = {{ {siderite} }}
siderite-cli = {{ {cli} }}
{backends}tokio = {{ version = \"1\", features = [\"macros\", \"rt-multi-thread\"] }}
serde = {{ version = \"1\", features = [\"derive\"] }}

# Development commands (makemigrations, seed, ai, ...). The `siderite`
# tool turns this on for them; `siderite build --release` leaves it off.
[features]
dev = [\"siderite-cli/dev\", \"siderite-cli/ai\"]
{dev}
# Small release binaries; see the \"Deploying\" guide for `opt-level`
# and `panic = \"abort\"`. Unwinding stays on, so a panicking handler
# fails one request instead of the whole server.
{profile}"
    )
}

/// `siderite.toml` of the default template.
///
/// Args:
///     name: The package name.
///     url: The default database URL, if the project has a database.
///
/// Returns:
///     The file's text.
fn siderite_toml(name: &str, url: Option<&str>) -> String {
    let table = "\n[databases.default]\n";
    let databases = url.map(|url| format!("{table}url = \"{url}\"\n"));
    let databases = databases.unwrap_or_default();
    format!(
        "\
[app]
name = \"{name}\"

[server]
addr = \"127.0.0.1:8000\"
{databases}"
    )
}

fn readme(name: &str) -> String {
    format!(
        "\
# {name}

```bash
siderite run
```

Open http://127.0.0.1:8000/ and http://127.0.0.1:8000/docs.
"
    )
}

fn lib_rs(ident: &str) -> String {
    format!(
        "\
//! {ident} HTTP API.

use siderite::prelude::*;

/// Greeting.
#[get(\"/\")]
async fn index() -> PlainText<&'static str> {{
    PlainText(\"Hello, siderite!\")
}}

/// The application.
pub fn app() -> App {{
    App::new()
        .title(\"{ident}\")
        .version(\"0.1.0\")
        .routes(routes![index])
}}
"
    )
}

/// `src/main.rs`: the app's command line.
///
/// Args:
///     ident: The crate's identifier.
///     migrations: Whether the project has a database (and so a
///         `migrations/` directory).
///
/// Returns:
///     The file's text.
fn main_rs(ident: &str, migrations: bool) -> String {
    let migrations = if migrations {
        "\n        .migrations_dir(\"migrations\")"
    } else {
        ""
    };
    format!(
        "\
//! {ident} command line.

use siderite_cli::{{AppCli, CliSettings}};

#[tokio::main]
async fn main() -> std::process::ExitCode {{
    let settings = match siderite::config::load() {{
        Ok(settings) => CliSettings::from(&settings),
        Err(err) => {{
            eprintln!(\"{{err}}\");
            return std::process::ExitCode::from(1);
        }}
    }};
    AppCli::new({ident}::app)
        .settings(settings){migrations}
        .run()
        .await
}}
"
    )
}

fn io_err(what: &str, err: std::io::Error) -> CliError {
    CliError::Io(format!("cannot {what}: {err}"))
}

fn print_help() {
    println!(
        "\
siderite new NAME

Write a new API crate in NAME/.

Options:
  --database sqlite|postgres|mysql|none
                                     Default database (sqlite); none
                                     leaves out the ORM and migrations
  --template default|api             Project template (default); api adds
                                     a tested, documented endpoint
  --path DIR                         Path to a local siderite checkout
  --dry-run                          Show the files without writing them
  --help                             Show this help
"
    );
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|a| (*a).to_owned()).collect()
    }

    #[test]
    fn parses_name_and_flags() {
        let options = parse(&args(&[
            "new",
            "demo",
            "--database",
            "postgres",
            "--path",
            "/tmp/s",
            "--template=api",
        ]))
        .unwrap();
        assert_eq!(options.name, "demo");
        assert_eq!(options.engine, Engine::Postgres);
        assert_eq!(options.path, Some(PathBuf::from("/tmp/s")));
        assert_eq!(options.template, Template::Api);
        let default = parse(&args(&["new", "demo"])).unwrap();
        assert_eq!(default.template, Template::Default);
        assert!(parse(&args(&["new", "demo", "--template", "spa"])).is_err());
    }

    #[test]
    fn rejects_bad_names() {
        assert!(parse(&args(&["new"])).is_err());
        assert!(parse(&args(&["new", "Demo"])).is_err());
        assert!(parse(&args(&["new", "1demo"])).is_err());
    }

    #[test]
    fn depends_on_the_matching_release_without_a_path() {
        let version = VERSION;
        let deps = Deps::new(Engine::Postgres, None).unwrap();
        let expected = format!("version = \"{version}\"");
        assert!(deps.siderite.starts_with(&expected), "{}", deps.siderite);
        assert!(deps.siderite.contains("\"orm\"]"), "{}", deps.siderite);
        assert_eq!(deps.testkit, expected);
        assert!(deps.cli.starts_with(&expected), "{}", deps.cli);
        assert!(deps.backends.contains(&expected), "{}", deps.backends);
        assert!(!deps.cli.contains("git"), "{}", deps.cli);
    }

    #[test]
    fn a_project_without_a_database_leaves_out_the_orm() {
        let deps = Deps::new(Engine::NoDatabase, None).unwrap();
        assert!(deps.siderite.ends_with("[\"http2\", \"openapi\"]"));
        assert!(deps.cli.ends_with("[\"runtime\"]"), "{}", deps.cli);
        assert!(deps.backends.is_empty());
        let options = parse(&args(&["new", "demo", "--database=none"]));
        assert_eq!(options.unwrap().engine, Engine::NoDatabase);
        let toml = siderite_toml("demo", None);
        assert!(!toml.contains("databases"), "{toml}");
        let toml = api::siderite_toml("demo", None);
        assert!(!toml.contains("databases") && toml.contains("[log]"));
        assert!(!main_rs("demo", false).contains("migrations"));
        assert!(main_rs("demo", true).contains(".migrations_dir("));
    }

    #[test]
    fn writes_an_api_crate() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        let dir = std::env::temp_dir().join(format!(
            "siderite-new-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("demo_app");
        let options = NewOptions {
            name: "demo_app".to_owned(),
            engine: Engine::Sqlite,
            path: Some(root.clone()),
            template: Template::Default,
        };
        let plan = project_plan(&dest, &options);
        let plan = plan.unwrap();
        let text = preview(&plan.check().unwrap());
        assert!(text.contains("create src/main.rs"), "{text}");
        assert!(!dest.exists(), "the preview wrote files");
        plan.apply().unwrap();
        // Applying again changes nothing; edited files are never replaced.
        std::fs::write(dest.join("README.md"), "mine\n").unwrap();
        let again = project_plan(&dest, &options);
        assert!(again.is_err(), "a non-empty directory is refused");
        let cargo = std::fs::read_to_string(dir.join("demo_app/Cargo.toml")).unwrap();
        assert!(cargo.contains("name = \"demo_app\""));
        assert!(cargo.contains("siderite-cli"));
        assert!(cargo.contains("[profile.release]"), "{cargo}");
        assert!(cargo.contains("default-features = false"), "{cargo}");
        assert!(cargo.contains("\"runtime\", \"sqlite\""), "{cargo}");
        let dir_path = dir.join("demo_app");
        let dev = crate::manifest::dev_feature_args(&dir_path);
        assert_eq!(dev, ["--features", "dev"], "{cargo}");
        assert!(
            crate::release_profile::missing(&cargo).is_empty(),
            "{cargo}"
        );
        assert!(dir.join("demo_app/src/lib.rs").is_file());
        assert!(dir.join("demo_app/src/main.rs").is_file());
        assert!(dir.join("demo_app/siderite.toml").is_file());
        let _ = std::fs::remove_dir_all(dir);
    }
}

//! `cargo build` with machine-readable output: rendered diagnostics go to
//! stderr as cargo would print them, and the executable of the selected
//! binary is taken from the artifact messages instead of being guessed.

use crate::cargo_msg::{self, Artifact, CargoMessage, CompilerDiagnostic};
use crate::error::CliError;
use crate::process;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

/// What to build.
#[derive(Debug, Clone)]
pub(crate) struct BuildSpec {
    /// The `cargo` program.
    pub cargo: PathBuf,
    /// Package directory.
    pub dir: PathBuf,
    /// `--bin`, when the package has several binaries.
    pub bin: Option<String>,
    /// `--release --locked`: the optimized build of the locked
    /// dependency versions.
    pub release: bool,
}

/// The result of one build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Built {
    /// The build succeeded; the binary to run.
    Ready(PathBuf),
    /// Compilation failed; diagnostics were printed.
    Failed,
}

/// Run the build, printing diagnostics to stderr. Return None on shutdown.
///
/// Errors:
///   [`CliError::Io`] when cargo cannot be started, or a successful build
///   names no runnable binary.
pub(crate) async fn build(
    spec: &BuildSpec,
    shutdown: impl Future<Output = ()>,
) -> Result<Option<Built>, CliError> {
    let mut command = Command::new(&spec.cargo);
    command
        .args(["build", "--message-format=json-diagnostic-rendered-ansi"])
        .current_dir(&spec.dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    if let Some(bin) = &spec.bin {
        command.arg("--bin").arg(bin);
    }
    if spec.release {
        command.args(["--release", "--locked"]);
    } else {
        command.args(crate::manifest::dev_feature_args(&spec.dir));
    }
    let (mut child, guard) = process::spawn(command)
        .map_err(|err| crate::workspace::spawn_error("cargo build", &err))?;
    let (status, exes) = tokio::select! {
        result = async {
            let exes = read_output(&mut child).await;
            (child.wait().await, exes)
        } => result,
        () = shutdown => {
            guard.cancel(&mut child).await;
            return Ok(None);
        }
    };
    let wait_error = |err| CliError::Io(format!("cargo build: {err}"));
    let status = status.map_err(wait_error)?;
    guard.finish();
    if !status.success() {
        return Ok(Some(Built::Failed));
    }
    let exe = pick(exes, spec.bin.as_deref(), &spec.dir)?;
    Ok(Some(Built::Ready(exe)))
}

async fn read_output(child: &mut Child) -> Vec<(String, PathBuf)> {
    let mut exes = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            match message(&line) {
                Message::Rendered(text) => eprint!("{text}"),
                Message::Executable(name, path) => exes.push((name, path)),
                Message::Other => {}
            }
        }
    }
    exes
}

/// One line of cargo's JSON output, as far as the build cares.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Message {
    /// A compiler diagnostic, rendered for a terminal.
    Rendered(String),
    /// A binary target was linked: `(target name, executable)`.
    Executable(String, PathBuf),
    /// Anything else (build scripts, libraries, the final status).
    Other,
}

/// Classify one JSON line; non-JSON lines are ignored.
pub(crate) fn message(line: &str) -> Message {
    match cargo_msg::parse(line) {
        CargoMessage::Compiler(diag) => rendered(diag),
        CargoMessage::Artifact(artifact) => executable(artifact),
        CargoMessage::Other | CargoMessage::Text => Message::Other,
    }
}

fn rendered(diag: CompilerDiagnostic) -> Message {
    diag.rendered.map_or(Message::Other, Message::Rendered)
}

fn executable(artifact: Artifact) -> Message {
    let is_bin = artifact.target.kind.iter().any(|k| k == "bin");
    match (is_bin, artifact.executable) {
        (true, Some(exe)) => Message::Executable(artifact.target.name, exe),
        _ => Message::Other,
    }
}

/// `(target name, executable)` of a linked binary.
type Exe = (String, PathBuf);
type Picked = Result<PathBuf, CliError>;

/// The executable to run: the named binary, else the only one.
fn pick(exes: Vec<Exe>, bin: Option<&str>, dir: &Path) -> Picked {
    let mut matching: Vec<PathBuf> = exes
        .into_iter()
        .filter(|(name, _)| bin.is_none_or(|b| b == name))
        .map(|(_, path)| path)
        .collect();
    matching.dedup();
    match matching.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(CliError::Io(format!(
            "cargo build in {} produced no binary to run",
            dir.display()
        ))),
        _ => Err(CliError::usage(
            "the package has several binaries; pass --bin NAME",
        )),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn classifies_cargo_messages() {
        let rendered = r#"{"reason":"compiler-message","message":
            {"level":"error","message":"x","rendered":"error[E0425]: x\n"}}"#;
        let rendered = rendered.replace('\n', " ");
        assert_eq!(
            message(&rendered),
            Message::Rendered("error[E0425]: x\n".into())
        );
        let artifact = r#"{"reason":"compiler-artifact","target":
            {"kind":["bin"],"name":"app"},"executable":"/t/debug/app"}"#;
        let artifact = artifact.replace('\n', " ");
        assert_eq!(
            message(&artifact),
            Message::Executable("app".into(), "/t/debug/app".into())
        );
        let lib = r#"{"reason":"compiler-artifact","target":
            {"kind":["lib"],"name":"x"},"executable":null}"#;
        assert_eq!(message(&lib.replace('\n', " ")), Message::Other);
        assert_eq!(message("Compiling app"), Message::Other);
    }

    #[test]
    fn picks_the_selected_binary() {
        let dir = Path::new("/p");
        let exes = || {
            vec![
                ("a".to_owned(), PathBuf::from("/t/a")),
                ("b".to_owned(), PathBuf::from("/t/b")),
            ]
        };
        let picked = pick(exes(), Some("b"), dir).unwrap();
        assert_eq!(picked, PathBuf::from("/t/b"));
        assert_eq!(pick(exes(), None, dir).unwrap_err().exit_code(), 2);
        assert_eq!(pick(Vec::new(), None, dir).unwrap_err().exit_code(), 1);
    }
}

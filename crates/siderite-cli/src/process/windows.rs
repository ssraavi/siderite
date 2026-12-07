use super::{GONE_BOUND, Started, Stopped};
use crate::error::CliError;
use processkit::{ProcessGroup, Signal, StdioMode};
use std::fmt;
use std::future::{Future, poll_fn};
use std::io;
use std::os::windows::process::ExitStatusExt;
use std::path::Path;
use std::pin::Pin;
use std::process::ExitStatus;
use std::task::Poll;
use std::time::Duration;
use tokio::process::{Child, Command};

// The Job Object is installed before the child starts running.
pub(crate) struct KillOnDrop(ProcessGroup);

impl KillOnDrop {
    pub(crate) async fn cancel(self, child: &mut Child) {
        drop(self);
        let _ = child.wait().await;
    }

    pub(crate) fn finish(self) {
        // The job owns any descendants the reaped leader left behind.
        drop(self.0);
    }
}

pub(crate) fn spawn(command: Command) -> io::Result<(Child, KillOnDrop)> {
    let group = ProcessGroup::new().map_err(io::Error::other)?;
    let child = group
        .spawn(command)
        .map_err(|error| match error.into_reason() {
            processkit::ErrorReason::Spawn { source, .. } => source,
            reason => io::Error::other(reason.to_string()),
        })?;
    Ok((child, KillOnDrop(group)))
}

type Exit = Pin<Box<dyn Future<Output = io::Result<ExitStatus>> + Send>>;

pub(crate) struct App {
    group: ProcessGroup,
    exit: Exit,
    pid: u32,
}

impl fmt::Debug for App {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("App")
            .field("pid", &self.pid)
            .finish_non_exhaustive()
    }
}

impl App {
    pub async fn start(exe: &Path, args: &[String], dir: &Path) -> Started {
        let command = processkit::Command::new(exe)
            .args(args)
            .current_dir(dir)
            .stdout(StdioMode::Inherit)
            .stderr(StdioMode::Inherit)
            .windows_graceful_ctrl_break();
        let group = ProcessGroup::new()
            .map_err(io::Error::other)
            .map_err(|err| crate::fsio::io_error("start", exe, &err))?;
        let child = group
            .start(&command)
            .await
            .map_err(io::Error::other)
            .map_err(|err| crate::fsio::io_error("start", exe, &err))?;
        let pid = child
            .pid()
            .ok_or_else(|| CliError::Io("the app exited at once".into()))?;
        let exit = Box::pin(async move {
            let outcome = child.wait().await.map_err(io::Error::other)?;
            outcome
                .code()
                .map(|code| ExitStatus::from_raw(code as u32))
                .ok_or_else(|| io::Error::other("app exit code unavailable"))
        });
        Ok(Self { group, exit, pid })
    }

    pub(crate) const fn pid(&self) -> u32 {
        self.pid
    }

    pub(crate) async fn exited(&mut self) -> io::Result<ExitStatus> {
        self.exit.as_mut().await
    }

    async fn has_exited(&mut self) -> bool {
        let exit = &mut self.exit;
        poll_fn(|cx| Poll::Ready(exit.as_mut().poll(cx).is_ready())).await
    }

    pub(crate) async fn stop(mut self, grace: Duration) -> Stopped {
        let how = if self.has_exited().await {
            Stopped::AlreadyExited
        } else if self.group.signal(Signal::Term).is_ok() {
            match tokio::time::timeout(grace, self.exited()).await {
                Ok(Ok(_)) => Stopped::Graceful,
                _ => Stopped::Killed,
            }
        } else if self.has_exited().await {
            Stopped::AlreadyExited
        } else {
            Stopped::Killed
        };
        let _ = self.group.kill_all();
        let _ = tokio::time::timeout(GONE_BOUND, async {
            while self
                .group
                .members()
                .is_ok_and(|members| !members.is_empty())
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        how
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use processkit::{MemberInfo, process_is_alive};

    #[tokio::test]
    async fn dropping_the_job_stops_the_process_tree() -> io::Result<()> {
        let mut command = Command::new("cmd.exe");
        command.args(["/C", "ping -t 127.0.0.1 >NUL"]);
        let (mut child, guard) = spawn(command)?;
        let members = wait_tree(&guard.0).await?;
        drop(guard);
        tokio::time::timeout(GONE_BOUND, child.wait()).await??;
        assert_tree_stopped(members).await
    }

    async fn wait_tree(group: &ProcessGroup) -> io::Result<Vec<MemberInfo>> {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let members = group.members_info().map_err(io::Error::other)?;
                if members.len() >= 2 {
                    return Ok(members);
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await?
    }

    async fn assert_tree_stopped(members: Vec<MemberInfo>) -> io::Result<()> {
        tokio::time::timeout(GONE_BOUND, async {
            for member in members {
                let pid = member.pid();
                let token = member.start_time();
                while process_is_alive(pid, token).map_err(io::Error::other)? {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }
            Ok::<_, io::Error>(())
        })
        .await??;
        Ok(())
    }

    #[tokio::test]
    async fn forced_stop_kills_descendants() -> io::Result<()> {
        let dir = crate::fixtures::ScratchDir::new("windows-job");
        let exe = std::env::current_exe()?;
        let fixture = "process::windows::tests::stubborn_tree";
        let args = fixture_args(fixture);
        let app = App::start(&exe, &args, dir.path())
            .await
            .map_err(io::Error::other)?;
        let members = wait_tree(&app.group).await?;

        assert_eq!(app.stop(Duration::ZERO).await, Stopped::Killed);
        assert_tree_stopped(members).await
    }

    #[tokio::test]
    #[ignore = "launched by forced_stop_kills_descendants"]
    async fn stubborn_tree() -> io::Result<()> {
        use std::process::Stdio;

        // Register the handler before the worker enters the job.
        let _ignore_break = tokio::signal::windows::ctrl_break()?;
        // A separate console group won't receive the leader's Ctrl+Break.
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        let mut worker = Command::new("ping.exe");
        worker
            .args(["-t", "127.0.0.1"])
            .creation_flags(CREATE_NEW_PROCESS_GROUP)
            .stdout(Stdio::null())
            .kill_on_drop(true);
        worker.spawn()?.wait().await?;
        Ok(())
    }

    #[tokio::test]
    async fn exit_while_signaling_is_already_exited() -> io::Result<()> {
        // An empty job cannot receive a graceful signal. Model a child
        // whose exit becomes observable only after that signal fails.
        let mut seen = false;
        let exit = poll_fn(move |_| {
            if std::mem::replace(&mut seen, true) {
                Poll::Ready(Ok(ExitStatus::from_raw(0)))
            } else {
                Poll::Pending
            }
        });
        let app = App {
            group: ProcessGroup::new().map_err(io::Error::other)?,
            exit: Box::pin(exit),
            pid: 0,
        };
        assert_eq!(app.stop(Duration::ZERO).await, Stopped::AlreadyExited);
        Ok(())
    }

    const CONSOLE_FIXTURE: &str = "SIDERITE_GRACEFUL_TEST_CONSOLE";
    const ADDRESS_FILE: &str = "address";
    const STOPPED_FILE: &str = "stopped";

    fn fixture_args(test: &str) -> Vec<String> {
        ["--ignored", "--exact", test, "--nocapture"]
            .map(String::from)
            .into()
    }

    #[tokio::test]
    async fn ctrl_break_drains_the_server() -> io::Result<()> {
        use std::os::windows::process::CommandExt;
        use std::process::Stdio;

        let dir = crate::fixtures::ScratchDir::new("ctrl-break");
        let exe = std::env::current_exe()?;
        let mut command = Command::new(exe);
        let fixture = "process::windows::tests::graceful_stop_in_console";
        command
            .args(fixture_args(fixture))
            .current_dir(dir.path())
            .env(CONSOLE_FIXTURE, "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // GitHub Actions may start the test harness without a console.
        const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
        command.as_std_mut().creation_flags(CREATE_NEW_CONSOLE);
        let child = command.spawn()?;
        let wait = child.wait_with_output();
        let timeout = Duration::from_secs(30);
        let output = tokio::time::timeout(timeout, wait).await??;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stdout}\n{stderr}");
        assert!(dir.path().join(STOPPED_FILE).is_file());
        Ok(())
    }

    #[tokio::test]
    #[ignore = "launched in a fresh console by ctrl_break_drains_the_server"]
    async fn graceful_stop_in_console() -> io::Result<()> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpStream;

        if std::env::var_os(CONSOLE_FIXTURE).is_none() {
            return Ok(());
        }
        let socket = std::net::TcpListener::bind("127.0.0.1:0")?;
        let addr = socket.local_addr()?;
        drop(socket);
        std::fs::write(ADDRESS_FILE, addr.to_string())?;

        let exe = std::env::current_exe()?;
        let fixture = "process::windows::tests::server_in_console";
        let args = fixture_args(fixture);
        let dir = std::env::current_dir()?;
        let app = App::start(&exe, &args, &dir)
            .await
            .map_err(io::Error::other)?;
        let ready = async {
            let mut stream = loop {
                if let Ok(stream) = TcpStream::connect(addr).await {
                    break stream;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            };
            let request = b"GET / HTTP/1.0\r\nHost: localhost\r\n\r\n";
            stream.write_all(request).await?;
            let mut response = Vec::new();
            stream.read_to_end(&mut response).await?;
            assert!(response.starts_with(b"HTTP/1.0 200"));
            Ok::<_, io::Error>(())
        };
        tokio::time::timeout(Duration::from_secs(10), ready).await??;
        assert_eq!(app.stop(Duration::from_secs(5)).await, Stopped::Graceful);
        assert!(Path::new(STOPPED_FILE).is_file());
        Ok(())
    }

    #[tokio::test]
    #[ignore = "launched by graceful_stop_in_console"]
    async fn server_in_console() -> io::Result<()> {
        if std::env::var_os(CONSOLE_FIXTURE).is_none() {
            return Ok(());
        }
        let addr = std::fs::read_to_string(ADDRESS_FILE)?;
        use siderite_core::{App, get};
        App::new()
            .route("/", get(|| async { "ready" }))
            .on_shutdown(|| async {
                use siderite_core::ApiError;
                std::fs::write(STOPPED_FILE, "drained")
                    .map_err(|err| ApiError::internal(err.to_string()))
            })
            .run(&addr)
            .await
            .map_err(io::Error::other)
    }
}

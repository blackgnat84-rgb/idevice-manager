//! Find and run the external command-line tools.
//!
//! Dropping the future of a running command kills the tool.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::time::timeout;

#[derive(Debug)]
pub enum Error {
    NotFound(&'static str),
    Start(&'static str, std::io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotFound(tool) => {
                write!(
                    f,
                    "'{tool}' was not found. Install it: {}",
                    install_hint(tool)
                )
            }
            Error::Start(tool, error) => write!(f, "Could not start '{tool}': {error}"),
        }
    }
}

impl std::error::Error for Error {}

/// Every external tool the app runs: name, what it is for, and how to install it.
pub const KNOWN_TOOLS: &[(&str, &str, &str)] = &[
    (
        "idevice_id",
        "Lists devices in normal mode",
        "sudo apt install libimobiledevice-utils",
    ),
    (
        "ideviceinfo",
        "Reads device details",
        "sudo apt install libimobiledevice-utils",
    ),
    (
        "ideviceenterrecovery",
        "Enter Recovery",
        "sudo apt install libimobiledevice-utils",
    ),
    (
        "idevicediagnostics",
        "Reboot, Shut Down and battery health",
        "sudo apt install libimobiledevice-utils",
    ),
    (
        "irecovery",
        "Recovery and DFU devices, ramdisk boot",
        "sudo apt install irecovery",
    ),
    (
        "iproxy",
        "SSH tunnel to a booted ramdisk",
        "sudo apt install libusbmuxd-tools",
    ),
    (
        "ssh",
        "Open SSH Terminal",
        "sudo apt install openssh-client",
    ),
    (
        "gaster",
        "Pwned DFU on A7 to A11 (checkm8)",
        "https://github.com/0x7ff/gaster",
    ),
    (
        "ipwndfu",
        "Pwned DFU, alternative to gaster",
        "https://github.com/axi0mX/ipwndfu",
    ),
    ("aria2c", "Firmware downloads", "sudo apt install aria2"),
    (
        "idevicerestore",
        "Signed restores and updates",
        "sudo apt install idevicerestore",
    ),
    (
        "futurerestore",
        "SHSH blob restores",
        "https://github.com/futurerestore/futurerestore/releases",
    ),
    (
        "tsschecker",
        "Saving SHSH blobs",
        "https://github.com/1Conan/tsschecker/releases",
    ),
    (
        "turdusra1n",
        "turdus merula restores (A9, A10)",
        "https://sep.lol",
    ),
    (
        "turdus_merula",
        "turdus merula restores (A9, A10)",
        "https://sep.lol",
    ),
    (
        "img4tool",
        "Reads and builds IMG4 files",
        "https://github.com/tihmstar/img4tool",
    ),
    (
        "pzb",
        "Fetches single files from an IPSW",
        "https://github.com/tihmstar/partialZipBrowser",
    ),
];

/// How to install a tool: an apt command or a download page.
pub fn install_hint(tool: &str) -> &'static str {
    KNOWN_TOOLS
        .iter()
        .find(|(name, _, _)| *name == tool)
        .map_or("it", |(_, _, install)| install)
}

/// Where the tools are: the `IDM_TOOLS_DIR` directory first, then `PATH`.
#[derive(Clone, Debug)]
pub struct Tools {
    directories: Vec<PathBuf>,
}

impl Tools {
    pub fn from_env() -> Self {
        let bundled = std::env::var_os("IDM_TOOLS_DIR").filter(|dir| !dir.is_empty());
        let path = std::env::var_os("PATH").unwrap_or_default();
        Self {
            directories: bundled
                .map(PathBuf::from)
                .into_iter()
                .chain(std::env::split_paths(&path))
                .collect(),
        }
    }

    #[cfg(test)]
    pub fn in_directory(directory: &Path) -> Self {
        Self {
            directories: vec![directory.to_owned()],
        }
    }

    pub fn find(&self, tool: &'static str) -> Result<PathBuf, Error> {
        let file = format!("{tool}{}", std::env::consts::EXE_SUFFIX);
        self.directories
            .iter()
            .map(|directory| directory.join(&file))
            .find(|path| is_executable(path))
            .ok_or(Error::NotFound(tool))
    }

    /// Run a tool to completion, or kill it after `limit`. Failing is not an `Err`: only
    /// not being able to start is.
    pub async fn run<A: Into<OsString>>(
        &self,
        tool: &'static str,
        args: impl IntoIterator<Item = A>,
        limit: Duration,
    ) -> Result<Output, Error> {
        self.run_streaming(tool, args, limit, |_| {}).await
    }

    /// Like [`Tools::run`], and call `on_line` for each line of either stream as it arrives.
    pub async fn run_streaming<A: Into<OsString>>(
        &self,
        tool: &'static str,
        args: impl IntoIterator<Item = A>,
        limit: Duration,
        on_line: impl FnMut(&str),
    ) -> Result<Output, Error> {
        let mut command = Command::new(self.find(tool)?);
        command.args(args.into_iter().map(Into::into));
        execute(command, tool, limit, on_line).await
    }

    /// Start a tool that runs until the returned child is dropped, such as a tunnel.
    /// Needs to be called inside the Tokio runtime.
    pub fn spawn<A: Into<OsString>>(
        &self,
        tool: &'static str,
        args: impl IntoIterator<Item = A>,
    ) -> Result<tokio::process::Child, Error> {
        Command::new(self.find(tool)?)
            .args(args.into_iter().map(Into::into))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| Error::Start(tool, error))
    }

    /// Run a command in a new terminal window, which outlives the app.
    /// shortcut: Linux terminals only; add macOS (open -a Terminal) and Windows when needed.
    pub fn open_in_terminal(&self, command: &[&str]) -> Result<(), String> {
        let terminals: [(&'static str, &str); 4] = [
            ("x-terminal-emulator", "-e"),
            ("gnome-terminal", "--"),
            ("konsole", "-e"),
            ("xterm", "-e"),
        ];
        let (path, flag) = terminals
            .iter()
            .find_map(|(name, flag)| Some((self.find(name).ok()?, *flag)))
            .ok_or("No terminal emulator was found. Install xterm or gnome-terminal.")?;
        std::process::Command::new(path)
            .arg(flag)
            .args(command)
            .spawn()
            .map(drop)
            .map_err(|e| format!("Could not open a terminal: {e}"))
    }

    /// For restores: no practical time limit, run in `dir`, and line-buffer the tool's
    /// output where `stdbuf` exists, because idevicerestore block-buffers its log.
    pub async fn run_job<A: Into<OsString>>(
        &self,
        tool: &'static str,
        args: impl IntoIterator<Item = A>,
        dir: &Path,
        on_line: impl FnMut(&str),
    ) -> Result<Output, Error> {
        let path = self.find(tool)?;
        let mut command = match self.find("stdbuf") {
            Ok(stdbuf) if cfg!(target_os = "linux") => {
                let mut command = Command::new(stdbuf);
                command.arg("-oL").arg(path);
                command
            }
            _ => Command::new(path),
        };
        command
            .args(args.into_iter().map(Into::into))
            .current_dir(dir);
        execute(command, tool, Duration::from_secs(24 * 3600), on_line).await
    }
}

async fn execute(
    mut command: Command,
    tool: &'static str,
    limit: Duration,
    mut on_line: impl FnMut(&str),
) -> Result<Output, Error> {
    {
        let mut child = command
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| Error::Start(tool, error))?;
        let mut stdout = Lines::new(child.stdout.take().expect("stdout is piped"));
        let mut stderr = Lines::new(child.stderr.take().expect("stderr is piped"));

        let mut output = Output::default();
        let finished = timeout(limit, async {
            let (mut stdout_open, mut stderr_open) = (true, true);
            while stdout_open || stderr_open {
                tokio::select! {
                    line = stdout.next(), if stdout_open => match line {
                        Some(line) => { on_line(&line); output.stdout.push(line); }
                        None => stdout_open = false,
                    },
                    line = stderr.next(), if stderr_open => match line {
                        Some(line) => { on_line(&line); output.stderr.push(line); }
                        None => stderr_open = false,
                    },
                }
            }
            child.wait().await
        })
        .await;
        match finished {
            Ok(status) => {
                output.status = Some(status.map_err(|error| Error::Start(tool, error))?);
            }
            Err(_) => {
                // Also reaps it. An error here means that it has already exited.
                let _ = child.kill().await;
            }
        }
        Ok(output)
    }
}

fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    metadata.is_file()
}

#[derive(Debug, Default)]
pub struct Output {
    /// `None` if the time limit ran out.
    pub status: Option<ExitStatus>,
    pub stdout: Vec<String>,
    pub stderr: Vec<String>,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.status.is_some_and(|status| status.success())
    }

    pub fn timed_out(&self) -> bool {
        self.status.is_none()
    }

    /// Why the tool failed, in its own words where it said something.
    pub fn failure(&self) -> String {
        match self.status {
            None => "The device did not respond in time".into(),
            Some(status) => self
                .stderr
                .last()
                .or(self.stdout.last())
                .cloned()
                .unwrap_or_else(|| status.to_string()),
        }
    }
}

/// Splits a stream at `\n` and at `\r`, which progress displays use. Skips blank lines.
struct Lines<R> {
    stream: R,
    pending: Vec<u8>,
    ended: bool,
}

impl<R: AsyncRead + Unpin> Lines<R> {
    fn new(stream: R) -> Self {
        Self {
            stream,
            pending: Vec::new(),
            ended: false,
        }
    }

    /// Safe to cancel: everything read so far stays in `pending`.
    async fn next(&mut self) -> Option<String> {
        loop {
            while let Some(end) = self.pending.iter().position(|b| matches!(b, b'\n' | b'\r')) {
                let line: Vec<u8> = self.pending.drain(..=end).collect();
                if end > 0 {
                    return Some(String::from_utf8_lossy(&line[..end]).into_owned());
                }
            }
            if self.ended {
                let rest = std::mem::take(&mut self.pending);
                return (!rest.is_empty()).then(|| String::from_utf8_lossy(&rest).into_owned());
            }
            match self.stream.read_buf(&mut self.pending).await {
                Ok(0) | Err(_) => self.ended = true,
                Ok(_) => {}
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::core::device::fakes::FakeTools;

    const LIMIT: Duration = Duration::from_secs(5);

    #[tokio::test]
    async fn captures_both_streams_and_the_exit_code() {
        let fake = FakeTools::new();
        fake.write(
            "idevice_id",
            r"printf 'one\n\n10%%\r20%%\rlast'; echo problem >&2; exit 3",
        );
        let mut seen = 0;
        let output = fake
            .tools()
            .run_streaming("idevice_id", ["-l"], LIMIT, |_| seen += 1)
            .await
            .unwrap();
        assert_eq!(output.stdout, ["one", "10%", "20%", "last"]);
        assert_eq!(output.stderr, ["problem"]);
        assert_eq!(seen, 5);
        assert!(!output.ok() && !output.timed_out());
        assert_eq!(output.failure(), "problem");
    }

    #[tokio::test]
    async fn large_output_on_both_streams_does_not_deadlock() {
        let fake = FakeTools::new();
        fake.write("idevice_id", "seq 60000; seq 60000 >&2");
        let output = fake.tools().run("idevice_id", ["-l"], LIMIT).await.unwrap();
        assert_eq!((output.stdout.len(), output.stderr.len()), (60000, 60000));
    }

    #[tokio::test]
    async fn slow_tools_are_killed() {
        let fake = FakeTools::new();
        fake.write("idevice_id", "exec sleep 30");
        let begin = Instant::now();
        let limit = Duration::from_millis(200);
        let output = fake.tools().run("idevice_id", ["-l"], limit).await.unwrap();
        assert!(output.timed_out() && !output.ok());
        assert!(begin.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn dropping_the_future_kills_the_tool() {
        let fake = FakeTools::new();
        let pid_file = fake.path().join("pid");
        fake.write(
            "idevice_id",
            &format!(
                "echo $$ > '{}'; echo ready; exec sleep 30",
                pid_file.display()
            ),
        );
        let (ready, started) = tokio::sync::oneshot::channel();
        let mut ready = Some(ready);
        let tools = fake.tools();
        tokio::select! {
            _ = tools.run_streaming("idevice_id", ["-l"], LIMIT, |_| {
                let _ = ready.take().unwrap().send(());
            }) => panic!("it should still be running"),
            _ = async { started.await.unwrap() } => {}
        }
        let pid = std::fs::read_to_string(pid_file).unwrap();
        let alive = || {
            std::process::Command::new("kill")
                .args(["-0", pid.trim()])
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success()
        };
        for _ in 0..100 {
            if !alive() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("still running");
    }

    #[tokio::test]
    async fn missing_tools_are_explained() {
        let fake = FakeTools::new();
        let error = fake.tools().find("iproxy").unwrap_err();
        assert!(matches!(error, Error::NotFound("iproxy")));
        std::fs::write(fake.path().join("idevicerestore"), "not executable").unwrap();
        let error = fake.tools().find("idevicerestore").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("sudo apt install idevicerestore")
        );
    }
}

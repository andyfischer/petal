//! Running one tool call as a child `petal` process.
//!
//! A snippet may loop forever, panic, overflow its stack or print without
//! end, and the server must outlive all of that. So every call runs as a
//! separate process of this same binary (the subcommand the tool wraps), with
//! a wall-clock limit and a cap on what it may print; on either, the child is
//! killed and the call reports what it got so far.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// What a child run produced. `note` says why it was cut short (timeout,
/// too much output), when it was; the tool results append it.
#[derive(Debug, Default, Clone)]
pub(crate) struct RunOutput {
    pub stdout: String,
    pub stderr: String,
    /// The exit status; 1 when the process had none (killed by a signal,
    /// including our own kill on timeout), as the old TypeScript server
    /// reported it.
    pub exit_code: i32,
    pub note: Option<String>,
}

/// Runs `petal <args>`. A trait so the protocol and tool tests can stand in
/// a fake that records the argv instead of starting processes.
pub(crate) trait Runner: Sync {
    /// Called before every tool call; an `Err` becomes the call's
    /// (`isError`) result. The real runner rebuilds the binary here when
    /// asked to (`petal mcp --rebuild`).
    fn prepare(&self) -> Result<(), String> {
        Ok(())
    }
    fn run(&self, args: &[String]) -> RunOutput;
}

/// The real [`Runner`]: a child process of `exe` (this binary).
pub(crate) struct ChildRunner {
    pub exe: PathBuf,
    pub timeout: Duration,
    /// Bytes kept per stream; past this the child is killed.
    pub max_output: usize,
    /// `--rebuild <Cargo.toml>`: `cargo build` this manifest before each
    /// call, so a server started from a checkout runs the current code.
    pub rebuild: Option<PathBuf>,
}

/// A cold `cargo build` takes far longer than a snippet may, and a build cut
/// short reads as a failure; the old server allowed it ten minutes too.
const BUILD_TIMEOUT: Duration = Duration::from_secs(600);

impl Runner for ChildRunner {
    fn prepare(&self) -> Result<(), String> {
        let Some(manifest) = &self.rebuild else {
            return Ok(());
        };
        let mut cmd = Command::new("cargo");
        cmd.arg("build")
            .arg("--quiet")
            .arg("--manifest-path")
            .arg(manifest);
        let out = run_capped(cmd, BUILD_TIMEOUT, self.max_output);
        if out.exit_code == 0 && out.note.is_none() {
            Ok(())
        } else {
            let mut text = format!("Build failed:\n{}", out.stderr);
            if let Some(note) = out.note {
                text.push_str(&format!("\n{note}"));
            }
            Err(text)
        }
    }

    fn run(&self, args: &[String]) -> RunOutput {
        let mut cmd = Command::new(&self.exe);
        cmd.args(args);
        run_capped(cmd, self.timeout, self.max_output)
    }
}

enum Event {
    Closed,
    Overflow,
}

/// Run `cmd` with stdin closed (it must never read the protocol stream) and
/// both output streams captured, killing it after `timeout` or once a stream
/// passes `max_output` bytes.
pub(crate) fn run_capped(mut cmd: Command, timeout: Duration, max_output: usize) -> RunOutput {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            return RunOutput {
                stderr: format!("petal mcp: could not start {:?}: {e}", cmd.get_program()),
                exit_code: 1,
                ..RunOutput::default()
            };
        }
    };
    let (tx, rx) = mpsc::channel();
    let stdout = read_stream(child.stdout.take().expect("piped"), max_output, tx.clone());
    let stderr = read_stream(child.stderr.take().expect("piped"), max_output, tx);

    // Both streams close when the child exits; wait for that, the deadline,
    // or an overflow, whichever comes first.
    #[allow(clippy::disallowed_methods, reason = "petal mcp runs natively")]
    let deadline = std::time::Instant::now() + timeout;
    let mut open = 2;
    let mut note = None;
    while open > 0 {
        #[allow(clippy::disallowed_methods, reason = "petal mcp runs natively")]
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match rx.recv_timeout(left) {
            Ok(Event::Closed) => open -= 1,
            Ok(Event::Overflow) => {
                note = Some(format!(
                    "petal mcp: the output passed {} bytes; the process was killed",
                    max_output
                ));
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                note = Some(format!(
                    "petal mcp: timed out after {}; the process was killed",
                    describe(timeout)
                ));
                break;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    if note.is_some() {
        let _ = child.kill();
    }
    let status = child.wait();
    let text = |h: thread::JoinHandle<Vec<u8>>| {
        String::from_utf8_lossy(&h.join().unwrap_or_default()).into_owned()
    };
    RunOutput {
        stdout: text(stdout),
        stderr: text(stderr),
        exit_code: status.ok().and_then(|s| s.code()).unwrap_or(1),
        note,
    }
}

/// Drain `stream` on its own thread, keeping the first `max` bytes. Sends
/// `Overflow` once when it passes them, and `Closed` at end of stream.
fn read_stream(
    mut stream: impl Read + Send + 'static,
    max: usize,
    tx: mpsc::Sender<Event>,
) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut kept = Vec::new();
        let mut buf = [0u8; 8192];
        let mut overflowed = false;
        loop {
            match stream.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let room = max.saturating_sub(kept.len());
                    kept.extend_from_slice(&buf[..n.min(room)]);
                    if n > room && !overflowed {
                        overflowed = true;
                        let _ = tx.send(Event::Overflow);
                    }
                }
            }
        }
        let _ = tx.send(Event::Closed);
        kept
    })
}

/// `10 s`, `1.5 s`.
fn describe(d: Duration) -> String {
    format!("{} s", d.as_secs_f64())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(script);
        cmd
    }

    #[test]
    fn captures_both_streams_and_the_exit_code() {
        let out = run_capped(
            sh("echo out; echo err >&2; exit 3"),
            Duration::from_secs(10),
            1 << 20,
        );
        assert_eq!(out.stdout, "out\n");
        assert_eq!(out.stderr, "err\n");
        assert_eq!(out.exit_code, 3);
        assert!(out.note.is_none());
    }

    #[test]
    fn kills_a_child_past_its_deadline() {
        let out = run_capped(
            sh("echo started; exec sleep 30"),
            Duration::from_millis(300),
            1 << 20,
        );
        assert_eq!(out.stdout, "started\n");
        assert_eq!(out.exit_code, 1);
        assert!(out.note.unwrap().contains("timed out after 0.3 s"));
    }

    #[test]
    fn kills_a_child_that_prints_too_much() {
        let out = run_capped(sh("exec yes"), Duration::from_secs(10), 1000);
        assert_eq!(out.stdout.len(), 1000);
        assert!(out.note.unwrap().contains("passed 1000 bytes"));
    }

    #[test]
    fn a_missing_program_is_an_error_result() {
        let out = run_capped(
            Command::new("/nonexistent/petal"),
            Duration::from_secs(1),
            100,
        );
        assert_eq!(out.exit_code, 1);
        assert!(out.stderr.contains("could not start"));
    }
}

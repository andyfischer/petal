//! Helpers shared by the CLI integration tests: a `petal` command that does
//! not inherit the caller's `PETAL_*` settings, and scratch directories.
//!
//! Each test file is its own crate and uses only some of these.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

/// The freshly built `petal` binary for this test run.
pub const PETAL: &str = env!("CARGO_BIN_EXE_petal");

/// Every `PETAL_*` variable the CLI reads that changes what it does: the run
/// policy, module search path, seeds, static-cache checks, package home and
/// network use, debug output, test parallelism and the session. A shell that
/// sets one (`PETAL_OPT=off`) must not change what a test tests.
pub const BEHAVIOUR_VARS: &[&str] = &[
    "PETAL_OPT",
    "PETAL_POLICY",
    "PETAL_PATH",
    "PETAL_SEED",
    "PETAL_STATIC_CHECK",
    "PETAL_STATIC_AUDIT",
    "PETAL_RECORD_TEMPLATES",
    "PETAL_HOME",
    "PETAL_OFFLINE",
    "PETAL_DEBUG",
    "PETAL_OPT_STATS",
    "PETAL_TEST_JOBS",
    // Selects a session: every project read would go through its overlay.
    "PETAL_SESSION",
];

/// `petal` with every [`BEHAVIOUR_VARS`] variable removed from its
/// environment. A test that wants one sets it on the returned command.
pub fn petal() -> Command {
    let mut cmd = Command::new(PETAL);
    for var in BEHAVIOUR_VARS {
        cmd.env_remove(var);
    }
    cmd
}

/// Run `cmd`: (stdout, stderr, exit code, -1 when killed by a signal).
pub fn output(cmd: &mut Command) -> (String, String, i32) {
    let out = cmd.output().expect("failed to run petal");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

/// Run `petal <args>` in `dir`; returns (stdout, stderr, exit code).
pub fn petal_in(dir: &Path, args: &[&str]) -> (String, String, i32) {
    output(petal().args(args).current_dir(dir))
}

/// [`petal_in`] with `PETAL_OFFLINE=1`: nothing is installed on demand.
pub fn petal_in_offline(dir: &Path, args: &[&str]) -> (String, String, i32) {
    output(
        petal()
            .args(args)
            .current_dir(dir)
            .env("PETAL_OFFLINE", "1"),
    )
}

/// An empty scratch directory for `tag`, unique to this test process. Left
/// in place; see [`Tree`] for one removed on drop.
pub fn fresh_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("petal-cli-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A throwaway directory tree at a canonical path, removed on drop.
pub struct Tree {
    pub root: PathBuf,
}

impl Tree {
    pub fn new(tag: &str) -> Tree {
        Tree {
            root: std::fs::canonicalize(fresh_dir(tag)).unwrap(),
        }
    }

    /// Write `content` to `rel`, creating its parent directories.
    pub fn write(&self, rel: &str, content: &str) -> PathBuf {
        let path = self.root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        path
    }

    pub fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.root.join(rel)).unwrap()
    }

    pub fn dir(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

//! `petal session …` and the global `--session <name>` selection: their
//! arguments, and the seam through which the `petal` binary
//! plugs a session in.
//!
//! Sessions are named copy-on-write overlays on a project, kept in
//! `<root>/.petal/sessions.db` (docs/standard-docs/sessions.md). The store is
//! SQLite, which this crate must not link (the runtime and wasm builds
//! would carry it), so — like the package manager in [`super::pm`] — this
//! module only parses; the `petal` binary (`cli/`) runs
//! [`Command::Session`] with `petal-session` and, under `--session` /
//! `PETAL_SESSION`, installs the session as the process's
//! [`crate::source_fs`] layer before any command runs.
//!
//! What core itself needs from an active session is small and lives behind
//! [`ActiveSession`]: the `"session"` object every `--json` output carries,
//! and the session-scoped state `petal run` loads and saves.

use std::process;
use std::sync::{Arc, OnceLock, RwLock};

use crate::session_impact::Level;

use super::{CliArgs, Command};

/// The environment variable that selects a session. The `--session` flag
/// wins over it; there is deliberately no implicit "current session" file.
pub const SESSION_ENV: &str = "PETAL_SESSION";

/// The state key `petal run` uses under a session when `--state` names none.
pub const DEFAULT_STATE: &str = "default";

// ── global selection ─────────────────────────────────────────────

/// The session options [`super::parse_args`] takes off any command line,
/// wherever they appear (as it does `-I`).
#[derive(Debug, Clone, Default)]
pub struct SessionSelect {
    /// `--session <name>`.
    pub flag: Option<String>,
    /// Hidden `--session-view <view>`: `commit` (or `commit:<p>,<p>`) shows
    /// the files a commit of the session would write, over the disk,
    /// instead of the session's own view. The commit gate runs its checks
    /// in a child process under it.
    pub view: Option<String>,
}

static SELECT: OnceLock<SessionSelect> = OnceLock::new();

pub(super) fn set_select(select: SessionSelect) {
    let _ = SELECT.set(select);
}

/// The session options of this process's command line.
pub fn select() -> SessionSelect {
    SELECT.get().cloned().unwrap_or_default()
}

/// The session this process runs in: `--session`, else a non-empty
/// `PETAL_SESSION`, else none.
pub fn selected_session() -> Option<String> {
    select().flag.or_else(|| {
        std::env::var(SESSION_ENV)
            .ok()
            .filter(|s| !s.trim().is_empty())
    })
}

/// Take `--session <name>` / `--session=<name>` and `--session-view <v>`
/// out of `args`.
pub(super) fn extract_select(args: &mut Vec<String>) -> SessionSelect {
    let mut select = SessionSelect::default();
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let value = |flag: &str, i: &mut usize| -> String {
            *i += 1;
            match args.get(*i) {
                Some(v) => v.clone(),
                None => {
                    eprintln!("Expected a session name after {flag}");
                    process::exit(1);
                }
            }
        };
        if arg == "--session" {
            select.flag = Some(value("--session", &mut i));
        } else if let Some(v) = arg.strip_prefix("--session=") {
            select.flag = Some(v.to_string());
        } else if arg == "--session-view" {
            select.view = Some(value("--session-view", &mut i));
        } else {
            out.push(arg.clone());
        }
        i += 1;
    }
    if select.flag.as_deref() == Some("") {
        eprintln!("Expected a session name after --session");
        process::exit(1);
    }
    *args = out;
    select
}

// ── the active session ───────────────────────────────────────────

/// What core asks of the session a command runs in. The `petal` binary
/// implements it over the session store and registers it with
/// [`set_active`]; without one, every command behaves as it always has.
pub trait ActiveSession: Send + Sync {
    /// The `"session"` object of `--json` outputs: at least `name` and
    /// `rev`. Read when the output is printed, so a rewriting command's own
    /// writes are counted.
    fn json(&self) -> serde_json::Value;

    /// The stored state document called `key` (the JSON `--state-storage`
    /// writes), and whether it is frozen. `Ok(None)` when there is none
    /// yet: a first run.
    fn load_state(&self, key: &str) -> Result<Option<(Vec<u8>, bool)>, String>;

    /// Store the state document `key` after a run that finished.
    fn save_state(&self, key: &str, document: &[u8]) -> Result<(), String>;
}

static ACTIVE: RwLock<Option<Arc<dyn ActiveSession>>> = RwLock::new(None);

/// Make `session` the one this process's commands run in.
pub fn set_active(session: Arc<dyn ActiveSession>) {
    *ACTIVE.write().unwrap_or_else(|e| e.into_inner()) = Some(session);
}

/// The session registered with [`set_active`], if any.
pub fn active() -> Option<Arc<dyn ActiveSession>> {
    ACTIVE.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Add `"session": {...}` to a `--json` object when a session is active,
/// so nobody mistakes a session's output for the disk's. Arrays and
/// scalars are left alone, as is an object that already has the key.
pub(super) fn tag_json(value: &mut serde_json::Value) {
    if let Some(session) = active()
        && let Some(obj) = value.as_object_mut()
        && !obj.contains_key("session")
    {
        obj.insert("session".into(), session.json());
    }
}

// ── `petal session …` ────────────────────────────────────────────

/// `petal session state …`: named runtime state kept with the session.
#[derive(Debug, Clone, PartialEq)]
pub enum StateCommand {
    List {
        json: bool,
    },
    Show {
        key: String,
    },
    Save {
        key: String,
        from_file: Option<String>,
    },
    Export {
        key: String,
        to: Option<String>,
    },
    Fork {
        from: String,
        to: String,
        freeze: bool,
    },
    Freeze {
        key: String,
    },
    Unfreeze {
        key: String,
    },
    Rm {
        key: String,
    },
}

/// One `petal session` invocation. The session a subcommand works on is the
/// global selection ([`selected_session`]) unless it names one itself.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionCommand {
    Start {
        name: String,
        from: Option<String>,
        freeze: bool,
        purpose: Option<String>,
        owner: Option<String>,
        json: bool,
    },
    List {
        json: bool,
    },
    /// `show` and `status`: the session, its stale files and conflicts.
    Status {
        name: Option<String>,
        json: bool,
    },
    Cat {
        path: String,
    },
    Ls {
        dir: Option<String>,
        json: bool,
    },
    /// `write <path>`: the content is `--content`, `--from-file`, or stdin.
    Write {
        path: String,
        content: Option<String>,
        from_file: Option<String>,
        reason: Option<String>,
    },
    Edit {
        path: String,
        old: String,
        new: String,
        replace_all: bool,
        reason: Option<String>,
    },
    Rm {
        path: String,
        reason: Option<String>,
    },
    Log {
        json: bool,
    },
    Undo {
        n: usize,
    },
    Rebase {
        json: bool,
    },
    Commit {
        dry_run: bool,
        only: Vec<String>,
        test: bool,
        no_gate: bool,
        json: bool,
    },
    Materialize {
        to: Option<String>,
    },
    Abandon {
        name: Option<String>,
    },
    Gc {
        blob_days: Option<u32>,
        keep_unreferenced: bool,
        json: bool,
    },
    State(StateCommand),
    Diff {
        name: Option<String>,
        level: Option<Level>,
        against: Option<String>,
        dynamic: Option<DynamicDiff>,
        hunks: bool,
        json: bool,
    },
    Interfere {
        a: String,
        b: String,
        level: Option<Level>,
        json: bool,
    },
    Merge {
        sources: Vec<String>,
        into: String,
        level: Option<Level>,
        json: bool,
    },
    /// One Claude Code PreToolUse call, JSON on stdin.
    Hook,
    InstallHook {
        target: HookTarget,
    },
}

/// `session diff --dynamic`: also run both versions and compare them.
#[derive(Debug, Clone, PartialEq)]
pub struct DynamicDiff {
    /// The session state to run from; [`DEFAULT_STATE`], if there is one,
    /// when absent.
    pub state: Option<String>,
    pub runs: u32,
}

/// The settings file `session install-hook` edits.
#[derive(Debug, Clone, PartialEq)]
pub enum HookTarget {
    /// The project's `.claude/settings.json`.
    Project,
    /// `~/.claude/settings.json`.
    User,
    File(String),
}

const USAGE: &str = "petal session <start|list|show|status|cat|ls|write|edit|rm|log|undo|rebase|commit|materialize|abandon|gc|state|diff|interfere|merge|hook|install-hook> ...";

fn usage_exit(problem: &str) -> ! {
    eprintln!("{problem}");
    eprintln!("Usage: {USAGE}");
    eprintln!("See `petal help session`.");
    process::exit(1);
}

/// Flags and positionals of one subcommand, checked against what it takes.
struct Parsed {
    positional: Vec<String>,
    flags: Vec<(String, String)>,
    switches: Vec<String>,
}

impl Parsed {
    fn new(args: &[String], value_flags: &[&str], switch_flags: &[&str]) -> Parsed {
        let mut p = Parsed {
            positional: Vec::new(),
            flags: Vec::new(),
            switches: Vec::new(),
        };
        let mut i = 0;
        while i < args.len() {
            let arg = args[i].as_str();
            if let Some((flag, v)) = arg.split_once('=').filter(|(f, _)| value_flags.contains(f)) {
                p.flags.push((flag.to_string(), v.to_string()));
            } else if value_flags.contains(&arg) {
                i += 1;
                let Some(v) = args.get(i) else {
                    usage_exit(&format!("Expected a value after {arg}"));
                };
                p.flags.push((arg.to_string(), v.clone()));
            } else if switch_flags.contains(&arg) {
                p.switches.push(arg.to_string());
            } else if arg.starts_with("--") || (arg.starts_with('-') && arg != "-") {
                usage_exit(&format!("Unknown option '{arg}'"));
            } else {
                p.positional.push(arg.to_string());
            }
            i += 1;
        }
        p
    }

    fn flag(&self, name: &str) -> Option<String> {
        self.flags
            .iter()
            .rev()
            .find(|(f, _)| f == name)
            .map(|(_, v)| v.clone())
    }

    fn flags_all(&self, name: &str) -> Vec<String> {
        self.flags
            .iter()
            .filter(|(f, _)| f == name)
            .flat_map(|(_, v)| v.split(',').map(str::to_string).collect::<Vec<_>>())
            .filter(|s| !s.is_empty())
            .collect()
    }

    fn switch(&self, name: &str) -> bool {
        self.switches.iter().any(|s| s == name)
    }

    fn level(&self) -> Option<Level> {
        self.flag("--level").map(|v| {
            Level::parse(&v).unwrap_or_else(|| {
                let levels = Level::ALL.map(Level::as_str).join(", ");
                usage_exit(&format!("unknown --level '{v}': expected one of {levels}"))
            })
        })
    }

    fn at_most(&self, n: usize) {
        if self.positional.len() > n {
            usage_exit(&format!("Unexpected argument '{}'", self.positional[n]));
        }
    }

    fn one(&self, what: &str) -> String {
        self.at_most(1);
        match self.positional.first() {
            Some(p) => p.clone(),
            None => usage_exit(&format!("Expected {what}")),
        }
    }
}

/// Parse `petal session <args>`.
pub(super) fn parse(args: &[String]) -> CliArgs {
    let Some(word) = args.first() else {
        usage_exit("Expected a session subcommand");
    };
    CliArgs::without_source(Command::Session(parse_command(word, &args[1..])))
}

fn parse_command(word: &str, rest: &[String]) -> SessionCommand {
    const JSON: &[&str] = &["--json"];
    match word {
        "start" => {
            let p = Parsed::new(
                rest,
                &["--from", "--purpose", "--owner"],
                &["--freeze", "--json"],
            );
            SessionCommand::Start {
                name: p.one("the new session's name"),
                from: p.flag("--from"),
                freeze: p.switch("--freeze"),
                purpose: p.flag("--purpose"),
                owner: p.flag("--owner"),
                json: p.switch("--json"),
            }
        }
        "list" => {
            let p = Parsed::new(rest, &[], JSON);
            p.at_most(0);
            SessionCommand::List {
                json: p.switch("--json"),
            }
        }
        "show" | "status" => {
            let p = Parsed::new(rest, &[], JSON);
            p.at_most(1);
            SessionCommand::Status {
                name: p.positional.first().cloned(),
                json: p.switch("--json"),
            }
        }
        "cat" => {
            let p = Parsed::new(rest, &[], &[]);
            SessionCommand::Cat {
                path: p.one("a file path"),
            }
        }
        "ls" => {
            let p = Parsed::new(rest, &[], JSON);
            p.at_most(1);
            SessionCommand::Ls {
                dir: p.positional.first().cloned(),
                json: p.switch("--json"),
            }
        }
        "write" => {
            let p = Parsed::new(rest, &["--content", "--from-file", "--reason"], &[]);
            SessionCommand::Write {
                path: p.one("a file path"),
                content: p.flag("--content"),
                from_file: p.flag("--from-file"),
                reason: p.flag("--reason"),
            }
        }
        "edit" => {
            let p = Parsed::new(rest, &["--old", "--new", "--reason"], &["--replace-all"]);
            let path = p.one("a file path");
            let (Some(old), Some(new)) = (p.flag("--old"), p.flag("--new")) else {
                usage_exit("session edit needs --old <text> and --new <text>");
            };
            SessionCommand::Edit {
                path,
                old,
                new,
                replace_all: p.switch("--replace-all"),
                reason: p.flag("--reason"),
            }
        }
        "rm" => {
            let p = Parsed::new(rest, &["--reason"], &[]);
            SessionCommand::Rm {
                path: p.one("a file path"),
                reason: p.flag("--reason"),
            }
        }
        "log" => {
            let p = Parsed::new(rest, &[], JSON);
            p.at_most(0);
            SessionCommand::Log {
                json: p.switch("--json"),
            }
        }
        "undo" => {
            let p = Parsed::new(rest, &[], &[]);
            p.at_most(1);
            SessionCommand::Undo {
                n: p.positional
                    .first()
                    .map_or(1, |n| positive(n, "session undo")),
            }
        }
        "rebase" => {
            let p = Parsed::new(rest, &[], JSON);
            p.at_most(0);
            SessionCommand::Rebase {
                json: p.switch("--json"),
            }
        }
        "commit" => {
            let p = Parsed::new(
                rest,
                &["--only"],
                &["--dry-run", "--test", "--no-gate", "--json"],
            );
            // Paths may also follow `--only` as positionals.
            let mut only = p.flags_all("--only");
            if !only.is_empty() {
                only.extend(p.positional.iter().cloned());
            } else {
                p.at_most(0);
            }
            SessionCommand::Commit {
                dry_run: p.switch("--dry-run"),
                only,
                test: p.switch("--test"),
                no_gate: p.switch("--no-gate"),
                json: p.switch("--json"),
            }
        }
        "materialize" => {
            let p = Parsed::new(rest, &["--to"], &[]);
            p.at_most(0);
            SessionCommand::Materialize { to: p.flag("--to") }
        }
        "abandon" => {
            let p = Parsed::new(rest, &[], &[]);
            p.at_most(1);
            SessionCommand::Abandon {
                name: p.positional.first().cloned(),
            }
        }
        "gc" => {
            let p = Parsed::new(rest, &["--blob-days"], &["--keep-unreferenced", "--json"]);
            p.at_most(0);
            let blob_days = p.flag("--blob-days").map(|d| {
                d.parse::<u32>()
                    .unwrap_or_else(|_| usage_exit(&format!("Invalid --blob-days '{d}'")))
            });
            SessionCommand::Gc {
                blob_days,
                keep_unreferenced: p.switch("--keep-unreferenced"),
                json: p.switch("--json"),
            }
        }
        "state" => SessionCommand::State(parse_state(rest)),
        "diff" => {
            let p = Parsed::new(
                rest,
                &["--level", "--against", "--state", "--runs"],
                &["--json", "--dynamic", "--hunks"],
            );
            p.at_most(1);
            let (state, runs) = (p.flag("--state"), p.flag("--runs"));
            let dynamic = p.switch("--dynamic");
            if !dynamic && (state.is_some() || runs.is_some()) {
                usage_exit("--state and --runs go with --dynamic");
            }
            SessionCommand::Diff {
                name: p.positional.first().cloned(),
                level: p.level(),
                against: p.flag("--against"),
                dynamic: dynamic.then(|| DynamicDiff {
                    state,
                    runs: runs.map_or(1, |n| positive(&n, "--runs")),
                }),
                hunks: p.switch("--hunks"),
                json: p.switch("--json"),
            }
        }
        "interfere" => {
            let p = Parsed::new(rest, &["--level"], JSON);
            let [a, b] = p.positional.as_slice() else {
                usage_exit("usage: petal session interfere <a> <b> [--level <level>] [--json]");
            };
            SessionCommand::Interfere {
                a: a.clone(),
                b: b.clone(),
                level: p.level(),
                json: p.switch("--json"),
            }
        }
        "merge" => {
            let p = Parsed::new(rest, &["--into", "--level"], JSON);
            let Some(into) = p.flag("--into") else {
                usage_exit(
                    "usage: petal session merge <a> <b> [<more>...] --into <new session> [--json]",
                );
            };
            if p.positional.len() < 2 {
                usage_exit("session merge takes at least two sessions to merge");
            }
            SessionCommand::Merge {
                into,
                level: p.level(),
                json: p.switch("--json"),
                sources: p.positional,
            }
        }
        "hook" => {
            if let Some(extra) = rest.first() {
                usage_exit(&format!(
                    "session hook takes no arguments (got '{extra}'); it reads a Claude Code \
                     PreToolUse payload on stdin"
                ));
            }
            SessionCommand::Hook
        }
        "install-hook" => {
            let p = Parsed::new(rest, &["--settings"], &["--project", "--user"]);
            p.at_most(0);
            let target = match (
                p.flag("--settings"),
                p.switch("--project"),
                p.switch("--user"),
            ) {
                (None, _, false) => HookTarget::Project,
                (None, false, true) => HookTarget::User,
                (Some(file), false, false) => HookTarget::File(file),
                _ => usage_exit("give one of --project, --user or --settings"),
            };
            SessionCommand::InstallHook { target }
        }
        other => usage_exit(&format!("'{other}' is not a session subcommand")),
    }
}

fn positive<T: std::str::FromStr + PartialOrd + Default>(text: &str, what: &str) -> T {
    text.parse::<T>()
        .ok()
        .filter(|n| *n > T::default())
        .unwrap_or_else(|| usage_exit(&format!("{what} takes a positive number, not '{text}'")))
}

fn parse_state(args: &[String]) -> StateCommand {
    let Some(word) = args.first() else {
        usage_exit(
            "Expected a state subcommand: list, show, save, export, fork, freeze, unfreeze or rm",
        );
    };
    let rest = &args[1..];
    match word.as_str() {
        "list" => {
            let p = Parsed::new(rest, &[], &["--json"]);
            p.at_most(0);
            StateCommand::List {
                json: p.switch("--json"),
            }
        }
        "show" => StateCommand::Show {
            key: Parsed::new(rest, &[], &[]).one("a state name"),
        },
        "save" => {
            let p = Parsed::new(rest, &["--from-file"], &[]);
            StateCommand::Save {
                key: p.one("a state name"),
                from_file: p.flag("--from-file"),
            }
        }
        "export" => {
            let p = Parsed::new(rest, &["--to"], &[]);
            StateCommand::Export {
                key: p.one("a state name"),
                to: p.flag("--to"),
            }
        }
        "fork" | "snapshot" => {
            let p = Parsed::new(rest, &[], &["--freeze"]);
            if p.positional.len() != 2 {
                usage_exit("session state fork takes <from> <to>");
            }
            StateCommand::Fork {
                from: p.positional[0].clone(),
                to: p.positional[1].clone(),
                freeze: p.switch("--freeze") || word == "snapshot",
            }
        }
        "freeze" => StateCommand::Freeze {
            key: Parsed::new(rest, &[], &[]).one("a state name"),
        },
        "unfreeze" => StateCommand::Unfreeze {
            key: Parsed::new(rest, &[], &[]).one("a state name"),
        },
        "rm" => StateCommand::Rm {
            key: Parsed::new(rest, &[], &[]).one("a state name"),
        },
        other => usage_exit(&format!("'{other}' is not a session state subcommand")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_session_flag_comes_off_any_command_line() {
        let mut args = strings(&["run", "--session", "a", "x.ptl", "--session-view", "commit"]);
        let select = extract_select(&mut args);
        assert_eq!(args, strings(&["run", "x.ptl"]));
        assert_eq!(select.flag.as_deref(), Some("a"));
        assert_eq!(select.view.as_deref(), Some("commit"));
        let mut args = strings(&["lint", "--session=b"]);
        assert_eq!(extract_select(&mut args).flag.as_deref(), Some("b"));
        assert_eq!(args, strings(&["lint"]));
    }

    #[test]
    fn subcommands_parse() {
        let cmd = parse_command(
            "start",
            &strings(&["s2", "--from", "s1", "--freeze", "--purpose", "try"]),
        );
        assert_eq!(
            cmd,
            SessionCommand::Start {
                name: "s2".into(),
                from: Some("s1".into()),
                freeze: true,
                purpose: Some("try".into()),
                owner: None,
                json: false,
            }
        );
        let cmd = parse_command(
            "commit",
            &strings(&["--only", "a.ptl,b.ptl", "c.ptl", "--test"]),
        );
        let SessionCommand::Commit { only, test, .. } = cmd else {
            panic!()
        };
        assert_eq!(only, strings(&["a.ptl", "b.ptl", "c.ptl"]));
        assert!(test);
        assert_eq!(
            parse_command("state", &strings(&["fork", "a", "b", "--freeze"])),
            SessionCommand::State(StateCommand::Fork {
                from: "a".into(),
                to: "b".into(),
                freeze: true
            })
        );
        assert_eq!(
            parse_command("diff", &strings(&["--level", "ir"])),
            SessionCommand::Diff {
                name: None,
                level: Some(Level::Ir),
                against: None,
                dynamic: None,
                hunks: false,
                json: false,
            }
        );
    }
}

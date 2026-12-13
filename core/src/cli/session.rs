//! `petal session …` and the global `--session <name>` selection: their
//! arguments, help page, and the seam through which the `petal` binary
//! plugs a session in.
//!
//! Sessions are named copy-on-write overlays on a project, kept in
//! `<root>/.petal/sessions.db` (docs/proposals/sessions.html). The store is
//! SQLite, which this crate must not link (the runtime and wasm builds
//! would carry it), so — like the package manager in [`super::pm`] — this
//! module only parses and documents; the `petal` binary (`cli/`) runs
//! [`Command::Session`] with `petal-session` and, under `--session` /
//! `PETAL_SESSION`, installs the session as the process's
//! [`crate::source_fs`] layer before any command runs.
//!
//! What core itself needs from an active session is small and lives behind
//! [`ActiveSession`]: the `"session"` object every `--json` output carries,
//! and the session-scoped state `petal run` loads and saves.

use std::process;
use std::sync::{Arc, OnceLock, RwLock};

use super::{CliArgs, Command, SourceInput};

/// The environment variable that selects a session. The `--session` flag
/// wins over it; there is deliberately no implicit "current session" file.
/// (`petal_session::SESSION_ENV` is the same name; core cannot depend on
/// that crate.)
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
    /// Subcommands other parts of the feature fill in (`diff`, `interfere`,
    /// `merge`, `hook`, `install-hook`): the word and the arguments after
    /// it, unparsed, so each parses its own in the binary's
    /// `session/<word>.rs`.
    Other {
        word: String,
        args: Vec<String>,
    },
}

const USAGE: &str = "petal session <start|list|show|status|cat|ls|write|edit|rm|log|undo|rebase|commit|materialize|abandon|gc|state|diff|interfere|merge|hook|install-hook> ...";

fn usage_exit(problem: &str) -> ! {
    eprintln!("{problem}");
    eprintln!("Usage: {USAGE}");
    eprintln!("See 'petal help session'.");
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

fn wrap(command: SessionCommand) -> CliArgs {
    CliArgs {
        command: Command::Session(command),
        source: SourceInput::Inline(String::new()),
        include_dirs: Vec::new(),
    }
}

/// Parse `petal session <args>`.
pub(super) fn parse(args: &[String]) -> CliArgs {
    let Some(word) = args.first() else {
        usage_exit("Expected a session subcommand");
    };
    let rest = &args[1..];
    wrap(parse_command(word, rest))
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
            let n = match p.positional.first() {
                None => 1,
                Some(n) => n
                    .parse::<usize>()
                    .ok()
                    .filter(|n| *n > 0)
                    .unwrap_or_else(|| usage_exit(&format!("Invalid edit count '{n}'"))),
            };
            SessionCommand::Undo { n }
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
        "diff" | "interfere" | "merge" | "hook" | "install-hook" => SessionCommand::Other {
            word: word.to_string(),
            args: rest.to_vec(),
        },
        other => usage_exit(&format!("'{other}' is not a session subcommand")),
    }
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

// ── help page ────────────────────────────────────────────────────

pub(super) const SESSION: &str = "\
NAME
       petal-session - Explore changes in a named overlay instead of the working tree

SYNOPSIS
       petal session start <name> [--from <session>] [--freeze] [--purpose <text>] [--owner <text>]
       petal session list [--json]
       petal session show|status [<name>] [--json]
       petal session cat <path>
       petal session ls [<dir>] [--json]
       petal session write <path> [--content <text> | --from-file <file>] [--reason <text>]
       petal session edit <path> --old <text> --new <text> [--replace-all] [--reason <text>]
       petal session rm <path> [--reason <text>]
       petal session log [--json]
       petal session undo [<n>]
       petal session rebase [--json]
       petal session commit [--dry-run] [--only <path>...] [--test] [--no-gate] [--json]
       petal session materialize [--to <dir>]
       petal session abandon [<name>]
       petal session gc [--blob-days <n>] [--keep-unreferenced] [--json]
       petal session state list|show|save|export|fork|freeze|unfreeze|rm ...
       petal session diff [<name>] [--level <level>] [--against <session>] [--dynamic [--state <name>] [--runs <n>]] [--hunks] [--json]
       petal session interfere <a> <b> [--level <level>] [--json]
       petal session merge <a> <b> [<more>...] --into <new> [--level <level>] [--json]
       petal session hook                  (a Claude Code PreToolUse hook; JSON on stdin)
       petal session install-hook [--project | --user | --settings <file>]

DESCRIPTION
       A session is a named, copy-on-write overlay on the project (the
       nearest directory above the working directory with a session store,
       .petal/sessions.db, or else a petal.toml), stored in
       <root>/.petal/sessions.db. Every petal command
       run in a session reads the project through it: the session's edits
       first, the disk for files it has not touched. Nothing reaches the
       working tree until the session is committed, so several agents can
       explore at once, each in its own session.

       A process picks its session with --session <name> on any command, or
       PETAL_SESSION=<name> in the environment; the flag wins. There is no
       implicit current session. Under a session every command prints one
       line on stderr ('session: <name> @ rev N, K files overlaid') and its
       --json output carries a \"session\" object. Commands that rewrite files
       (fmt, lint --fix, migrate, refactor, suggest --apply, propose-edit
       --apply) write into the session, not the disk. A program's own file
       reads see the session too.

       start <name>
              Create a session and print 'export PETAL_SESSION=<name>'.
              --from forks another session: its edits, snapshot and state.
              --freeze snapshots the project, so files the session has not
              touched read from the snapshot instead of the live disk.
              Without it the session sees later disk changes to untouched
              files, and records each file's disk hash when it first
              touches it.

       show, status
              The session, its rev, and each overlaid file: clean, already
              applied, stale (the disk moved since the session first
              touched it) or conflict (stale, and the three-way merge
              fails).

       cat, ls
              Read a file or list a directory through the session.

       write, edit, rm
              Change the session. write reads the content from --content,
              --from-file or stdin. edit replaces --old with --new, which
              must occur exactly once unless --replace-all, like an agent's
              Edit tool. Any file under the project root can be held;
              Petal tooling only analyses the ones it reads.

       log, undo [<n>]
              The edit history; undo reverts the last <n> edits (default 1).

       rebase
              Three-way merge each stale file onto the current disk; lists
              the files that conflict, which stay as they were.

       commit
              Write the session to disk, all or nothing: every overlaid file
              is checked against the disk, stale ones are merged, and if any
              conflicts nothing is written. A gate first compiles and lints
              the changed .ptl files as they would be written (--test also
              runs 'petal test' on the project; --no-gate skips it).
              --only commits just the listed paths. --dry-run reports the
              plan and writes nothing. Petal never calls git: the paths
              written are printed so the agent can stage exactly those.

       materialize
              Write the session's whole view to a directory (a fresh temp
              directory without --to), for tools that read only the disk.

       abandon, gc
              abandon closes a session. gc deletes the stored file contents
              of committed and abandoned sessions older than the retention
              period (14 days, or [sessions] gc_blob_days in petal.toml;
              --blob-days overrides it) and contents nothing refers to. The
              edit log and the last impact report are kept.

IMPACT
       diff [<name>]
              What the session's edits can change: a one-paragraph summary,
              then per file the hunks (with --hunks), the values and
              declarations changed, whether the IR changed, the footprint
              (what the session writes) and reach (what that can affect),
              what is guaranteed unchanged, state slots and emit sites
              reached, natives newly called, and caveats where the analysis
              is not exact. The base is the disk, or the snapshot of a
              frozen session; --against compares with another session's
              view instead (a fork with its parent: only the edits made
              since). --level stops early: text, syntax, ir, flow, state,
              visible, effects (default). --dynamic also runs both versions
              from the session's state (--state <name>, default \"default\")
              and diffs what each call site emits. --json prints the report
              (docs/schemas/session-impact.schema.json). The report is
              stored with the session, and gc keeps it.

       interfere <a> <b>
              Whether two sessions can be combined: independent (neither
              writes what the other's changes reach), textual only
              (neighbouring text, separate meaning), interacting (one
              writes what the other reaches) or conflicting (both set one
              declaration or literal, differently), with the evidence. It
              is advice for whoever merges, not a gate, and exits 0
              whatever the verdict.

       merge <a> <b> [<more>...] --into <new>
              Combine sessions into a new session, never the disk: each
              source's edits are three-way merged, in order, onto what the
              new session has so far (starting from the disk, so stale
              sources are rebased too). A .ptl file is merged declaration
              by declaration first, then line by line. A file that does not
              merge keeps the earlier version, is reported, and is stored
              with the new session (attachment merge/conflicts); the exit
              status is then 1. The interference verdicts and the new
              session's diff summary follow. Review, test and commit the
              new session like any other. Commit and rebase use the same
              declaration-level merge for stale .ptl files.

STATE
       A session keeps runtime state of its own, so a run in one session
       never writes another's (or the project's) state. Under a session,
       'petal run' loads the session's state before the run and saves it
       after a run that finished: --state <name> picks a named state
       (default \"default\"), --no-state runs from the initial values and
       saves nothing. A frozen state is loaded but never written back, so
       every run replays from the same state. No code change is needed to
       use a session for state alone.

       state list | show <name> | rm <name>
       state save <name> [--from-file <file>]   (stdin without the flag)
       state export <name> [--to <file>]        (stdout without --to)
       state fork <from> <to> [--freeze]
       state freeze <name> | unfreeze <name>

       The stored form is the JSON document --state-storage writes, so a
       state moves between a file and a session with save and export.

AGENTS
       An agent's own Read, Edit and Write tools go to the disk, around the
       session. 'petal session install-hook' adds a Claude Code PreToolUse
       hook (matcher Read|Edit|Write|MultiEdit|NotebookEdit|Bash, command
       'petal session hook || true') to the project's .claude/settings.json
       (--user: ~/.claude/settings.json; --settings: any file). Installing
       twice changes nothing.

       When PETAL_SESSION is set in Claude Code's environment and the
       project has a session store, the hook runs each Read, Edit, Write and
       MultiEdit of a project file through the session and denies the tool
       call with the result as the reason: the session's text for Read
       (allowed as is when it matches the disk), success or the edit error
       otherwise. NotebookEdit is denied. Files outside the project, and
       under .git/, .petal/ or .claude/, are left alone. Bash is not
       redirected: a command that plainly writes a project file (sed -i,
       > file, tee, cp, mv, rm, touch) gets a warning, nothing more.

       Claude Code checks an Edit's old text against the disk before the
       hook runs, so text that exists only in the session is edited with
       'petal session edit' (or the file rewritten with Write).

SEE ALSO
       docs/proposals/sessions.html, petal help run
";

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
            SessionCommand::Other {
                word: "diff".into(),
                args: strings(&["--level", "ir"])
            }
        );
    }
}

//! Sessions in the `petal` binary: installing the selected session as the
//! process's file layer, and running `petal session …`.
//!
//! The arguments and help page are core's (`petal::cli::session`); the
//! store is `petal-session`. This module joins the two, the way `pm.rs`
//! joins the package-manager commands to `petal-pkgman`.
//!
//! - [`install_selected`]: under `--session` / `PETAL_SESSION`, before any
//!   command runs, make a [`SessionFs`] the process-default `SourceFs` and
//!   register the session with core (state, `--json` tagging).
//! - [`handle`]: the subcommands. Each works on the session the global
//!   selection names, unless it takes a name of its own.

mod commit;
mod diff;
mod files;
mod fs;
mod hook;
mod interfere;
mod manage;
mod merge;
mod report;
mod state;

use std::io::Read;
use std::path::PathBuf;
use std::process;
use std::sync::{Arc, Mutex};

use petal::cli::session::{self as cli_session, SessionCommand};
use petal::source_fs;
use petal_session::{SessionInfo, SessionStore, StartOptions};

pub use fs::SessionFs;

pub(crate) fn die(message: &str) -> ! {
    eprintln!("Error: {message}");
    process::exit(1);
}

pub(crate) fn print_json(value: &serde_json::Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_default()
    );
}

fn here() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn ok_or_die<T>(result: petal_session::Result<T>) -> T {
    result.unwrap_or_else(|e| die(&e.to_string()))
}

/// The bytes of `from_file`, or of stdin without one.
fn read_content(from_file: Option<&str>) -> Vec<u8> {
    if let Some(file) = from_file {
        return std::fs::read(file).unwrap_or_else(|e| die(&format!("cannot read {file}: {e}")));
    }
    let mut bytes = Vec::new();
    std::io::stdin()
        .read_to_end(&mut bytes)
        .unwrap_or_else(|e| die(&format!("cannot read stdin: {e}")));
    bytes
}

/// The store, with the `.ptl` declaration-level merge installed for every
/// commit, rebase and status it makes ([`merge::ptl_merge_hook`]).
fn open_store() -> SessionStore {
    let mut store = SessionStore::open_from(here())
        .unwrap_or_else(|e| die(&format!("cannot open the session store: {e}")));
    store.set_merge_hook(merge::ptl_merge_hook());
    store
}

/// `session: speed-tune @ rev 14, 3 files overlaid` — what a command under a
/// session prints first, and `SessionFs::describe`.
pub(crate) fn describe(info: &SessionInfo) -> String {
    let files = if info.files_touched == 1 {
        "file"
    } else {
        "files"
    };
    let mut line = format!(
        "session: {} @ rev {}, {} {files} overlaid",
        info.name, info.rev, info.files_touched
    );
    if info.frozen {
        line.push_str(", frozen");
    }
    if info.status != petal_session::SessionStatus::Open {
        line.push_str(&format!(" ({})", info.status.as_str()));
    }
    line
}

/// Look `name` up, or end the command saying how to create it.
fn existing(store: &SessionStore, name: &str) -> SessionInfo {
    match store.get(name) {
        Ok(info) => info,
        Err(petal_session::SessionError::NoSuchSession(_)) => die(&format!(
            "no session named `{name}` in {} (selected by {}); start one with 'petal session \
             start {name}', or see 'petal session list'",
            store.root().display(),
            if cli_session::select().flag.is_some() {
                "--session"
            } else {
                cli_session::SESSION_ENV
            }
        )),
        Err(e) => die(&e.to_string()),
    }
}

/// Under `--session` / `PETAL_SESSION`: put the session under every file
/// read and write this process makes. Call once, before any `Env` exists.
pub fn install_selected() {
    let Some(name) = cli_session::selected_session() else {
        return;
    };
    let store = open_store();
    let info = existing(&store, &name);
    if let Some(view) = cli_session::select().view {
        // The commit gate's child: the files the commit would write, over
        // the disk, and nothing else of the session.
        let layer = commit::commit_view(&store, &name, &view);
        eprintln!("{} (commit preview)", describe(&info));
        source_fs::set_process_default(layer);
        return;
    }
    let store = Arc::new(Mutex::new(store));
    source_fs::set_process_default(Arc::new(SessionFs::new(store.clone(), &name)));
    cli_session::set_active(Arc::new(state::SessionState {
        store,
        name: name.clone(),
    }));
    eprintln!("{}", describe(&info));
}

/// What every subcommand works with.
pub(crate) struct Ctx {
    pub store: SessionStore,
}

impl Ctx {
    /// The selected session, which must exist.
    pub fn session(&self) -> String {
        let Some(name) = cli_session::selected_session() else {
            die(&format!(
                "no session selected: pass --session <name> or set {}=<name> (see 'petal \
                 session list')",
                cli_session::SESSION_ENV
            ));
        };
        existing(&self.store, &name);
        name
    }

    /// `name` if given, else the selected session.
    fn session_or(&self, name: &Option<String>) -> String {
        match name {
            Some(n) => {
                existing(&self.store, n);
                n.clone()
            }
            None => self.session(),
        }
    }
}

/// Run `petal session …`.
pub fn handle(command: &SessionCommand) {
    // The hook runs on every agent tool call, in any directory: it must not
    // open (and so create) a store where there is none.
    match command {
        SessionCommand::Hook => return hook::handle(),
        SessionCommand::InstallHook { target } => return hook::install(target),
        _ => {}
    }
    let ctx = Ctx {
        store: open_store(),
    };
    let store = &ctx.store;
    match command {
        SessionCommand::Start {
            name,
            from,
            freeze,
            purpose,
            owner,
            json,
        } => {
            let opts = StartOptions {
                purpose: purpose.clone(),
                owner: owner.clone(),
                from: from.clone(),
                freeze: *freeze,
                git_head: None,
            };
            manage::start(store, name, &opts, *json);
        }
        SessionCommand::List { json } => manage::list(store, *json),
        SessionCommand::Status { name, json } => {
            manage::status(store, &ctx.session_or(name), *json)
        }
        SessionCommand::Materialize { to } => {
            manage::materialize(store, &ctx.session(), to.as_deref())
        }
        SessionCommand::Abandon { name } => manage::abandon(store, &ctx.session_or(name)),
        SessionCommand::Gc {
            blob_days,
            keep_unreferenced,
            json,
        } => manage::gc(store, *blob_days, *keep_unreferenced, *json),

        SessionCommand::Cat { path } => files::cat(store, &ctx.session(), path),
        SessionCommand::Ls { dir, json } => {
            files::ls(store, &ctx.session(), dir.as_deref().unwrap_or("."), *json)
        }
        SessionCommand::Write {
            path,
            content,
            from_file,
            reason,
        } => files::write(
            store,
            &ctx.session(),
            path,
            content.as_deref(),
            from_file.as_deref(),
            reason.as_deref(),
        ),
        SessionCommand::Edit {
            path,
            old,
            new,
            replace_all,
            reason,
        } => files::edit(
            store,
            &ctx.session(),
            path,
            (old, new),
            *replace_all,
            reason.as_deref(),
        ),
        SessionCommand::Rm { path, reason } => {
            files::rm(store, &ctx.session(), path, reason.as_deref())
        }
        SessionCommand::Log { json } => files::log(store, &ctx.session(), *json),
        SessionCommand::Undo { n } => files::undo(store, &ctx.session(), *n),
        SessionCommand::Rebase { json } => files::rebase(store, &ctx.session(), *json),

        SessionCommand::Commit {
            dry_run,
            only,
            test,
            no_gate,
            json,
        } => commit::handle(&ctx, *dry_run, only, *test, *no_gate, *json),
        SessionCommand::State(command) => state::handle(&ctx, command),
        SessionCommand::Diff {
            name,
            level,
            against,
            dynamic,
            hunks,
            json,
        } => {
            let name = ctx.session_or(name);
            let req = diff::DiffRequest {
                level: *level,
                against: against.clone(),
                dynamic: dynamic
                    .as_ref()
                    .map(|d| diff::dynamic_opts(store, &name, d)),
            };
            diff::handle(store, &name, &req, *hunks, *json);
        }
        SessionCommand::Interfere { a, b, level, json } => {
            interfere::handle(store, a, b, *level, *json)
        }
        SessionCommand::Merge {
            sources,
            into,
            level,
            json,
        } => merge::handle(store, sources, into, *level, *json),
        SessionCommand::Hook | SessionCommand::InstallHook { .. } => {
            unreachable!("run before the store is opened")
        }
    }
}

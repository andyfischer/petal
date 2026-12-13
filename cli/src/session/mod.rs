//! Sessions in the `petal` binary: installing the selected session as the
//! process's file layer, and running `petal session …`.
//!
//! The arguments and help page are core's (`petal::cli::session`); the
//! store is `petal-session`. This module joins the two, the way `pm.rs`
//! joins the package-manager commands to `petal-pkgman`.
//!
//! - [`install_selected`]: under `--session` / `PETAL_SESSION`, before any
//!   command runs, make a [`fs::SessionFs`] the process-default `SourceFs`
//!   and register the session with core (state, `--json` tagging), then
//!   print the one-line banner on stderr.
//! - [`handle`]: the subcommands. Each one works on the session the global
//!   selection names, except `start`, `list`, `gc` and the ones that take a
//!   name of their own.
//!
//! Subcommands other parts of the feature implement have a file each:
//! [`diff`] (the impact report), [`interfere`], [`merge`] and [`hook`] (the
//! Claude Code redirect hook and `install-hook`, which run before the store
//! is opened).

mod commit;
mod diff;
mod fs;
mod hook;
mod interfere;
mod merge;
mod state;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::{Arc, Mutex};

use petal::cli::session::{self as cli_session, SessionCommand};
use petal::source_fs;
use petal_session::{EditReason, GcPolicy, SessionInfo, SessionStore, StartOptions};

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

/// `path` (relative to the working directory) as the store takes it.
fn arg_path(path: &str) -> PathBuf {
    fs::absolute(Path::new(path))
}

fn ok_or_die<T>(result: petal_session::Result<T>) -> T {
    result.unwrap_or_else(|e| die(&e.to_string()))
}

fn info_json(info: &SessionInfo) -> serde_json::Value {
    serde_json::json!({
        "name": info.name,
        "status": info.status.as_str(),
        "rev": info.rev,
        "parent": info.parent,
        "frozen": info.frozen,
        "purpose": info.purpose,
        "owner": info.owner,
        "git_head": info.git_head,
        "files_touched": info.files_touched,
        "created_at": info.created_at,
        "updated_at": info.updated_at,
        "ended_at": info.ended_at,
    })
}

/// Run `petal session …`.
pub fn handle(command: &SessionCommand) {
    // The hook runs on every agent tool call, in any directory: it must not
    // open (and so create) a store where there is none.
    if let SessionCommand::Other { word, args } = command {
        match word.as_str() {
            "hook" => return hook::handle(args),
            "install-hook" => return hook::install(args),
            _ => {}
        }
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
            let info = ok_or_die(store.start(
                name,
                &StartOptions {
                    purpose: purpose.clone(),
                    owner: owner.clone(),
                    from: from.clone(),
                    freeze: *freeze,
                    git_head: None,
                },
            ));
            if *json {
                let mut obj = info_json(&info);
                obj["root"] = store.root().display().to_string().into();
                obj["export"] = format!("export {}={name}", cli_session::SESSION_ENV).into();
                print_json(&obj);
            } else {
                eprintln!(
                    "started session `{name}` in {}{}{}",
                    store.root().display(),
                    from.as_ref()
                        .map(|f| format!(", forked from `{f}`"))
                        .unwrap_or_default(),
                    if info.frozen { ", frozen" } else { "" },
                );
                println!("export {}={name}", cli_session::SESSION_ENV);
            }
        }
        SessionCommand::List { json } => {
            let sessions = ok_or_die(store.list());
            if *json {
                let rows: Vec<_> = sessions.iter().map(info_json).collect();
                print_json(
                    &serde_json::json!({ "root": store.root().display().to_string(), "sessions": rows }),
                );
                return;
            }
            if sessions.is_empty() {
                println!("no sessions in {}", store.root().display());
            }
            for s in &sessions {
                let mut extra = Vec::new();
                if s.frozen {
                    extra.push("frozen".to_string());
                }
                if let Some(p) = &s.parent {
                    extra.push(format!("from {p}"));
                }
                if let Some(p) = &s.purpose {
                    extra.push(format!("\"{p}\""));
                }
                println!(
                    "{:<20} {:<10} rev {:<5} {:>3} files  {}",
                    s.name,
                    s.status.as_str(),
                    s.rev,
                    s.files_touched,
                    extra.join("  ")
                );
            }
        }
        SessionCommand::Status { name, json } => status(&ctx, &ctx.session_or(name), *json),
        SessionCommand::Cat { path } => {
            let name = ctx.session();
            match ok_or_die(store.read(&name, arg_path(path))) {
                Some(bytes) => {
                    use std::io::Write;
                    let _ = std::io::stdout().write_all(&bytes);
                }
                None => die(&format!("{path} does not exist in session `{name}`")),
            }
        }
        SessionCommand::Ls { dir, json } => {
            let name = ctx.session();
            let dir = dir.clone().unwrap_or_else(|| ".".into());
            let entries = ok_or_die(store.list_dir(&name, arg_path(&dir)));
            let entries: Vec<_> = entries
                .into_iter()
                .filter(|e| e.name != petal_session::PETAL_DIR)
                .collect();
            if *json {
                let rows: Vec<_> = entries
                    .iter()
                    .map(|e| serde_json::json!({ "name": e.name, "is_dir": e.is_dir }))
                    .collect();
                print_json(&serde_json::json!({ "session": name, "dir": dir, "entries": rows }));
            } else {
                for e in entries {
                    println!("{}{}", e.name, if e.is_dir { "/" } else { "" });
                }
            }
        }
        SessionCommand::Write {
            path,
            content,
            from_file,
            reason,
        } => {
            let name = ctx.session();
            let bytes = match (content, from_file) {
                (Some(_), Some(_)) => die("give --content or --from-file, not both"),
                (Some(text), None) => text.clone().into_bytes(),
                (None, Some(file)) => {
                    std::fs::read(file).unwrap_or_else(|e| die(&format!("cannot read {file}: {e}")))
                }
                (None, None) => {
                    let mut buf = Vec::new();
                    std::io::stdin()
                        .read_to_end(&mut buf)
                        .unwrap_or_else(|e| die(&format!("cannot read stdin: {e}")));
                    buf
                }
            };
            let why = EditReason::new("session write", reason.clone().unwrap_or_default());
            let rev = ok_or_die(store.write(&name, arg_path(path), bytes, &why));
            println!("wrote {path} in session `{name}` (rev {rev})");
        }
        SessionCommand::Edit {
            path,
            old,
            new,
            replace_all,
            reason,
        } => {
            let name = ctx.session();
            let why = EditReason::new("session edit", reason.clone().unwrap_or_default());
            let rev = ok_or_die(store.edit(&name, arg_path(path), old, new, *replace_all, &why));
            println!("edited {path} in session `{name}` (rev {rev})");
        }
        SessionCommand::Rm { path, reason } => {
            let name = ctx.session();
            let why = EditReason::new("session rm", reason.clone().unwrap_or_default());
            let rev = ok_or_die(store.remove(&name, arg_path(path), &why));
            println!("removed {path} in session `{name}` (rev {rev})");
        }
        SessionCommand::Log { json } => {
            let name = ctx.session();
            let log = ok_or_die(store.log(&name));
            if *json {
                let rows: Vec<_> = log
                    .iter()
                    .map(|e| {
                        serde_json::json!({
                            "seq": e.seq, "path": e.path, "tool": e.tool, "reason": e.reason,
                            "before_hash": e.before_hash, "after_hash": e.after_hash,
                            "at": e.at, "undone": e.undone,
                        })
                    })
                    .collect();
                print_json(&serde_json::json!({ "session": name, "edits": rows }));
                return;
            }
            for e in log {
                let what = match (&e.before_hash, &e.after_hash) {
                    (None, Some(_)) => "create",
                    (Some(_), None) => "remove",
                    _ => "change",
                };
                println!(
                    "{:>4}  {:<7} {:<40} {}{}{}",
                    e.seq,
                    what,
                    e.path,
                    e.tool.unwrap_or_default(),
                    e.reason
                        .filter(|r| !r.is_empty())
                        .map(|r| format!(": {r}"))
                        .unwrap_or_default(),
                    if e.undone { "  (undone)" } else { "" }
                );
            }
        }
        SessionCommand::Undo { n } => {
            let name = ctx.session();
            let rev = ok_or_die(store.undo(&name, *n, None));
            let edits = if *n == 1 { "edit" } else { "edits" };
            println!("undid {n} {edits} in session `{name}` (rev {rev})");
        }
        SessionCommand::Rebase { json } => {
            let name = ctx.session();
            let report = ok_or_die(store.rebase(&name, None));
            if *json {
                print_json(&serde_json::json!({
                    "session": name, "rev": report.rev, "rebased": report.rebased,
                    "applied": report.applied,
                    "conflicts": report.conflicts.iter().map(|(p, why)| serde_json::json!({"path": p, "why": why})).collect::<Vec<_>>(),
                }));
            } else {
                for p in &report.rebased {
                    println!("rebased   {p}");
                }
                for p in &report.applied {
                    println!("applied   {p}  (disk already has the session's version)");
                }
                for (p, why) in &report.conflicts {
                    println!("conflict  {p}: {why}");
                }
                if report.rebased.is_empty()
                    && report.applied.is_empty()
                    && report.conflicts.is_empty()
                {
                    println!("nothing to rebase: no file is stale");
                }
            }
            if !report.conflicts.is_empty() {
                process::exit(1);
            }
        }
        SessionCommand::Commit {
            dry_run,
            only,
            test,
            no_gate,
            json,
        } => commit::handle(&ctx, *dry_run, only, *test, *no_gate, *json),
        SessionCommand::Materialize { to } => {
            let name = ctx.session();
            let dir = match to {
                Some(dir) => fs::absolute(Path::new(dir)),
                None => {
                    std::env::temp_dir().join(format!("petal-session-{name}-{}", process::id()))
                }
            };
            let report = ok_or_die(store.materialize(&name, &dir));
            eprintln!(
                "materialized {} files ({} bytes) of session `{name}`",
                report.files, report.bytes
            );
            println!("{}", dir.display());
        }
        SessionCommand::Abandon { name } => {
            let name = ctx.session_or(name);
            let rev = ok_or_die(store.abandon(&name, None));
            println!(
                "abandoned session `{name}` (rev {rev}); 'petal session gc' frees its files later"
            );
        }
        SessionCommand::Gc {
            blob_days,
            keep_unreferenced,
            json,
        } => {
            let mut policy = gc_policy(store.root());
            if let Some(days) = blob_days {
                policy.blob_days = *days;
            }
            if *keep_unreferenced {
                policy.sweep_unreferenced = false;
            }
            let report = ok_or_die(store.gc(&policy));
            if *json {
                print_json(&serde_json::json!({
                    "blob_days": policy.blob_days,
                    "sweep_unreferenced": policy.sweep_unreferenced,
                    "keep_kinds": policy.keep_kinds,
                    "sessions_swept": report.sessions_swept,
                    "blobs_deleted": report.blobs_deleted,
                    "bytes_freed": report.bytes_freed,
                }));
            } else {
                println!(
                    "swept {} session(s) finished over {} day(s) ago; deleted {} blob(s), {} bytes",
                    report.sessions_swept.len(),
                    policy.blob_days,
                    report.blobs_deleted,
                    report.bytes_freed
                );
            }
        }
        SessionCommand::State(command) => state::handle(&ctx, command),
        SessionCommand::Other { word, args } => match word.as_str() {
            "diff" => diff::handle(&ctx, args),
            "interfere" => interfere::handle(&ctx, args),
            "merge" => merge::handle(&ctx, args),
            other => die(&format!("'{other}' is not a session subcommand")),
        },
    }
}

/// The GC policy: the defaults, overridden by `[sessions]` in the project
/// root's `petal.toml` (`gc_blob_days`, `gc_sweep_unreferenced`,
/// `gc_keep_kinds`).
fn gc_policy(root: &Path) -> GcPolicy {
    match std::fs::read_to_string(root.join("petal.toml")) {
        Ok(text) => GcPolicy::from_petal_toml(&text).unwrap_or_else(|e| die(&e.to_string())),
        Err(_) => GcPolicy::default(),
    }
}

/// `petal session show|status`.
fn status(ctx: &Ctx, name: &str, json: bool) {
    let store = &ctx.store;
    let info = existing(store, name);
    let report = ok_or_die(store.status(name));
    let states = ok_or_die(store.list_states(name));
    if json {
        let files: Vec<_> = report
            .files
            .iter()
            .map(|f| {
                serde_json::json!({
                    "path": f.path, "state": f.state.as_str(), "detail": f.detail,
                    "base_hash": f.base_hash, "disk_hash": f.disk_hash, "session_hash": f.session_hash,
                })
            })
            .collect();
        let mut obj = info_json(&info);
        obj["root"] = store.root().display().to_string().into();
        obj["files"] = files.into();
        obj["stale"] = report
            .stale()
            .iter()
            .map(|f| f.path.clone())
            .collect::<Vec<_>>()
            .into();
        obj["conflicts"] = report
            .conflicts()
            .iter()
            .map(|f| f.path.clone())
            .collect::<Vec<_>>()
            .into();
        obj["states"] = states
            .iter()
            .map(|s| serde_json::json!({ "name": s.key, "frozen": s.frozen, "size": s.size }))
            .collect::<Vec<_>>()
            .into();
        print_json(&obj);
        return;
    }
    println!("{}", describe(&info));
    if let Some(p) = &info.purpose {
        println!("purpose: {p}");
    }
    if let Some(p) = &info.parent {
        println!("forked from: {p}");
    }
    println!("root: {}", store.root().display());
    for f in &report.files {
        let deleted = if f.session_hash.is_none() {
            " (deleted)"
        } else {
            ""
        };
        let detail = f
            .detail
            .as_ref()
            .map(|d| format!(": {d}"))
            .unwrap_or_default();
        println!("  {:<15} {}{deleted}{detail}", f.state.as_str(), f.path);
    }
    let stale = report.stale().len();
    let conflicts = report.conflicts().len();
    if stale > 0 {
        println!(
            "{stale} file(s) stale{}; 'petal session rebase' merges them onto the disk",
            if conflicts > 0 {
                format!(", {conflicts} conflicting")
            } else {
                String::new()
            }
        );
    }
    if !states.is_empty() {
        let names: Vec<String> = states
            .iter()
            .map(|s| format!("{}{}", s.key, if s.frozen { " (frozen)" } else { "" }))
            .collect();
        println!("state: {}", names.join(", "));
    }
}

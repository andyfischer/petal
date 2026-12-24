//! The subcommands over whole sessions: `start`, `list`, `status`,
//! `materialize`, `abandon` and `gc`.

use std::path::Path;

use petal::cli::session::SESSION_ENV;
use petal_session::{FileStatus, GcPolicy, SessionInfo, SessionStore, StartOptions};
use serde_json::{Value, json};

use petal_session_fs::absolute;
use super::{describe, die, existing, ok_or_die, print_json};

fn info_json(info: &SessionInfo) -> Value {
    json!({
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

pub(super) fn start(store: &SessionStore, name: &str, opts: &StartOptions, json: bool) {
    let info = ok_or_die(store.start(name, opts));
    let root = store.root().display();
    if json {
        let mut obj = info_json(&info);
        obj["root"] = root.to_string().into();
        obj["export"] = format!("export {SESSION_ENV}={name}").into();
        print_json(&obj);
        return;
    }
    let forked = match &opts.from {
        Some(from) => format!(", forked from `{from}`"),
        None => String::new(),
    };
    let frozen = if info.frozen { ", frozen" } else { "" };
    eprintln!("started session `{name}` in {root}{forked}{frozen}");
    println!("export {SESSION_ENV}={name}");
}

pub(super) fn list(store: &SessionStore, json: bool) {
    let sessions = ok_or_die(store.list());
    if json {
        let rows: Vec<_> = sessions.iter().map(info_json).collect();
        print_json(&json!({ "root": store.root().display().to_string(), "sessions": rows }));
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

/// `petal session show|status`.
pub(super) fn status(store: &SessionStore, name: &str, json: bool) {
    let info = existing(store, name);
    let report = ok_or_die(store.status(name));
    let states = ok_or_die(store.list_states(name));
    if json {
        let files: Vec<_> = report
            .files
            .iter()
            .map(|f| {
                json!({
                    "path": f.path, "state": f.state.as_str(), "detail": f.detail,
                    "base_hash": f.base_hash, "disk_hash": f.disk_hash, "session_hash": f.session_hash,
                })
            })
            .collect();
        let mut obj = info_json(&info);
        obj["root"] = store.root().display().to_string().into();
        obj["files"] = files.into();
        obj["stale"] = paths(&report.stale());
        obj["conflicts"] = paths(&report.conflicts());
        obj["states"] = states
            .iter()
            .map(|s| json!({ "name": s.key, "frozen": s.frozen, "size": s.size }))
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
            "{stale} file(s) stale{}; `petal session rebase` merges them onto the disk",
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

fn paths(files: &[&FileStatus]) -> Value {
    files.iter().map(|f| f.path.as_str()).collect()
}

pub(super) fn materialize(store: &SessionStore, name: &str, to: Option<&str>) {
    let dir = match to {
        Some(dir) => absolute(Path::new(dir)),
        None => std::env::temp_dir().join(format!("petal-session-{name}-{}", std::process::id())),
    };
    let report = ok_or_die(store.materialize(name, &dir));
    eprintln!(
        "materialized {} files ({} bytes) of session `{name}`",
        report.files, report.bytes
    );
    println!("{}", dir.display());
}

pub(super) fn abandon(store: &SessionStore, name: &str) {
    let rev = ok_or_die(store.abandon(name, None));
    println!("abandoned session `{name}` (rev {rev}); `petal session gc` frees its files later");
}

/// `petal session gc`: `blob_days` and `keep_unreferenced` override the
/// project's policy.
pub(super) fn gc(
    store: &SessionStore,
    blob_days: Option<u32>,
    keep_unreferenced: bool,
    json: bool,
) {
    let mut policy = gc_policy(store.root());
    if let Some(days) = blob_days {
        policy.blob_days = days;
    }
    if keep_unreferenced {
        policy.sweep_unreferenced = false;
    }
    let report = ok_or_die(store.gc(&policy));
    if json {
        print_json(&json!({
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

/// The GC policy: the defaults, overridden by `[sessions]` in the project
/// root's `petal.toml` (`gc_blob_days`, `gc_sweep_unreferenced`,
/// `gc_keep_kinds`).
fn gc_policy(root: &Path) -> GcPolicy {
    match std::fs::read_to_string(root.join("petal.toml")) {
        Ok(text) => GcPolicy::from_petal_toml(&text).unwrap_or_else(|e| die(&e.to_string())),
        Err(_) => GcPolicy::default(),
    }
}

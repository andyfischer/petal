//! The subcommands over a session's files and its edit history: `cat`,
//! `ls`, `write`, `edit`, `rm`, `log`, `undo` and `rebase`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process;

use petal_session::{EditReason, PETAL_DIR, SessionStore};
use serde_json::json;

use petal_session_fs::absolute;
use super::{die, ok_or_die, print_json, read_content};

/// A path argument, relative to the working directory, as the store takes
/// it.
fn arg_path(path: &str) -> PathBuf {
    absolute(Path::new(path))
}

/// The author of an edit made from the command line: `PETAL_AUTHOR`, when set.
fn why(tool: &str, reason: Option<&str>) -> EditReason {
    let why = EditReason::new(tool, reason.unwrap_or_default());
    match std::env::var("PETAL_AUTHOR") {
        Ok(a) if !a.is_empty() => why.by(a),
        _ => why,
    }
}

pub(super) fn cat(store: &SessionStore, name: &str, path: &str) {
    match ok_or_die(store.read(name, arg_path(path))) {
        Some(bytes) => {
            let _ = std::io::stdout().write_all(&bytes);
        }
        None => die(&format!("{path} does not exist in session `{name}`")),
    }
}

pub(super) fn ls(store: &SessionStore, name: &str, dir: &str, json: bool) {
    let mut entries = ok_or_die(store.list_dir(name, arg_path(dir)));
    entries.retain(|e| e.name != PETAL_DIR);
    if json {
        let rows: Vec<_> = entries
            .iter()
            .map(|e| json!({ "name": e.name, "is_dir": e.is_dir }))
            .collect();
        print_json(&json!({ "session": name, "dir": dir, "entries": rows }));
    } else {
        for e in entries {
            println!("{}{}", e.name, if e.is_dir { "/" } else { "" });
        }
    }
}

pub(super) fn write(
    store: &SessionStore,
    name: &str,
    path: &str,
    content: Option<&str>,
    from_file: Option<&str>,
    reason: Option<&str>,
) {
    let bytes = match content {
        Some(_) if from_file.is_some() => die("give --content or --from-file, not both"),
        Some(text) => text.as_bytes().to_vec(),
        None => read_content(from_file),
    };
    let why = why("session write", reason);
    let rev = ok_or_die(store.write(name, arg_path(path), bytes, &why));
    println!("wrote {path} in session `{name}` (rev {rev})");
}

pub(super) fn edit(
    store: &SessionStore,
    name: &str,
    path: &str,
    (old, new): (&str, &str),
    replace_all: bool,
    reason: Option<&str>,
) {
    let why = why("session edit", reason);
    let rev = ok_or_die(store.edit(name, arg_path(path), old, new, replace_all, &why));
    println!("edited {path} in session `{name}` (rev {rev})");
}

pub(super) fn rm(store: &SessionStore, name: &str, path: &str, reason: Option<&str>) {
    let rev = ok_or_die(store.remove(name, arg_path(path), &why("session rm", reason)));
    println!("removed {path} in session `{name}` (rev {rev})");
}

pub(super) fn log(store: &SessionStore, name: &str, json: bool) {
    let log = ok_or_die(store.log(name));
    if json {
        let rows: Vec<_> = log
            .iter()
            .map(|e| {
                json!({
                    "seq": e.seq, "path": e.path, "tool": e.tool, "reason": e.reason,
                    "before_hash": e.before_hash, "after_hash": e.after_hash,
                    "at": e.at, "undone": e.undone, "author": e.author,
                    "meta": e.meta.as_deref().and_then(|m| serde_json::from_str::<serde_json::Value>(m).ok()),
                })
            })
            .collect();
        print_json(&json!({ "session": name, "edits": rows }));
        return;
    }
    for e in log {
        let what = match (&e.before_hash, &e.after_hash) {
            (None, Some(_)) => "create",
            (Some(_), None) => "remove",
            _ => "change",
        };
        println!(
            "{:>4}  {:<7} {:<40} {}{}{}{}",
            e.seq,
            what,
            e.path,
            e.author.as_deref().map(|a| format!("{a}  ")).unwrap_or_default(),
            e.tool.unwrap_or_default(),
            e.reason
                .filter(|r| !r.is_empty())
                .map(|r| format!(": {r}"))
                .unwrap_or_default(),
            if e.undone { "  (undone)" } else { "" }
        );
    }
}

pub(super) fn undo(store: &SessionStore, name: &str, n: usize) {
    let rev = ok_or_die(store.undo(name, n, None));
    let edits = if n == 1 { "edit" } else { "edits" };
    println!("undid {n} {edits} in session `{name}` (rev {rev})");
}

/// Exits 1 when a file conflicts.
pub(super) fn rebase(store: &SessionStore, name: &str, json: bool) {
    let report = ok_or_die(store.rebase(name, None));
    if json {
        let conflicts: Vec<_> = report
            .conflicts
            .iter()
            .map(|(path, why)| json!({ "path": path, "why": why }))
            .collect();
        print_json(&json!({
            "session": name, "rev": report.rev, "rebased": report.rebased,
            "applied": report.applied, "conflicts": conflicts,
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
        if report.rebased.is_empty() && report.applied.is_empty() && report.conflicts.is_empty() {
            println!("nothing to rebase: no file is stale");
        }
    }
    if !report.conflicts.is_empty() {
        process::exit(1);
    }
}

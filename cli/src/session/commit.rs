//! `petal session commit` and its gate.
//!
//! The store does the commit itself (three-way preflight, the lock, the
//! all-or-nothing write; `petal_session::commit`). What it cannot do is
//! judge the result as Petal code, so it takes a gate: here, the changed
//! `.ptl` files are compiled and linted (and with `--test` the project's
//! tests run) exactly as the commit would leave them on disk. Nothing is
//! written unless the gate passes.
//!
//! The checks run in a child `petal` under `--session <name> --session-view
//! commit`, which installs [`commit_view`]: the disk with the commit's
//! results laid over it. A child because `lint` and `test` report by exit
//! status, and because the view must be the process-default layer from the
//! first file read.
//!
//! Petal never calls git. The report lists the paths written and removed,
//! relative to the project root, and the agent stages exactly those.

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use petal::source_fs::{DiskFs, OverlayFs, SourceFs};
use petal_session::{CommitOptions, CommitPlan, PlanAction, SessionError, SessionStore};

use super::{Ctx, die, print_json};

/// The `--session-view` value: `commit`, or `commit:<path>,<path>` for a
/// commit of only those paths.
fn view_arg(only: &[String]) -> String {
    if only.is_empty() {
        "commit".into()
    } else {
        format!("commit:{}", only.join(","))
    }
}

/// The layer a gate's child reads through: the disk, with each file the
/// commit would write (or remove) as it would be.
pub(super) fn commit_view(store: &SessionStore, name: &str, view: &str) -> Arc<dyn SourceFs> {
    let only: Option<Vec<String>> = match view.split_once(':') {
        Some(("commit", paths)) => Some(paths.split(',').map(str::to_string).collect()),
        None if view == "commit" => None,
        _ => die(&format!("unknown --session-view '{view}'")),
    };
    let plan = store
        .preflight(name, only.as_deref())
        .unwrap_or_else(|e| die(&e.to_string()));
    let overlay = OverlayFs::labeled(
        Arc::new(DiskFs),
        format!("commit preview of session `{name}`"),
    );
    for f in &plan.files {
        let path = store.root().join(&f.path);
        match &f.action {
            PlanAction::Write(bytes) => overlay.set(&path, bytes.clone()),
            PlanAction::Remove => overlay.set_deleted(&path),
            PlanAction::Skip => {}
        }
    }
    Arc::new(overlay)
}

/// The gate: compile + lint the `.ptl` files the commit writes, then (with
/// `test`) `petal test` over the project, all through [`commit_view`].
fn gate(
    root: &Path,
    name: &str,
    only: &[String],
    test: bool,
    plan: &CommitPlan,
) -> Result<(), String> {
    let programs: Vec<String> = plan
        .files
        .iter()
        .filter(|f| matches!(f.action, PlanAction::Write(_)) && f.path.ends_with(".ptl"))
        .map(|f| f.path.clone())
        .collect();
    let exe = std::env::current_exe().map_err(|e| format!("cannot find this executable: {e}"))?;
    let child = |args: &[String]| -> Result<(), String> {
        let out = Command::new(&exe)
            .arg("--session")
            .arg(name)
            .arg("--session-view")
            .arg(view_arg(only))
            .args(args)
            .current_dir(root)
            .output()
            .map_err(|e| format!("cannot run {}: {e}", exe.display()))?;
        if out.status.success() {
            return Ok(());
        }
        // The child's own banner line is noise in a failure report.
        let text: Vec<String> = [out.stdout, out.stderr]
            .iter()
            .flat_map(|b| {
                String::from_utf8_lossy(b)
                    .lines()
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .filter(|l| !l.starts_with("session: "))
            .collect();
        Err(format!(
            "'petal {}' failed:\n{}",
            args.join(" "),
            text.join("\n")
        ))
    };
    if !programs.is_empty() {
        let mut args = vec!["lint".to_string()];
        args.extend(programs);
        child(&args)?;
    }
    if test {
        child(&["test".to_string(), ".".to_string()])?;
    }
    Ok(())
}

pub(super) fn handle(
    ctx: &Ctx,
    dry_run: bool,
    only: &[String],
    test: bool,
    no_gate: bool,
    json: bool,
) {
    let store = &ctx.store;
    let name = ctx.session();
    // `--only` paths are relative to the working directory, as everywhere
    // else; the store and the gate's child want them relative to the root.
    let only: Vec<String> = only
        .iter()
        .map(|p| {
            store
                .rel(super::arg_path(p))
                .unwrap_or_else(|e| die(&e.to_string()))
        })
        .collect();
    let root = store.root().to_path_buf();
    let gate_fn = |plan: &CommitPlan| gate(&root, &name, &only, test, plan);
    let opts = CommitOptions {
        only: (!only.is_empty()).then(|| only.clone()),
        dry_run,
        expected_rev: None,
        gate: (!no_gate).then_some(&gate_fn as &dyn Fn(&CommitPlan) -> Result<(), String>),
    };
    let report = match store.commit(&name, &opts) {
        Ok(report) => report,
        Err(e) => {
            if json {
                let conflicts = match &e {
                    SessionError::Conflicts(paths) => paths.clone(),
                    _ => vec![],
                };
                print_json(&serde_json::json!({
                    "ok": false, "session": name, "error": e.to_string(), "conflicts": conflicts,
                }));
                std::process::exit(1);
            }
            if let SessionError::Conflicts(_) = e {
                eprintln!("see 'petal session status' for each file, and 'petal session rebase'");
            }
            die(&e.to_string());
        }
    };
    let files: Vec<_> = report
        .plan
        .files
        .iter()
        .map(|f| {
            let action = match f.action {
                PlanAction::Write(_) => "write",
                PlanAction::Remove => "remove",
                PlanAction::Skip => "skip",
            };
            serde_json::json!({ "path": f.path, "state": f.state.as_str(), "action": action })
        })
        .collect();
    if json {
        print_json(&serde_json::json!({
            "ok": true,
            "session": name,
            "root": root.display().to_string(),
            "dry_run": report.dry_run,
            "partial": report.partial,
            "rev": report.rev,
            "written": report.written,
            "removed": report.removed,
            "files": files,
        }));
        return;
    }
    if report.dry_run {
        println!("dry run: committing session `{name}` would");
        for f in &report.plan.files {
            let action = match f.action {
                PlanAction::Write(_) => "write",
                PlanAction::Remove => "remove",
                PlanAction::Skip => "skip",
            };
            println!("  {action:<7} {}  ({})", f.path, f.state.as_str());
        }
        return;
    }
    if report.partial && only.is_empty() {
        eprintln!(
            "session `{name}` was edited while it was being committed; it stays open with those \
             edits (see 'petal session status')"
        );
    }
    for p in &report.written {
        println!("wrote    {p}");
    }
    for p in &report.removed {
        println!("removed  {p}");
    }
    let mut changed: Vec<&String> = report.written.iter().chain(&report.removed).collect();
    changed.sort();
    if changed.is_empty() {
        println!("nothing to write: the disk already has session `{name}`");
    } else {
        // Petal never calls git; say what to stage.
        eprintln!(
            "committed session `{name}` to {}; stage with: git add -- {}",
            root.display(),
            changed
                .iter()
                .map(|p| p.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
}

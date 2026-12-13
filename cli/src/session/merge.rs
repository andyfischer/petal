//! `petal session merge <a> <b> [<more>...] --into <c> [--json]`, and the
//! Petal-aware three-way merge every commit and rebase uses.
//!
//! **The merge function** ([`ptl_merge_hook`]): the store merges a stale
//! file with a line-based diff3, which fails whenever both sides touched
//! neighbouring lines, as two sessions each adding a function at the end of
//! a file do. For `.ptl` files core's declaration-level merge
//! ([`merge3`](petal::session_impact::merge3)) is tried first; when it
//! cannot settle the file (a declaration both sides changed, a side that
//! does not parse) the hook declines and the line merge still gets its try,
//! since it may resolve two edits inside one function. Every store this
//! binary opens has it installed.
//!
//! **The command** combines sessions into a new one and never commits: the
//! result is a session like any other, to be diffed, tested and committed
//! (or abandoned) on its own. `<c>` starts empty over the disk, and each
//! source session's edits are applied in the order given as three-way
//! merges of (the source's base for the file, what `<c>` has so far, the
//! source's version). Merging against what `<c>` has, which starts as the
//! current disk, also rebases stale sources. A file that does not merge
//! keeps what `<c>` had and is recorded as a conflict: listed in the output
//! and stored with `<c>` (attachment kind `merge`, key `conflicts`), never
//! written as conflict markers. Then the interference verdict of each pair
//! of sources and `<c>`'s own impact summary are printed: advice for
//! whoever commits `<c>`.

use petal::session_impact::{Verdict, merge3};
use petal_session::{
    EditReason, MergeHook, MergeInput, MergeResult, SessionStore, StartOptions, line_merge,
};

use super::diff::{self, Args, DiffRequest};
use super::{Ctx, die, interfere, ok_or_die, print_json};

/// The attachment a merged session keeps its unresolved conflicts under.
pub(super) const CONFLICTS_KIND: &str = "merge";
pub(super) const CONFLICTS_KEY: &str = "conflicts";

/// The store's merge hook: core's declaration-level merge for `.ptl`
/// files, declining (so the line merge runs) otherwise or when it fails.
pub(super) fn ptl_merge_hook() -> MergeHook {
    std::sync::Arc::new(|input: &MergeInput<'_>| {
        if !input.path.ends_with(".ptl") {
            return MergeResult::Declined;
        }
        match merge3(input.base, input.session, input.disk) {
            Ok(merged) => MergeResult::Merged(merged),
            Err(_) => MergeResult::Declined,
        }
    })
}

/// One file's three-way merge: the content it should have (`None` = absent),
/// or why it does not merge. `ours` is what the merged session has so far,
/// `theirs` the incoming session's version.
fn merge_file(
    path: &str,
    base: Option<&[u8]>,
    ours: Option<&[u8]>,
    theirs: Option<&[u8]>,
) -> Result<Option<Vec<u8>>, String> {
    if theirs == base || theirs == ours {
        return Ok(ours.map(<[u8]>::to_vec));
    }
    if ours == base {
        return Ok(theirs.map(<[u8]>::to_vec));
    }
    let (Some(base), Some(ours), Some(theirs)) = (base, ours, theirs) else {
        return Err(match (base, ours, theirs) {
            (None, _, _) => "added on both sides with different content".into(),
            (_, None, _) => "deleted by an earlier session, changed by this one".into(),
            _ => "deleted by this session, changed by an earlier one".into(),
        });
    };
    let (Ok(base), Ok(ours), Ok(theirs)) = (
        std::str::from_utf8(base),
        std::str::from_utf8(ours),
        std::str::from_utf8(theirs),
    ) else {
        return Err("binary file changed on both sides".into());
    };
    let input = MergeInput {
        path,
        base,
        disk: ours,
        session: theirs,
    };
    // The declaration-level merge's reason names the declaration, which
    // says more than the line merge's; keep it for the report.
    let mut why = None;
    if path.ends_with(".ptl") {
        match merge3(base, ours, theirs) {
            Ok(merged) => return Ok(Some(merged.into_bytes())),
            Err(e) => why = Some(e.to_string()),
        }
    }
    match line_merge(&input) {
        MergeResult::Merged(text) => Ok(Some(text.into_bytes())),
        MergeResult::Conflict(w) => Err(why.unwrap_or(w)),
        MergeResult::Declined => Err(why.unwrap_or_else(|| "does not merge".into())),
    }
}

/// What happened to one file of one source session.
struct Applied {
    from: String,
    path: String,
    /// `wrote`, `removed`, `merged`, `same`, `conflict`.
    action: &'static str,
    why: Option<String>,
}

/// Apply `source`'s edits to `into`.
fn apply(store: &SessionStore, source: &str, into: &str, out: &mut Vec<Applied>) {
    let why = EditReason::new("session merge", format!("from session `{source}`"));
    for entry in ok_or_die(store.overlay(source)) {
        let base = match &entry.base_hash {
            Some(h) => match ok_or_die(store.blob(h)) {
                Some(bytes) => Some(bytes),
                None => {
                    out.push(Applied {
                        from: source.into(),
                        path: entry.path,
                        action: "conflict",
                        why: Some("the base it was edited from was swept by gc".into()),
                    });
                    continue;
                }
            },
            None => None,
        };
        let theirs = ok_or_die(store.read(source, &entry.path));
        let ours = ok_or_die(store.read(into, &entry.path));
        let (action, why_not) = match merge_file(
            &entry.path,
            base.as_deref(),
            ours.as_deref(),
            theirs.as_deref(),
        ) {
            Ok(result) if result == ours => ("same", None),
            Ok(Some(bytes)) => {
                ok_or_die(store.write(into, &entry.path, &bytes, &why));
                if Some(&bytes) == theirs.as_ref() && ours.as_deref() == base.as_deref() {
                    ("wrote", None)
                } else {
                    ("merged", None)
                }
            }
            Ok(None) => {
                ok_or_die(store.remove(into, &entry.path, &why));
                ("removed", None)
            }
            Err(w) => ("conflict", Some(w)),
        };
        out.push(Applied {
            from: source.into(),
            path: entry.path,
            action,
            why: why_not,
        });
    }
}

pub(super) fn handle(ctx: &Ctx, args: &[String]) {
    let parsed = Args::parse("merge", args, &["--into", "--level"], &["--json"]);
    let store = &ctx.store;
    let sources = &parsed.positional;
    let Some(into) = parsed.value("--into") else {
        die("usage: petal session merge <a> <b> [<more>...] --into <new session> [--json]");
    };
    if sources.len() < 2 {
        die("'petal session merge' takes at least two sessions to merge");
    }
    for (i, s) in sources.iter().enumerate() {
        super::existing(store, s);
        if sources[..i].contains(s) {
            die(&format!("session `{s}` is listed twice"));
        }
    }
    if store.get(&into).is_ok() {
        die(&format!(
            "session `{into}` already exists; merge always creates a new session"
        ));
    }
    let req = DiffRequest {
        level: diff::parse_level(parsed.value("--level")),
        ..DiffRequest::default()
    };

    // The advice first, on the sources as they are.
    let mut verdicts = Vec::new();
    for (i, a) in sources.iter().enumerate() {
        for b in &sources[i + 1..] {
            verdicts.push((a.clone(), b.clone(), interfere::compare(store, a, b, &req)));
        }
    }

    ok_or_die(store.start(
        &into,
        &StartOptions {
            purpose: Some(format!("merge of {}", sources.join(", "))),
            owner: Some("session merge".into()),
            ..StartOptions::default()
        },
    ));
    let mut applied = Vec::new();
    for s in sources {
        apply(store, s, &into, &mut applied);
    }
    let conflicts: Vec<&Applied> = applied.iter().filter(|a| a.action == "conflict").collect();
    let conflicts_json: Vec<serde_json::Value> = conflicts
        .iter()
        .map(|c| serde_json::json!({ "path": c.path, "session": c.from, "why": c.why }))
        .collect();
    if !conflicts.is_empty() {
        let doc = serde_json::json!({ "sources": sources, "conflicts": conflicts_json });
        ok_or_die(store.put_attachment(
            &into,
            CONFLICTS_KIND,
            CONFLICTS_KEY,
            doc.to_string().as_bytes(),
            None,
        ));
    }
    let report = diff::session_impact(store, &into, &req);

    if parsed.switch("--json") {
        let files: Vec<_> = applied
            .iter()
            .map(|a| {
                serde_json::json!({
                    "session": a.from, "path": a.path, "action": a.action, "why": a.why,
                })
            })
            .collect();
        let interference: Vec<_> = verdicts
            .iter()
            .map(|(a, b, i)| interfere::json(a, b, i))
            .collect();
        print_json(&serde_json::json!({
            "ok": conflicts.is_empty(),
            "session": into,
            "sources": sources,
            "files": files,
            "conflicts": conflicts_json,
            "interference": interference,
            "impact": report,
        }));
    } else {
        println!("merged {} into new session `{into}`", sources.join(", "));
        for a in &applied {
            if a.action == "same" {
                continue;
            }
            println!(
                "  {:<9} {}  (from `{}`){}",
                a.action,
                a.path,
                a.from,
                a.why.as_ref().map(|w| format!(": {w}")).unwrap_or_default()
            );
        }
        if !conflicts.is_empty() {
            println!(
                "{} file(s) did not merge; `{into}` keeps the earlier session's version of each \
                 (edit them with 'petal --session {into} session edit', or read the other side \
                 with 'petal --session <source> session cat <path>')",
                conflicts.len()
            );
        }
        println!();
        for (a, b, i) in &verdicts {
            print!("{}", interfere::render(a, b, i));
        }
        println!();
        print!("{}", diff::render(&report, false));
        if verdicts
            .iter()
            .any(|(_, _, i)| i.verdict >= Verdict::Interacting)
        {
            eprintln!(
                "the sessions interact: test `{into}` before committing it ('petal --session \
                 {into} session commit --test')"
            );
        }
    }
    if !conflicts.is_empty() {
        std::process::exit(1);
    }
}

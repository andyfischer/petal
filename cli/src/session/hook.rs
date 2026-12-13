//! `petal session hook` and `petal session install-hook`: the Claude Code
//! PreToolUse hook that keeps an agent's own file tools inside its session.
//!
//! Sessions only work if every write goes through them. `petal` commands do
//! (`--session` / `PETAL_SESSION` puts the session under the process), but
//! an agent's built-in Read, Edit and Write tools go straight to the disk:
//! the first agent that forgets to use `petal session edit` lands its
//! "exploration" in the shared working tree. The hook closes that hole.
//!
//! Claude Code runs `petal session hook` before each matching tool call and
//! passes the call as JSON on stdin. When `PETAL_SESSION` is set in the
//! hook's environment (Claude Code's own, so the agent must be started with
//! it, or have it in the settings' `env`), the project has a session store,
//! and the tool targets a file inside the project, the hook does the
//! operation itself, through the session, and *denies* the tool call. The
//! deny reason is what the model sees, so it carries the result: the file as
//! the session sees it for Read, success or the edit error for Edit, Write
//! and MultiEdit. Everything else is allowed by saying nothing: no session,
//! no store, a path outside the project, or under `.git/`, `.petal/` or
//! `.claude/` (the store, git's data and the agent's own settings are never
//! the session's to hold).
//!
//! A Read of a file whose session view is byte-for-byte the disk is allowed
//! too: the disk *is* the session's view, and letting the real tool run
//! keeps images and PDFs readable and records the read the way Edit expects.
//!
//! The hole the hook cannot close: Claude Code validates an Edit against
//! the disk (the file was read, `old_string` occurs in it) *before* the
//! PreToolUse hooks run, and a call that fails validation never reaches them
//! (checked against Claude Code 2.1: neither PreToolUse nor
//! PostToolUseFailure fires). So an Edit works through the hook while its old
//! text is still on disk, and text the session itself introduced has to be
//! edited with `petal session edit` or rewritten with Write. Every
//! redirected result tells the model so ([`EDIT_LIMIT`]).
//!
//! Bash is not parsed. A command that plainly writes a project file
//! (`sed -i`, `perl -i`, `> file`, `tee`, `cp`/`mv` into, `rm`, `touch`) is
//! allowed with a warning to the model and the user; anything cleverer
//! (`cd sub && echo > x`, scripts, `git checkout`) goes unseen.
//!
//! The hook never exits 2 (Claude Code's "block" code): a bad payload is an
//! exit 1, which Claude Code reports and ignores. `install-hook` installs the
//! command as `petal session hook || true` so an old `petal` that does not
//! know the subcommand (and exits 2 with its usage) cannot block every tool
//! call in the project either.

use std::io::Read;
use std::path::{Path, PathBuf};

use petal::cli::session as cli_session;
use petal_session::{DB_FILE, EditReason, PETAL_DIR, ProjectRoot, SessionError, SessionStore};
use serde_json::{Value, json};

use super::die;

/// The tools the installed hook matches.
pub const MATCHER: &str = "Read|Edit|Write|MultiEdit|NotebookEdit|Bash";
/// The command the installed hook runs.
pub const COMMAND: &str = "petal session hook || true";
/// How `install-hook` recognises an entry it installed before.
const MARKER: &str = "petal session hook";

/// Project directories the hook never redirects.
const PASS_THROUGH: &[&str] = &[".git", PETAL_DIR, ".claude"];

/// Claude Code checks an Edit's `old_string` against the disk file (and
/// that the file was read) *before* any PreToolUse hook runs, so an Edit
/// whose old text exists only in the session fails there and never reaches
/// the hook. Every redirected result says so, with the way around it.
const EDIT_LIMIT: &str = "Note: the Edit tool checks old_string against the working tree before \
     redirecting, so to change text that exists only in the session use 'petal session edit \
     <path> --old <text> --new <text>' (or rewrite the file with Write).";

/// Lines a redirected Read returns when the call gives no `limit`, and the
/// longest line it returns whole: Claude Code's own Read defaults.
const READ_LIMIT: usize = 2000;
const LINE_CHARS: usize = 2000;

/// `petal session hook`: one PreToolUse call, JSON on stdin.
pub(super) fn handle(args: &[String]) {
    if let Some(extra) = args.first() {
        die(&format!(
            "'petal session hook' takes no arguments (got '{extra}'); it reads a Claude Code \
             PreToolUse payload on stdin"
        ));
    }
    let mut input = String::new();
    if let Err(e) = std::io::stdin().read_to_string(&mut input) {
        die(&format!("cannot read the hook payload: {e}"));
    }
    let payload: Value = serde_json::from_str(&input)
        .unwrap_or_else(|e| die(&format!("the hook payload is not JSON: {e}")));
    if let Some(out) = decide(&payload, cli_session::selected_session().as_deref()) {
        println!("{out}");
    }
}

/// What the hook prints for `payload` under `session`: `None` to allow the
/// call untouched.
fn decide(payload: &Value, session: Option<&str>) -> Option<Value> {
    let name = session.filter(|s| !s.is_empty())?;
    let tool = payload["tool_name"].as_str()?;
    let input = &payload["tool_input"];
    let cwd = payload["cwd"]
        .as_str()
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())?;
    let root_dir = petal_session::find_project_root(&cwd);
    if !root_dir.join(PETAL_DIR).join(DB_FILE).is_file() {
        return None;
    }
    let root = ProjectRoot::new(&root_dir);

    if tool == "Bash" {
        let command = input["command"].as_str()?;
        let hits = bash_writes(command, &cwd, &root);
        if hits.is_empty() {
            return None;
        }
        let text = format!(
            "Petal session `{name}` is active, but this Bash command looks like it writes {} \
             in the working tree, outside the session: {}. Shell commands are not redirected. \
             Use the Edit/Write tools (redirected into the session) or 'petal session \
             write|edit|rm' instead.",
            if hits.len() == 1 {
                "a project file"
            } else {
                "project files"
            },
            hits.join(", ")
        );
        return Some(json!({
            "systemMessage": text,
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "additionalContext": text,
            },
        }));
    }

    let key = if tool == "NotebookEdit" {
        "notebook_path"
    } else {
        "file_path"
    };
    if !matches!(
        tool,
        "Read" | "Edit" | "Write" | "MultiEdit" | "NotebookEdit"
    ) {
        return None;
    }
    let path = cwd.join(input[key].as_str()?);
    let rel = inside(&root, &path)?;

    let store = match SessionStore::open(&root_dir) {
        Ok(store) => store,
        Err(e) => {
            return Some(deny(format!(
                "PETAL_SESSION={name} is set, but the session store in {} cannot be opened: \
                 {e}. The {tool} was not run.",
                root_dir.display()
            )));
        }
    };
    let rev = match store.get(name) {
        Ok(info) => info.rev,
        Err(SessionError::NoSuchSession(_)) => {
            return Some(deny(format!(
                "PETAL_SESSION={name} is set, but {} has no session named `{name}`, so this \
                 {tool} of {rel} was not run (it would have gone to the working tree). Start it \
                 with 'petal session start {name}', or unset PETAL_SESSION to work on the disk.",
                root_dir.display()
            )));
        }
        Err(e) => return Some(deny(format!("{tool} of {rel} not run: {e}"))),
    };
    let why = EditReason::new(format!("hook:{tool}"), String::new());
    let done = |rev: i64, what: &str| {
        deny(format!(
            "{tool} redirected into Petal session `{name}`: {what} {rel} in the session (rev \
             {rev}). The working tree is unchanged, as intended; this is not a failure, so do \
             not retry. {EDIT_LIMIT} 'petal session commit' writes the session to disk."
        ))
    };
    let failed = |e: String| {
        deny(format!(
            "{tool} redirected into Petal session `{name}` and failed: {e}. Nothing changed."
        ))
    };

    match tool {
        "Read" => read(&store, name, rev, &path, &rel, input),
        "Write" => {
            let content = input["content"].as_str().unwrap_or_default();
            Some(match store.write(name, &path, content, &why) {
                Ok(rev) => done(rev, "wrote"),
                Err(e) => failed(e.to_string()),
            })
        }
        "Edit" => {
            let old = input["old_string"].as_str().unwrap_or_default();
            let new = input["new_string"].as_str().unwrap_or_default();
            let all = input["replace_all"].as_bool().unwrap_or(false);
            let result = if old.is_empty() {
                // Edit's way of creating a file: only when there is none.
                match store.read(name, &path) {
                    Ok(None) => store.write(name, &path, new, &why),
                    Ok(Some(_)) => {
                        return Some(failed(format!(
                            "{rel} already exists in the session; an empty old_string only \
                             creates a file"
                        )));
                    }
                    Err(e) => Err(e),
                }
            } else {
                store.edit(name, &path, old, new, all, &why)
            };
            Some(match result {
                Ok(rev) => done(rev, "edited"),
                Err(e) => failed(e.to_string()),
            })
        }
        "MultiEdit" => Some(match multi_edit(&store, name, &path, &rel, input) {
            Ok(text) => match store.write(name, &path, text, &why) {
                Ok(rev) => done(rev, "edited"),
                Err(e) => failed(e.to_string()),
            },
            Err(e) => failed(e),
        }),
        _ => Some(deny(format!(
            "NotebookEdit cannot be redirected into Petal session `{name}`, so it was not run \
             (it would have written {rel} in the working tree). Write the whole notebook with \
             the Write tool or 'petal session write {rel} --from-file <file>'."
        ))),
    }
}

/// `path` as the project-relative form the session would store, if the hook
/// should redirect it.
fn inside(root: &ProjectRoot, path: &Path) -> Option<String> {
    let rel = root.rel(path).ok()?;
    let top = rel.split('/').next().unwrap_or_default();
    if PASS_THROUGH.contains(&top) {
        return None;
    }
    Some(rel)
}

fn deny(reason: String) -> Value {
    json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": reason,
        }
    })
}

/// A Read: allowed when the session sees what the disk has, else the
/// session's text, numbered the way Read numbers it, as the deny reason.
fn read(
    store: &SessionStore,
    name: &str,
    rev: i64,
    path: &Path,
    rel: &str,
    input: &Value,
) -> Option<Value> {
    let view = match store.read(name, path) {
        Ok(view) => view,
        Err(e) => {
            return Some(deny(format!(
                "Read of {rel} in session `{name}` failed: {e}"
            )));
        }
    };
    if view == std::fs::read(path).ok() {
        return None;
    }
    let Some(bytes) = view else {
        return Some(deny(format!(
            "Read redirected into Petal session `{name}` (rev {rev}): {rel} does not exist in \
             the session (it was removed there, though the working tree still has it)."
        )));
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return Some(deny(format!(
            "Read redirected into Petal session `{name}` (rev {rev}): the session's {rel} is \
             not text and differs from the working tree. Run 'petal session materialize' and \
             read the copy there."
        )));
    };
    let first = input["offset"].as_u64().unwrap_or(1).max(1) as usize;
    let limit = input["limit"].as_u64().map_or(READ_LIMIT, |n| n as usize);
    let total = text.lines().count();
    let mut body = String::new();
    for (i, line) in text.lines().enumerate().skip(first - 1).take(limit) {
        let line: String = if line.chars().count() > LINE_CHARS {
            line.chars().take(LINE_CHARS).collect()
        } else {
            line.to_string()
        };
        body.push_str(&format!("{:>6}\t{line}\n", i + 1));
    }
    let shown = if text.is_empty() {
        "the file is empty".to_string()
    } else if body.is_empty() {
        format!("the file has {total} lines, none at or after line {first}")
    } else {
        let last = (first - 1 + limit).min(total);
        format!("lines {first}-{last} of {total}")
    };
    Some(deny(format!(
        "Read redirected into Petal session `{name}` (rev {rev}): this is {rel} as the session \
         sees it ({shown}), which differs from the working tree. Use it as the Read result; \
         edits to it are redirected into the session too. {EDIT_LIMIT}\n\n{body}"
    )))
}

/// A MultiEdit's edits applied in order to the session's text: the new text,
/// or why one of them does not apply (then none does).
fn multi_edit(
    store: &SessionStore,
    name: &str,
    path: &Path,
    rel: &str,
    input: &Value,
) -> Result<String, String> {
    let edits = input["edits"]
        .as_array()
        .ok_or_else(|| "MultiEdit has no `edits` array".to_string())?;
    let mut text = match store.read(name, path).map_err(|e| e.to_string())? {
        Some(bytes) => Some(String::from_utf8(bytes).map_err(|_| format!("{rel} is not text"))?),
        None => None,
    };
    for (i, edit) in edits.iter().enumerate() {
        let n = i + 1;
        let old = edit["old_string"].as_str().unwrap_or_default();
        let new = edit["new_string"].as_str().unwrap_or_default();
        let all = edit["replace_all"].as_bool().unwrap_or(false);
        let Some(current) = &text else {
            if old.is_empty() && i == 0 {
                text = Some(new.to_string());
                continue;
            }
            return Err(format!("{rel} does not exist in the session"));
        };
        if old.is_empty() {
            return Err(format!("edit {n}: old_string is empty"));
        }
        if old == new {
            return Err(format!("edit {n}: old_string and new_string are the same"));
        }
        let count = current.matches(old).count();
        if count == 0 {
            return Err(format!("edit {n}: old_string not found in {rel}"));
        }
        if count > 1 && !all {
            return Err(format!(
                "edit {n}: old_string occurs {count} times in {rel}; give more context or set \
                 replace_all"
            ));
        }
        text = Some(if all {
            current.replace(old, new)
        } else {
            current.replacen(old, new, 1)
        });
    }
    text.ok_or_else(|| format!("{rel} does not exist in the session"))
}

/// The project files `command` plainly writes, as the agent would name them.
/// A word-level scan, not a shell parser: quotes are stripped, nothing is
/// expanded, `cd` is not followed.
fn bash_writes(command: &str, cwd: &Path, root: &ProjectRoot) -> Vec<String> {
    let mut targets: Vec<String> = Vec::new();
    for segment in command.split(['\n', ';', '|', '&']) {
        let words: Vec<String> = segment
            .split_whitespace()
            .map(|w| w.trim_matches(|c| c == '"' || c == '\'').to_string())
            .collect();
        // Redirections anywhere in the segment: `> f`, `>> f`, `>f`, `1>f`.
        let mut i = 0;
        while i < words.len() {
            let w = words[i].trim_start_matches(|c: char| c.is_ascii_digit());
            if let Some(rest) = w.strip_prefix(">>").or_else(|| w.strip_prefix('>')) {
                if rest.is_empty() {
                    if let Some(next) = words.get(i + 1) {
                        targets.push(next.clone());
                        i += 1;
                    }
                } else {
                    targets.push(rest.to_string());
                }
            }
            i += 1;
        }
        let Some(program) = words.first().map(|w| w.rsplit('/').next().unwrap_or(w)) else {
            continue;
        };
        let operands: Vec<&String> = words[1..]
            .iter()
            .take_while(|w| !w.starts_with('>') && !w.starts_with("1>"))
            .filter(|w| !w.starts_with('-'))
            .collect();
        let in_place = words[1..]
            .iter()
            .any(|w| w.starts_with('-') && !w.starts_with("--") && w.contains('i'))
            || words.iter().any(|w| w.starts_with("--in-place"));
        match program {
            // The last operand is the file in the usual one-script form
            // (BSD `sed -i ''` leaves an empty word before the script).
            "sed" | "perl" if in_place => targets.extend(operands.last().map(|w| w.to_string())),
            "tee" | "rm" | "touch" | "truncate" => {
                targets.extend(operands.iter().map(|w| w.to_string()))
            }
            "cp" | "mv" | "install" | "ln" => {
                targets.extend(operands.last().map(|w| w.to_string()))
            }
            _ => {}
        }
    }
    let mut hits: Vec<String> = Vec::new();
    for t in targets {
        if t.is_empty() || t.starts_with('&') || t.starts_with('$') || t.starts_with("/dev/") {
            continue;
        }
        if let Some(rel) = inside(root, &cwd.join(&t))
            && !hits.contains(&rel)
        {
            hits.push(rel);
        }
    }
    hits
}

// ── install-hook ─────────────────────────────────────────────────────

/// `petal session install-hook [--project | --user | --settings <file>]`.
pub(super) fn install(args: &[String]) {
    let mut target: Option<PathBuf> = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let file = match arg.as_str() {
            "--project" => project_settings(),
            "--user" => {
                let home =
                    std::env::var_os("HOME").unwrap_or_else(|| die("--user: HOME is not set"));
                PathBuf::from(home).join(".claude").join("settings.json")
            }
            "--settings" => {
                PathBuf::from(it.next().unwrap_or_else(|| die("--settings needs a file")))
            }
            other => die(&format!(
                "unknown argument '{other}'; usage: petal session install-hook [--project | \
                 --user | --settings <file>]"
            )),
        };
        if target.is_some() {
            die("give one of --project, --user or --settings");
        }
        target = Some(file);
    }
    let file = target.unwrap_or_else(project_settings);
    let mut settings: Value = match std::fs::read_to_string(&file) {
        Ok(text) if text.trim().is_empty() => json!({}),
        Ok(text) => serde_json::from_str(&text)
            .unwrap_or_else(|e| die(&format!("{} is not JSON: {e}", file.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => die(&format!("cannot read {}: {e}", file.display())),
    };
    let changed =
        merge_hook(&mut settings).unwrap_or_else(|e| die(&format!("{}: {e}", file.display())));
    if !changed {
        println!(
            "the Petal session hook is already installed in {}",
            file.display()
        );
        return;
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)
            .unwrap_or_else(|e| die(&format!("cannot create {}: {e}", dir.display())));
    }
    let text = serde_json::to_string_pretty(&settings).unwrap_or_default() + "\n";
    std::fs::write(&file, text)
        .unwrap_or_else(|e| die(&format!("cannot write {}: {e}", file.display())));
    println!(
        "installed the Petal session hook in {}: with {}=<name> set, Read/Edit/Write of project \
         files go through that session",
        file.display(),
        cli_session::SESSION_ENV
    );
}

/// `.claude/settings.json` of the Claude Code project around the working
/// directory: the nearest ancestor with a `.claude/` directory, else with a
/// `.git`, else the working directory.
fn project_settings() -> PathBuf {
    let cwd = super::here();
    let dir = cwd
        .ancestors()
        .find(|d| d.join(".claude").is_dir())
        .or_else(|| cwd.ancestors().find(|d| d.join(".git").exists()))
        .unwrap_or(&cwd)
        .to_path_buf();
    dir.join(".claude").join("settings.json")
}

/// Puts the hook in `settings.hooks.PreToolUse`, or brings an earlier
/// install up to date. Whether anything changed.
fn merge_hook(settings: &mut Value) -> Result<bool, String> {
    let entry = json!({
        "matcher": MATCHER,
        "hooks": [{ "type": "command", "command": COMMAND }],
    });
    let root = settings
        .as_object_mut()
        .ok_or("the settings are not a JSON object")?;
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("`hooks` is not an object")?;
    let list = hooks
        .entry("PreToolUse")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or("`hooks.PreToolUse` is not an array")?;
    let ours = |e: &Value| {
        e["hooks"].as_array().is_some_and(|hs| {
            hs.iter()
                .any(|h| h["command"].as_str().is_some_and(|c| c.contains(MARKER)))
        })
    };
    match list.iter_mut().find(|e| ours(e)) {
        Some(existing) if *existing == entry => Ok(false),
        Some(existing) => {
            *existing = entry;
            Ok(true)
        }
        None => {
            list.push(entry);
            Ok(true)
        }
    }
}

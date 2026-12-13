//! `petal session hook` (the Claude Code PreToolUse redirect hook) and
//! `petal session install-hook`, end to end: sample hook payloads on stdin,
//! the JSON decision on stdout, and what the session and the disk hold after.

mod common;

use std::io::Write;
use std::path::Path;
use std::process::Stdio;

use common::{Tree, output, petal};
use serde_json::{Value, json};

fn project(tag: &str) -> Tree {
    let t = Tree::new(tag);
    t.write("petal.toml", "[package]\nname = \"proj\"\n");
    t.write("main.ptl", "let a = 1\nlet b = 2\nprint(a + b)\n");
    t
}

fn ok(result: (String, String, i32)) -> String {
    let (out, err, code) = result;
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    out
}

fn start(dir: &Path, name: &str) {
    ok(output(
        petal().args(["session", "start", name]).current_dir(dir),
    ));
}

/// Run the hook in `dir` with `payload` on stdin and `PETAL_SESSION` as
/// given: (stdout, stderr, exit code).
fn hook(dir: &Path, session: Option<&str>, payload: &Value) -> (String, String, i32) {
    let mut cmd = petal();
    cmd.args(["session", "hook"])
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(s) = session {
        cmd.env("PETAL_SESSION", s);
    }
    let mut child = cmd.spawn().expect("spawn petal");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

fn payload(dir: &Path, tool: &str, input: Value) -> Value {
    json!({
        "session_id": "test",
        "hook_event_name": "PreToolUse",
        "cwd": dir.display().to_string(),
        "tool_name": tool,
        "tool_input": input,
    })
}

/// The hook's decision: `None` when it printed nothing (allow).
fn decision(dir: &Path, session: Option<&str>, payload: &Value) -> Option<Value> {
    let out = ok(hook(dir, session, payload));
    if out.trim().is_empty() {
        return None;
    }
    Some(serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}")))
}

/// The deny reason, asserting the decision is a deny.
fn denied(d: Option<Value>) -> String {
    let d = d.expect("expected a decision, got allow");
    let h = &d["hookSpecificOutput"];
    assert_eq!(h["hookEventName"], "PreToolUse", "{d}");
    assert_eq!(h["permissionDecision"], "deny", "{d}");
    h["permissionDecisionReason"].as_str().unwrap().to_string()
}

fn cat(dir: &Path, s: &str, path: &str) -> (String, String, i32) {
    output(
        petal()
            .args(["--session", s, "session", "cat", path])
            .current_dir(dir),
    )
}

#[test]
fn edit_write_and_multiedit_land_in_the_session_not_on_disk() {
    let t = project("hook-edit");
    start(&t.root, "s");
    let main = t.dir("main.ptl").display().to_string();

    let reason = denied(decision(
        &t.root,
        Some("s"),
        &payload(
            &t.root,
            "Edit",
            json!({"file_path": main, "old_string": "let a = 1", "new_string": "let a = 10"}),
        ),
    ));
    assert!(
        reason.contains("redirected into Petal session `s`"),
        "{reason}"
    );
    assert!(reason.contains("edited main.ptl"), "{reason}");
    assert!(reason.contains("petal session edit"), "{reason}");
    assert_eq!(t.read("main.ptl"), "let a = 1\nlet b = 2\nprint(a + b)\n");
    assert_eq!(
        ok(cat(&t.root, "s", "main.ptl")),
        "let a = 10\nlet b = 2\nprint(a + b)\n"
    );

    // An edit error comes back as the reason, and changes nothing.
    let reason = denied(decision(
        &t.root,
        Some("s"),
        &payload(
            &t.root,
            "Edit",
            json!({"file_path": main, "old_string": "nope", "new_string": "x"}),
        ),
    ));
    assert!(reason.contains("failed"), "{reason}");
    assert!(reason.contains("not found"), "{reason}");

    // Write, with a path relative to the payload's cwd, makes a file that
    // exists only in the session.
    let reason = denied(decision(
        &t.root,
        Some("s"),
        &payload(
            &t.root,
            "Write",
            json!({"file_path": "lib/new.ptl", "content": "pub fn f()\n  1\n"}),
        ),
    ));
    assert!(reason.contains("wrote lib/new.ptl"), "{reason}");
    assert!(!t.dir("lib/new.ptl").exists());
    assert_eq!(ok(cat(&t.root, "s", "lib/new.ptl")), "pub fn f()\n  1\n");

    // MultiEdit applies in order, all or nothing.
    let reason = denied(decision(
        &t.root,
        Some("s"),
        &payload(
            &t.root,
            "MultiEdit",
            json!({"file_path": main, "edits": [
                {"old_string": "let b = 2", "new_string": "let b = 20"},
                {"old_string": "b = 20", "new_string": "b = 21"},
            ]}),
        ),
    ));
    assert!(reason.contains("edited main.ptl"), "{reason}");
    assert_eq!(
        ok(cat(&t.root, "s", "main.ptl")),
        "let a = 10\nlet b = 21\nprint(a + b)\n"
    );
    let reason = denied(decision(
        &t.root,
        Some("s"),
        &payload(
            &t.root,
            "MultiEdit",
            json!({"file_path": main, "edits": [
                {"old_string": "let a = 10", "new_string": "let a = 0"},
                {"old_string": "missing", "new_string": "x"},
            ]}),
        ),
    ));
    assert!(reason.contains("edit 2"), "{reason}");
    assert_eq!(
        ok(cat(&t.root, "s", "main.ptl")),
        "let a = 10\nlet b = 21\nprint(a + b)\n"
    );

    // Edit with an empty old_string creates a missing file.
    denied(decision(
        &t.root,
        Some("s"),
        &payload(
            &t.root,
            "Edit",
            json!({"file_path": "notes.txt", "old_string": "", "new_string": "hello\n"}),
        ),
    ));
    assert_eq!(ok(cat(&t.root, "s", "notes.txt")), "hello\n");

    // NotebookEdit is refused.
    let reason = denied(decision(
        &t.root,
        Some("s"),
        &payload(
            &t.root,
            "NotebookEdit",
            json!({"notebook_path": "nb.ipynb", "new_source": "x"}),
        ),
    ));
    assert!(
        reason.contains("NotebookEdit cannot be redirected"),
        "{reason}"
    );

    // The edit log names the hook.
    let log = ok(output(
        petal()
            .args(["--session", "s", "session", "log"])
            .current_dir(&t.root),
    ));
    assert!(log.contains("hook:Edit"), "{log}");
    assert!(log.contains("hook:Write"), "{log}");
    assert!(log.contains("hook:MultiEdit"), "{log}");
}

#[test]
fn read_returns_the_session_view_only_when_it_differs_from_disk() {
    let t = project("hook-read");
    start(&t.root, "s");
    let main = t.dir("main.ptl").display().to_string();
    let read = |input: Value| decision(&t.root, Some("s"), &payload(&t.root, "Read", input));

    // Untouched: the disk is the session's view, so the real Read runs.
    assert_eq!(read(json!({"file_path": main})), None);

    ok(output(
        petal()
            .args([
                "--session",
                "s",
                "session",
                "edit",
                "main.ptl",
                "--old",
                "let b = 2",
                "--new",
                "let b = 5",
            ])
            .current_dir(&t.root),
    ));
    let reason = denied(read(json!({"file_path": main})));
    assert!(
        reason.contains("Read redirected into Petal session `s`"),
        "{reason}"
    );
    assert!(reason.contains("lines 1-3 of 3"), "{reason}");
    assert!(
        reason.ends_with("     1\tlet a = 1\n     2\tlet b = 5\n     3\tprint(a + b)\n"),
        "{reason}"
    );

    // offset / limit as Read takes them.
    let reason = denied(read(json!({"file_path": main, "offset": 2, "limit": 1})));
    assert!(reason.contains("lines 2-2 of 3"), "{reason}");
    assert!(reason.ends_with("     2\tlet b = 5\n"), "{reason}");

    // Removed in the session, still on disk.
    ok(output(
        petal()
            .args(["--session", "s", "session", "rm", "main.ptl"])
            .current_dir(&t.root),
    ));
    let reason = denied(read(json!({"file_path": main})));
    assert!(reason.contains("does not exist in the session"), "{reason}");
}

#[test]
fn allowed_without_a_session_outside_the_project_and_in_pass_through_dirs() {
    let t = project("hook-allow");
    let main = t.dir("main.ptl").display().to_string();
    let edit = json!({"file_path": main, "old_string": "let a = 1", "new_string": "let a = 2"});

    // No store yet: allowed, and no store is created by asking.
    assert_eq!(
        decision(&t.root, Some("s"), &payload(&t.root, "Edit", edit.clone())),
        None
    );
    assert!(!t.dir(".petal").exists());

    start(&t.root, "s");
    // No PETAL_SESSION.
    assert_eq!(
        decision(&t.root, None, &payload(&t.root, "Edit", edit.clone())),
        None
    );
    // Outside the project root.
    let outside = Tree::new("hook-allow-outside");
    let other = outside.write("x.txt", "x\n").display().to_string();
    assert_eq!(
        decision(
            &t.root,
            Some("s"),
            &payload(
                &t.root,
                "Write",
                json!({"file_path": other, "content": "y"})
            )
        ),
        None
    );
    // .claude/, .git/ and .petal/ are never the session's.
    for p in [".claude/settings.json", ".git/config", ".petal/x"] {
        assert_eq!(
            decision(
                &t.root,
                Some("s"),
                &payload(&t.root, "Write", json!({"file_path": p, "content": "{}"}))
            ),
            None,
            "{p}"
        );
    }
    // Tools the hook does not redirect.
    assert_eq!(
        decision(
            &t.root,
            Some("s"),
            &payload(&t.root, "Grep", json!({"pattern": "x"}))
        ),
        None
    );

    // An unknown session is refused, not silently written to disk.
    let reason = denied(decision(
        &t.root,
        Some("nope"),
        &payload(&t.root, "Edit", edit),
    ));
    assert!(reason.contains("no session named `nope`"), "{reason}");
    assert_eq!(t.read("main.ptl"), "let a = 1\nlet b = 2\nprint(a + b)\n");
}

#[test]
fn bash_that_writes_project_files_gets_a_warning_and_is_not_denied() {
    let t = project("hook-bash");
    start(&t.root, "s");
    let bash = |command: &str| {
        decision(
            &t.root,
            Some("s"),
            &payload(&t.root, "Bash", json!({ "command": command })),
        )
    };
    let d = bash("sed -i '' 's/a/b/' main.ptl && echo hi > out.txt 2>&1").unwrap();
    assert!(
        d["hookSpecificOutput"]["permissionDecision"].is_null(),
        "{d}"
    );
    let text = d["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(text.contains("main.ptl, out.txt"), "{text}");
    assert_eq!(d["systemMessage"].as_str().unwrap(), text);

    assert_eq!(bash("cat main.ptl | grep let 2>&1"), None);
    assert_eq!(bash("echo hi > /dev/null; ls >&2"), None);
    assert_eq!(bash("petal run main.ptl > /tmp/out.txt"), None);
    assert!(bash("cp /tmp/a lib/a.ptl").is_some());
}

#[test]
fn a_bad_payload_is_a_non_blocking_error() {
    let t = project("hook-bad");
    let mut cmd = petal();
    cmd.args(["session", "hook"])
        .current_dir(&t.root)
        .env("PETAL_SESSION", "s")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"not json").unwrap();
    let out = child.wait_with_output().unwrap();
    // Never 2: that would block the agent's tool call.
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn install_hook_merges_into_settings_idempotently() {
    let t = Tree::new("hook-install");
    std::fs::create_dir_all(t.dir(".claude")).unwrap();
    t.write(
        ".claude/settings.json",
        r#"{"permissions": {"allow": ["Bash(ls *)"]}, "hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "other"}]}]}}"#,
    );
    let sub = t.dir("sub/dir");
    std::fs::create_dir_all(&sub).unwrap();

    let out = ok(output(
        petal().args(["session", "install-hook"]).current_dir(&sub),
    ));
    assert!(out.contains("installed"), "{out}");
    let first = t.read(".claude/settings.json");
    let v: Value = serde_json::from_str(&first).unwrap();
    assert_eq!(v["permissions"]["allow"][0], "Bash(ls *)");
    let list = v["hooks"]["PreToolUse"].as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["hooks"][0]["command"], "other");
    assert_eq!(
        list[1]["matcher"],
        "Read|Edit|Write|MultiEdit|NotebookEdit|Bash"
    );
    assert_eq!(list[1]["hooks"][0]["command"], "petal session hook || true");

    let out = ok(output(
        petal()
            .args(["session", "install-hook", "--project"])
            .current_dir(&sub),
    ));
    assert!(out.contains("already installed"), "{out}");
    assert_eq!(t.read(".claude/settings.json"), first);

    // An older entry of ours is brought up to date, not duplicated.
    t.write(
        "other.json",
        r#"{"hooks": {"PreToolUse": [{"matcher": "Edit", "hooks": [{"type": "command", "command": "petal session hook"}]}]}}"#,
    );
    let file = t.dir("other.json").display().to_string();
    ok(output(
        petal()
            .args(["session", "install-hook", "--settings", &file])
            .current_dir(&t.root),
    ));
    let v: Value = serde_json::from_str(&t.read("other.json")).unwrap();
    let list = v["hooks"]["PreToolUse"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(
        list[0]["matcher"],
        "Read|Edit|Write|MultiEdit|NotebookEdit|Bash"
    );

    // A missing file is created.
    let fresh = t.dir("fresh/settings.json").display().to_string();
    ok(output(
        petal()
            .args(["session", "install-hook", "--settings", &fresh])
            .current_dir(&t.root),
    ));
    assert!(t.read("fresh/settings.json").contains("petal session hook"));
}

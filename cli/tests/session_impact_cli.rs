//! `petal session diff`, `interfere` and `merge` end to end, and the
//! declaration-level merge commit uses for stale `.ptl` files. The analysis
//! itself is tested in `core/tests/all/session_impact.rs`; these check the
//! layers the CLI hands it (base, frozen snapshot, another session), the
//! stored report, the verdict classes and what a merge builds.

mod common;

use std::path::Path;

use common::{Tree, output, petal};
use petal_session::{IMPACT_REPORT_KIND, SessionStore};
use serde_json::{Value, json};

fn run(dir: &Path, args: &[&str]) -> (String, String, i32) {
    output(petal().args(args).current_dir(dir))
}

fn in_session(dir: &Path, s: &str, args: &[&str]) -> (String, String, i32) {
    let mut argv = vec!["--session", s];
    argv.extend_from_slice(args);
    run(dir, &argv)
}

fn ok(result: (String, String, i32)) -> String {
    let (out, err, code) = result;
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    out
}

fn json_of(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("{e}: {text}"))
}

fn start(dir: &Path, name: &str, extra: &[&str]) {
    let mut argv = vec!["session", "start", name];
    argv.extend_from_slice(extra);
    ok(run(dir, &argv));
}

fn edit(dir: &Path, s: &str, path: &str, old: &str, new: &str) {
    ok(in_session(
        dir,
        s,
        &["session", "edit", path, "--old", old, "--new", new],
    ));
}

/// `main.ptl` printing through `helper.ptl`, and `t.ptl`: two unrelated
/// values on neighbouring lines.
fn project(tag: &str) -> Tree {
    let t = Tree::new(tag);
    t.write("petal.toml", "[package]\nname = \"proj\"\n");
    t.write("helper.ptl", "pub fn greet()\n  1\n");
    t.write("main.ptl", "import ./helper\nprint(helper.greet())\n");
    t.write("t.ptl", "let x = 1\nlet y = 2\nprint(x)\nprint(y)\n");
    t
}

#[test]
fn diff_reports_the_change_and_keeps_the_report() {
    let t = project("impact-diff");
    start(&t.root, "s", &[]);
    edit(&t.root, "s", "t.ptl", "let x = 1", "let x = 10");
    t.write("notes.txt", "x\n");
    ok(in_session(
        &t.root,
        "s",
        &["session", "write", "notes.txt", "--content", "y\n"],
    ));

    let report = json_of(&ok(in_session(
        &t.root,
        "s",
        &["session", "diff", "--json"],
    )));
    assert_eq!(report["schema"], "petal-session-impact/1");
    assert_eq!(report["session"], "s");
    let files = report["files"].as_array().unwrap();
    assert_eq!(files.len(), 2, "{report:#}");
    let t_ptl = files.iter().find(|f| f["path"] == "t.ptl").unwrap();
    assert_eq!(t_ptl["change"], "values");
    assert_eq!(t_ptl["values"][0]["new"], 10);
    let notes = files.iter().find(|f| f["path"] == "notes.txt").unwrap();
    assert_eq!(notes["opaque"], true);
    assert!(
        report["changed_decls"]
            .as_array()
            .unwrap()
            .contains(&json!("t::x"))
    );
    assert!(report["reach"]["decls"].as_array().is_some(), "{report:#}");

    // The name can be given instead of selected; the human form leads with
    // the summary.
    let text = ok(run(&t.root, &["session", "diff", "s", "--hunks"]));
    assert!(text.starts_with("session `s` @ rev "), "{text}");
    assert!(text.contains("x 1 -> 10"), "{text}");
    assert!(text.contains("+let x = 10"), "{text}");
    let text = ok(run(&t.root, &["session", "diff", "s", "--level", "text"]));
    assert!(!text.contains("IR"), "{text}");

    // The latest report is stored with the session.
    let store = SessionStore::open(&t.root).unwrap();
    let stored = store
        .get_attachment("s", IMPACT_REPORT_KIND, "latest")
        .unwrap()
        .expect("a stored report");
    let stored = json_of(std::str::from_utf8(&stored.value).unwrap());
    assert_eq!(stored["level"], "text");

    let (_, err, code) = run(&t.root, &["session", "diff", "s", "--level", "pixels"]);
    assert_eq!(code, 1);
    assert!(err.contains("unknown --level"), "{err}");
    // The disk never moved.
    assert_eq!(
        t.read("t.ptl"),
        "let x = 1\nlet y = 2\nprint(x)\nprint(y)\n"
    );
}

#[test]
fn a_frozen_session_diffs_against_its_snapshot_and_a_fork_against_its_parent() {
    let t = project("impact-frozen");
    start(&t.root, "fz", &["--freeze"]);
    edit(&t.root, "fz", "t.ptl", "let y = 2", "let y = 7");
    // The disk moves afterwards, in the edited file and another one.
    t.write("t.ptl", "let x = 100\nlet y = 2\nprint(x)\nprint(y)\n");
    t.write("helper.ptl", "pub fn greet()\n  99\n");
    let report = json_of(&ok(in_session(
        &t.root,
        "fz",
        &["session", "diff", "--json", "--level", "syntax"],
    )));
    let files = report["files"].as_array().unwrap();
    assert_eq!(files.len(), 1, "{report:#}");
    assert_eq!(
        files[0]["values"].as_array().unwrap().len(),
        1,
        "{report:#}"
    );
    assert_eq!(files[0]["values"][0]["new"], 7);

    let t = project("impact-fork");
    start(&t.root, "parent", &[]);
    edit(&t.root, "parent", "t.ptl", "let x = 1", "let x = 3");
    start(&t.root, "kid", &["--from", "parent"]);
    edit(&t.root, "kid", "helper.ptl", "  1", "  2");
    let paths = |args: &[&str]| -> Vec<Value> {
        let mut argv = vec!["session", "diff", "--json", "--level", "text"];
        argv.extend_from_slice(args);
        let r = json_of(&ok(in_session(&t.root, "kid", &argv)));
        r["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["path"].clone())
            .collect()
    };
    assert_eq!(paths(&[]), [json!("helper.ptl"), json!("t.ptl")]);
    assert_eq!(paths(&["--against", "parent"]), [json!("helper.ptl")]);
}

/// `interfere a b --json`'s verdict.
fn verdict(dir: &Path, a: &str, b: &str) -> Value {
    json_of(&ok(run(dir, &["session", "interfere", a, b, "--json"])))
}

#[test]
fn interfere_gives_each_verdict_class() {
    let t = project("impact-interfere");
    for s in ["x", "y", "callee", "caller", "three", "four", "helper2"] {
        start(&t.root, s, &[]);
    }
    // Independent: different files, nothing reaches the other.
    edit(&t.root, "helper2", "helper.ptl", "  1", "  5");
    edit(&t.root, "x", "t.ptl", "let x = 1", "let x = 10");
    let v = verdict(&t.root, "x", "helper2");
    assert_eq!(v["verdict"], "independent", "{v:#}");
    assert_eq!(v["auto_merge_safe"], true);
    assert_eq!(
        (v["a"].clone(), v["b"].clone()),
        (json!("x"), json!("helper2"))
    );
    // Textual only: neighbouring lines, separate meaning.
    edit(&t.root, "y", "t.ptl", "let y = 2", "let y = 20");
    let v = verdict(&t.root, "x", "y");
    assert_eq!(v["verdict"], "textual_only", "{v:#}");
    // Interacting: one changes what the other's change calls.
    edit(&t.root, "callee", "helper.ptl", "  1", "  5");
    edit(
        &t.root,
        "caller",
        "main.ptl",
        "print(helper.greet())",
        "print(helper.greet() * 2)",
    );
    let v = verdict(&t.root, "callee", "caller");
    assert_eq!(v["verdict"], "interacting", "{v:#}");
    // Conflicting: one literal, two values.
    edit(&t.root, "three", "t.ptl", "let x = 1", "let x = 3");
    edit(&t.root, "four", "t.ptl", "let x = 1", "let x = 4");
    let v = verdict(&t.root, "three", "four");
    assert_eq!(v["verdict"], "conflicting", "{v:#}");
    assert!(
        v["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "same_literal"),
        "{v:#}"
    );

    // Advice, not a gate: the human form says so and exits 0.
    let text = ok(run(&t.root, &["session", "interfere", "three", "four"]));
    assert!(text.contains("conflicting"), "{text}");
    assert!(text.contains("not a gate"), "{text}");
    let (_, err, code) = run(&t.root, &["session", "interfere", "three"]);
    assert_eq!(code, 1);
    assert!(err.contains("usage"), "{err}");
}

#[test]
fn merge_builds_a_new_session_and_records_conflicts() {
    let t = project("impact-merge");
    for s in ["x", "y", "h", "three", "four"] {
        start(&t.root, s, &[]);
    }
    // Neighbouring lines of one file, which a line merge alone refuses.
    edit(&t.root, "x", "t.ptl", "let x = 1", "let x = 10");
    edit(&t.root, "y", "t.ptl", "let y = 2", "let y = 20");
    edit(&t.root, "h", "helper.ptl", "  1", "  5");
    // Two sessions setting one value differently, in a file the commit
    // below leaves alone.
    let call = "print(helper.greet())";
    edit(
        &t.root,
        "three",
        "main.ptl",
        call,
        "print(helper.greet() + 3)",
    );
    edit(
        &t.root,
        "four",
        "main.ptl",
        call,
        "print(helper.greet() + 4)",
    );
    let out = ok(run(
        &t.root,
        &["session", "merge", "x", "y", "h", "--into", "xyh"],
    ));
    assert!(
        out.contains("merged x, y, h into new session `xyh`"),
        "{out}"
    );
    assert!(out.contains("textual overlap only"), "{out}");
    assert!(out.contains("session `xyh` @ rev"), "{out}");
    assert_eq!(
        ok(in_session(&t.root, "xyh", &["session", "cat", "t.ptl"])),
        "let x = 10\nlet y = 20\nprint(x)\nprint(y)\n"
    );
    assert_eq!(ok(in_session(&t.root, "xyh", &["run", "main.ptl"])), "5\n");
    // Never the disk, and the sources are left as they were.
    assert_eq!(
        t.read("t.ptl"),
        "let x = 1\nlet y = 2\nprint(x)\nprint(y)\n"
    );
    assert_eq!(
        ok(in_session(&t.root, "x", &["session", "cat", "t.ptl"])),
        "let x = 10\nlet y = 2\nprint(x)\nprint(y)\n"
    );
    // The merged session commits like any other.
    ok(in_session(&t.root, "xyh", &["session", "commit"]));
    assert_eq!(
        t.read("t.ptl"),
        "let x = 10\nlet y = 20\nprint(x)\nprint(y)\n"
    );

    // A conflict keeps the first version, is reported and stored, exit 1.
    let (out, _, code) = run(
        &t.root,
        &["session", "merge", "three", "four", "--into", "c", "--json"],
    );
    assert_eq!(code, 1, "{out}");
    let r = json_of(&out);
    assert_eq!(r["ok"], false);
    assert_eq!(r["conflicts"][0]["path"], "main.ptl");
    assert_eq!(r["conflicts"][0]["session"], "four");
    assert_eq!(r["interference"][0]["verdict"], "conflicting");
    assert_eq!(r["impact"]["session"], "c");
    assert_eq!(
        ok(in_session(&t.root, "c", &["session", "cat", "main.ptl"])),
        "import ./helper\nprint(helper.greet() + 3)\n"
    );
    let store = SessionStore::open(&t.root).unwrap();
    let stored = store
        .get_attachment("c", "merge", "conflicts")
        .unwrap()
        .unwrap();
    let stored = json_of(std::str::from_utf8(&stored.value).unwrap());
    assert_eq!(stored["sources"], json!(["three", "four"]));

    let (_, err, code) = run(&t.root, &["session", "merge", "x", "y", "--into", "c"]);
    assert_eq!(code, 1);
    assert!(err.contains("already exists"), "{err}");
    let (_, err, code) = run(&t.root, &["session", "merge", "x", "--into", "d"]);
    assert_eq!(code, 1);
    assert!(err.contains("at least two"), "{err}");
}

#[test]
fn commit_merges_a_stale_petal_file_declaration_by_declaration() {
    let t = project("impact-commit-merge");
    start(&t.root, "s", &[]);
    edit(&t.root, "s", "t.ptl", "let x = 1", "let x = 10");
    // The neighbouring line moves on disk: a line merge alone conflicts.
    t.write("t.ptl", "let x = 1\nlet y = 20\nprint(x)\nprint(y)\n");
    let status = json_of(&ok(in_session(
        &t.root,
        "s",
        &["session", "status", "--json"],
    )));
    assert_eq!(status["stale"], json!(["t.ptl"]));
    assert_eq!(status["conflicts"], json!([]), "{status:#}");
    ok(in_session(&t.root, "s", &["session", "commit"]));
    assert_eq!(
        t.read("t.ptl"),
        "let x = 10\nlet y = 20\nprint(x)\nprint(y)\n"
    );
}

/// One MCP `tools/call` against `petal mcp` started in `dir`.
fn mcp_call(dir: &Path, tool: &str, arguments: Value) -> (String, bool) {
    use std::io::Write;
    let mut child = petal()
        .arg("mcp")
        .current_dir(dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let call = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": tool, "arguments": arguments},
    });
    writeln!(child.stdin.take().unwrap(), "{call}").unwrap();
    let out = child.wait_with_output().unwrap();
    let response: Value = serde_json::from_slice(&out.stdout).unwrap();
    let result = &response["result"];
    (
        result["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        result["isError"] == true,
    )
}

#[test]
fn the_mcp_diff_and_interfere_tools() {
    let t = project("impact-mcp");
    start(&t.root, "a", &[]);
    start(&t.root, "b", &[]);
    edit(&t.root, "a", "t.ptl", "let x = 1", "let x = 3");
    edit(&t.root, "b", "t.ptl", "let x = 1", "let x = 4");
    let (text, err) = mcp_call(
        &t.root,
        "SessionDiff",
        json!({"session": "a", "level": "syntax"}),
    );
    assert!(!err, "{text}");
    let r = json_of(&text);
    assert_eq!(r["level"], "syntax");
    assert_eq!(r["files"][0]["change"], "values");
    let (text, err) = mcp_call(&t.root, "SessionInterfere", json!({"a": "a", "b": "b"}));
    assert!(!err, "{text}");
    assert_eq!(json_of(&text)["verdict"], "conflicting");
}

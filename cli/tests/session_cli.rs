//! `petal session` and `--session` / `PETAL_SESSION` end to end: the built
//! binary on a scratch project, checking what the session sees against what
//! the disk keeps. The store itself (merge, GC, attachments) is tested in
//! `core-sdk/petal-session`; the file layer in `core/tests/all/source_fs.rs`.

mod common;

use std::path::Path;

use common::{Tree, output, petal};
use serde_json::Value;

/// A project: a `petal.toml`, `main.ptl` importing `./helper`.
fn project(tag: &str) -> Tree {
    let t = Tree::new(tag);
    t.write("petal.toml", "[package]\nname = \"proj\"\n");
    t.write("main.ptl", "import ./helper\nprint(helper.greet())\n");
    t.write("helper.ptl", "pub fn greet()\n  \"hi\"\n");
    t
}

/// `petal <args>` in `dir` with no session in the environment.
fn run(dir: &Path, args: &[&str]) -> (String, String, i32) {
    output(petal().args(args).current_dir(dir))
}

/// `petal --session <s> <args>` in `dir`.
fn in_session(dir: &Path, s: &str, args: &[&str]) -> (String, String, i32) {
    let mut argv = vec!["--session", s];
    argv.extend_from_slice(args);
    run(dir, &argv)
}

/// Run and require success; the stdout.
fn ok(result: (String, String, i32)) -> String {
    let (out, err, code) = result;
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    out
}

fn start(dir: &Path, name: &str, extra: &[&str]) {
    let mut argv = vec!["session", "start", name];
    argv.extend_from_slice(extra);
    let out = ok(run(dir, &argv));
    assert_eq!(out, format!("export PETAL_SESSION={name}\n"));
}

#[test]
fn start_cat_write_edit_rm_and_the_edit_tool_errors() {
    let t = project("sess-basic");
    start(&t.root, "s", &["--purpose", "try hello"]);
    assert_eq!(
        ok(in_session(&t.root, "s", &["session", "cat", "helper.ptl"])),
        t.read("helper.ptl")
    );

    ok(in_session(
        &t.root,
        "s",
        &[
            "session",
            "edit",
            "helper.ptl",
            "--old",
            "\"hi\"",
            "--new",
            "\"hello\"",
        ],
    ));
    assert_eq!(
        ok(in_session(&t.root, "s", &["session", "cat", "helper.ptl"])),
        "pub fn greet()\n  \"hello\"\n"
    );
    // The disk never moved.
    assert_eq!(t.read("helper.ptl"), "pub fn greet()\n  \"hi\"\n");

    // Like an exact-match Edit tool: missing text and ambiguous text fail.
    let (_, err, code) = in_session(
        &t.root,
        "s",
        &[
            "session",
            "edit",
            "helper.ptl",
            "--old",
            "nope",
            "--new",
            "x",
        ],
    );
    assert_eq!(code, 1);
    assert!(err.contains("not found"), "{err}");
    t.write("two.ptl", "let a = 1\nlet b = 1\n");
    let (_, err, code) = in_session(
        &t.root,
        "s",
        &["session", "edit", "two.ptl", "--old", "= 1", "--new", "= 2"],
    );
    assert_eq!(code, 1);
    assert!(err.contains('2'), "{err}");
    ok(in_session(
        &t.root,
        "s",
        &[
            "session",
            "edit",
            "two.ptl",
            "--old",
            "= 1",
            "--new",
            "= 2",
            "--replace-all",
        ],
    ));
    assert_eq!(
        ok(in_session(&t.root, "s", &["session", "cat", "two.ptl"])),
        "let a = 2\nlet b = 2\n"
    );

    // write from --content and from stdin; any file, not only Petal source.
    ok(in_session(
        &t.root,
        "s",
        &[
            "session",
            "write",
            "notes/todo.md",
            "--content",
            "- try it\n",
        ],
    ));
    let mut cmd = petal();
    cmd.args(["--session", "s", "session", "write", "data.txt"])
        .current_dir(&t.root);
    cmd.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    {
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"from stdin\n")
            .unwrap();
    }
    assert!(child.wait().unwrap().success());
    assert_eq!(
        ok(in_session(&t.root, "s", &["session", "cat", "data.txt"])),
        "from stdin\n"
    );
    assert!(!t.dir("notes").exists() && !t.dir("data.txt").exists());
    let ls = ok(in_session(&t.root, "s", &["session", "ls"]));
    assert!(
        ls.contains("notes/\n") && ls.contains("data.txt\n") && !ls.contains(".petal"),
        "{ls}"
    );

    ok(in_session(&t.root, "s", &["session", "rm", "two.ptl"]));
    let (_, _, code) = in_session(&t.root, "s", &["session", "cat", "two.ptl"]);
    assert_eq!(code, 1);
    assert!(t.dir("two.ptl").exists());

    // log and undo.
    let log = ok(in_session(&t.root, "s", &["session", "log"]));
    assert!(
        log.contains("session edit") && log.contains("session rm"),
        "{log}"
    );
    ok(in_session(&t.root, "s", &["session", "undo"]));
    assert_eq!(
        ok(in_session(&t.root, "s", &["session", "cat", "two.ptl"])),
        "let a = 2\nlet b = 2\n"
    );

    let list: Value =
        serde_json::from_str(&ok(run(&t.root, &["session", "list", "--json"]))).unwrap();
    assert_eq!(list["sessions"][0]["name"], "s");
    assert_eq!(list["sessions"][0]["purpose"], "try hello");
}

#[test]
fn commands_under_the_flag_or_the_variable_see_the_overlay_and_say_so() {
    let t = project("sess-view");
    start(&t.root, "s", &[]);
    ok(in_session(
        &t.root,
        "s",
        &[
            "session",
            "edit",
            "helper.ptl",
            "--old",
            "\"hi\"",
            "--new",
            "\"hello\"",
        ],
    ));

    let (out, err, code) = in_session(&t.root, "s", &["run", "main.ptl"]);
    assert_eq!((out.as_str(), code), ("hello\n", 0));
    assert!(
        err.starts_with("session: s @ rev 1, 1 file overlaid"),
        "{err}"
    );
    // The shorthand, and the variable instead of the flag.
    let (out, _, _) = output(
        petal()
            .arg("main.ptl")
            .current_dir(&t.root)
            .env("PETAL_SESSION", "s"),
    );
    assert_eq!(out, "hello\n");
    // Without a session: the disk.
    assert_eq!(
        run(&t.root, &["main.ptl"]),
        ("hi\n".to_string(), String::new(), 0)
    );

    // `--json` outputs carry the session.
    let lint: Value = serde_json::from_str(&ok(in_session(
        &t.root,
        "s",
        &["lint", "--json", "main.ptl"],
    )))
    .unwrap();
    assert_eq!(lint["session"]["name"], "s");
    assert_eq!(lint["session"]["rev"], 1);
    let shown: Value = serde_json::from_str(&ok(in_session(
        &t.root,
        "s",
        &["show", "ast", "--json", "helper.ptl"],
    )))
    .unwrap();
    assert!(shown.to_string().contains("hello"), "{shown}");
    let plain: Value =
        serde_json::from_str(&ok(run(&t.root, &["lint", "--json", "main.ptl"]))).unwrap();
    assert!(plain.get("session").is_none());

    // The flag wins over the variable.
    start(&t.root, "other", &[]);
    let (out, err, _) = output(
        petal()
            .args(["--session", "other", "main.ptl"])
            .current_dir(&t.root)
            .env("PETAL_SESSION", "s"),
    );
    assert_eq!(out, "hi\n");
    assert!(err.starts_with("session: other"), "{err}");

    // An unknown session is an error, and nothing runs.
    let (out, err, code) = in_session(&t.root, "nope", &["run", "main.ptl"]);
    assert_eq!((out.as_str(), code), ("", 1));
    assert!(
        err.contains("no session named `nope`") && err.contains("petal session start nope"),
        "{err}"
    );
}

#[test]
fn a_module_that_exists_only_in_the_session_is_importable() {
    let t = project("sess-newmod");
    start(&t.root, "s", &[]);
    ok(in_session(
        &t.root,
        "s",
        &[
            "session",
            "write",
            "lib/extra.ptl",
            "--content",
            "pub fn more()\n  42\n",
        ],
    ));
    ok(in_session(
        &t.root,
        "s",
        &[
            "session",
            "write",
            "uses.ptl",
            "--content",
            "import ./lib/extra\nprint(extra.more())\n",
        ],
    ));
    assert_eq!(ok(in_session(&t.root, "s", &["run", "uses.ptl"])), "42\n");
    ok(in_session(&t.root, "s", &["lint", "uses.ptl"]));
    assert!(!t.dir("lib").exists() && !t.dir("uses.ptl").exists());
}

#[test]
fn a_runs_own_file_io_goes_through_the_session() {
    // `--state-storage <file>` is the file `petal run` itself reads and
    // writes while it runs: under a session it lands in the overlay.
    let t = project("sess-runtime-io");
    t.write("counter.ptl", "state hits = 0\nhits += 1\nprint(hits)\n");
    start(&t.root, "s", &[]);
    for want in ["1\n", "2\n"] {
        assert_eq!(
            ok(in_session(
                &t.root,
                "s",
                &["run", "--state-storage", "s.json", "counter.ptl"]
            )),
            want
        );
    }
    assert!(!t.dir("s.json").exists());
    let saved: Value =
        serde_json::from_str(&ok(in_session(&t.root, "s", &["session", "cat", "s.json"]))).unwrap();
    assert_eq!(saved["slots"][0]["value"], 2);
    // A state file that exists only on disk is read through the session too.
    t.write("disk.json", &serde_json::to_string(&saved).unwrap());
    assert_eq!(
        ok(in_session(
            &t.root,
            "s",
            &["run", "--state-storage", "disk.json", "counter.ptl"]
        )),
        "3\n"
    );
    assert_eq!(
        serde_json::from_str::<Value>(&t.read("disk.json")).unwrap()["slots"][0]["value"],
        2
    );
}

#[test]
fn rewriting_commands_write_into_the_overlay_only() {
    let t = project("sess-fmt");
    let ugly = "let x=1\nprint( x )\n";
    t.write("ugly.ptl", ugly);
    t.write("old.ptl", ugly);
    start(&t.root, "s", &[]);
    ok(in_session(&t.root, "s", &["fmt", "ugly.ptl"]));
    assert_eq!(t.read("ugly.ptl"), ugly);
    assert_eq!(
        ok(in_session(&t.root, "s", &["session", "cat", "ugly.ptl"])),
        "let x = 1\nprint(x)\n"
    );
    // `fmt --check` reads the session's (formatted) file.
    ok(in_session(&t.root, "s", &["fmt", "--check", "ugly.ptl"]));
    let (_, _, code) = run(&t.root, &["fmt", "--check", "ugly.ptl"]);
    assert_eq!(code, 1);
    // A directory walk finds files that exist only in the session.
    ok(in_session(
        &t.root,
        "s",
        &["session", "write", "sub/new.ptl", "--content", ugly],
    ));
    ok(in_session(&t.root, "s", &["fmt", "sub"]));
    assert_eq!(
        ok(in_session(&t.root, "s", &["session", "cat", "sub/new.ptl"])),
        "let x = 1\nprint(x)\n"
    );
    let log = ok(in_session(&t.root, "s", &["session", "log"]));
    assert!(log.contains("fmt"), "{log}");
    // `lint --fix` and `migrate` too.
    t.write("fixme.ptl", "var n = 1\nprint(n)\n");
    ok(in_session(&t.root, "s", &["lint", "--fix", "fixme.ptl"]));
    assert_eq!(t.read("fixme.ptl"), "var n = 1\nprint(n)\n");
    assert_eq!(
        ok(in_session(&t.root, "s", &["session", "cat", "fixme.ptl"])),
        "let n = 1\nprint(n)\n"
    );
    t.write("mig.ptl", "// note\nprint(1)\n");
    ok(in_session(&t.root, "s", &["migrate", "mig.ptl"]));
    assert_eq!(t.read("mig.ptl"), "// note\nprint(1)\n");
    assert_eq!(
        ok(in_session(&t.root, "s", &["session", "cat", "mig.ptl"])),
        "# note\nprint(1)\n"
    );
}

#[test]
fn two_sessions_at_once_do_not_cross_talk() {
    let t = project("sess-concurrent");
    start(&t.root, "a", &[]);
    start(&t.root, "b", &[]);
    let root = t.root.clone();
    let worker = |name: &'static str| {
        let root = root.clone();
        std::thread::spawn(move || {
            for i in 0..8 {
                let text = format!("pub fn greet()\n  \"{name}{i}\"\n");
                ok(in_session(
                    &root,
                    name,
                    &["session", "write", "helper.ptl", "--content", &text],
                ));
                assert_eq!(
                    ok(in_session(&root, name, &["run", "main.ptl"])),
                    format!("{name}{i}\n")
                );
            }
        })
    };
    let (ta, tb) = (worker("a"), worker("b"));
    ta.join().unwrap();
    tb.join().unwrap();
    assert_eq!(ok(in_session(&t.root, "a", &["run", "main.ptl"])), "a7\n");
    assert_eq!(ok(in_session(&t.root, "b", &["run", "main.ptl"])), "b7\n");
    assert_eq!(t.read("helper.ptl"), "pub fn greet()\n  \"hi\"\n");
}

#[test]
fn a_frozen_session_keeps_its_snapshot_and_a_live_one_follows_the_disk() {
    let t = project("sess-freeze");
    start(&t.root, "frozen", &["--freeze"]);
    start(&t.root, "live", &[]);
    t.write("helper.ptl", "pub fn greet()\n  \"moved\"\n");
    assert_eq!(
        ok(in_session(&t.root, "frozen", &["run", "main.ptl"])),
        "hi\n"
    );
    assert_eq!(
        ok(in_session(&t.root, "live", &["run", "main.ptl"])),
        "moved\n"
    );
    let status: Value = serde_json::from_str(&ok(in_session(
        &t.root,
        "frozen",
        &["session", "status", "--json"],
    )))
    .unwrap();
    assert_eq!(status["frozen"], true);
}

#[test]
fn a_fork_starts_from_its_parent_and_then_goes_its_own_way() {
    let t = project("sess-fork");
    start(&t.root, "parent", &[]);
    ok(in_session(
        &t.root,
        "parent",
        &[
            "session",
            "edit",
            "helper.ptl",
            "--old",
            "\"hi\"",
            "--new",
            "\"p\"",
        ],
    ));
    start(&t.root, "child", &["--from", "parent"]);
    assert_eq!(
        ok(in_session(&t.root, "child", &["run", "main.ptl"])),
        "p\n"
    );
    ok(in_session(
        &t.root,
        "child",
        &[
            "session",
            "edit",
            "helper.ptl",
            "--old",
            "\"p\"",
            "--new",
            "\"c\"",
        ],
    ));
    assert_eq!(
        ok(in_session(&t.root, "child", &["run", "main.ptl"])),
        "c\n"
    );
    assert_eq!(
        ok(in_session(&t.root, "parent", &["run", "main.ptl"])),
        "p\n"
    );
    let list: Value =
        serde_json::from_str(&ok(run(&t.root, &["session", "list", "--json"]))).unwrap();
    assert_eq!(list["sessions"][1]["parent"], "parent");
}

#[test]
fn commit_writes_the_disk_reports_the_paths_and_a_failed_gate_writes_nothing() {
    let t = project("sess-commit");
    start(&t.root, "s", &[]);
    ok(in_session(
        &t.root,
        "s",
        &[
            "session",
            "edit",
            "helper.ptl",
            "--old",
            "\"hi\"",
            "--new",
            "\"hello\"",
        ],
    ));
    ok(in_session(
        &t.root,
        "s",
        &["session", "write", "docs/notes.md", "--content", "notes\n"],
    ));

    let dry: Value = serde_json::from_str(&ok(in_session(
        &t.root,
        "s",
        &["session", "commit", "--dry-run", "--json"],
    )))
    .unwrap();
    assert_eq!(dry["dry_run"], true);
    assert_eq!(t.read("helper.ptl"), "pub fn greet()\n  \"hi\"\n");

    let report: Value = serde_json::from_str(&ok(in_session(
        &t.root,
        "s",
        &["session", "commit", "--json"],
    )))
    .unwrap();
    assert_eq!(report["ok"], true);
    let mut written: Vec<&str> = report["written"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    written.sort();
    assert_eq!(written, ["docs/notes.md", "helper.ptl"]);
    assert_eq!(t.read("helper.ptl"), "pub fn greet()\n  \"hello\"\n");
    assert_eq!(t.read("docs/notes.md"), "notes\n");
    assert_eq!(run(&t.root, &["main.ptl"]).0, "hello\n");

    // A change that does not compile stops at the gate.
    start(&t.root, "bad", &[]);
    ok(in_session(
        &t.root,
        "bad",
        &[
            "session",
            "write",
            "helper.ptl",
            "--content",
            "pub fn greet()\n  nope_fn(1)\n",
        ],
    ));
    let (_, err, code) = in_session(&t.root, "bad", &["session", "commit"]);
    assert_eq!(code, 1);
    assert!(
        err.contains("gate failed") && err.contains("nope_fn"),
        "{err}"
    );
    assert_eq!(t.read("helper.ptl"), "pub fn greet()\n  \"hello\"\n");
}

#[test]
fn a_stale_file_is_reported_and_rebased_onto_the_disk() {
    let t = Tree::new("sess-stale");
    t.write("petal.toml", "[package]\nname = \"proj\"\n");
    t.write(
        "a.ptl",
        "let a = 1\nlet b = 2\nlet c = 3\nlet d = 4\nprint(a + b + c + d)\n",
    );
    start(&t.root, "s", &[]);
    ok(in_session(
        &t.root,
        "s",
        &[
            "session",
            "edit",
            "a.ptl",
            "--old",
            "let a = 1",
            "--new",
            "let a = 10",
        ],
    ));
    // Someone else changes another line on disk.
    t.write(
        "a.ptl",
        "let a = 1\nlet b = 2\nlet c = 3\nlet d = 40\nprint(a + b + c + d)\n",
    );
    let status: Value = serde_json::from_str(&ok(in_session(
        &t.root,
        "s",
        &["session", "status", "--json"],
    )))
    .unwrap();
    assert_eq!(status["stale"], serde_json::json!(["a.ptl"]));
    assert_eq!(status["conflicts"], serde_json::json!([]));

    ok(in_session(&t.root, "s", &["session", "rebase"]));
    assert_eq!(ok(in_session(&t.root, "s", &["run", "a.ptl"])), "55\n");
    let status: Value = serde_json::from_str(&ok(in_session(
        &t.root,
        "s",
        &["session", "status", "--json"],
    )))
    .unwrap();
    assert_eq!(status["stale"], serde_json::json!([]));
    ok(in_session(&t.root, "s", &["session", "commit"]));
    assert_eq!(run(&t.root, &["a.ptl"]).0, "55\n");
}

#[test]
fn session_state_saves_forks_freezes_and_replays() {
    let t = Tree::new("sess-state");
    t.write("petal.toml", "[package]\nname = \"proj\"\n");
    t.write("counter.ptl", "state hits = 0\nhits += 1\nprint(hits)\n");
    // A session with no code changes at all, used for its state.
    start(&t.root, "s", &[]);
    for want in ["1\n", "2\n"] {
        let (out, err, code) = in_session(&t.root, "s", &["run", "counter.ptl"]);
        assert_eq!((out.as_str(), code), (want, 0));
        assert!(!err.contains("warning"), "{err}");
    }
    // A named state is separate from the default one.
    assert_eq!(
        ok(in_session(
            &t.root,
            "s",
            &["run", "--state", "alt", "counter.ptl"]
        )),
        "1\n"
    );
    // --no-state runs from the initial values and saves nothing.
    assert_eq!(
        ok(in_session(
            &t.root,
            "s",
            &["run", "--no-state", "counter.ptl"]
        )),
        "1\n"
    );
    assert_eq!(ok(in_session(&t.root, "s", &["run", "counter.ptl"])), "3\n");

    let list = ok(in_session(&t.root, "s", &["session", "state", "list"]));
    assert!(list.contains("default") && list.contains("alt"), "{list}");

    // fork + freeze = a checkpoint every run replays from.
    ok(in_session(
        &t.root,
        "s",
        &[
            "session",
            "state",
            "fork",
            "default",
            "checkpoint",
            "--freeze",
        ],
    ));
    for _ in 0..2 {
        let (out, err, _) = in_session(
            &t.root,
            "s",
            &["run", "--state", "checkpoint", "counter.ptl"],
        );
        assert_eq!(out, "4\n");
        assert!(err.contains("frozen"), "{err}");
    }
    ok(in_session(
        &t.root,
        "s",
        &["session", "state", "unfreeze", "checkpoint"],
    ));
    assert_eq!(
        ok(in_session(
            &t.root,
            "s",
            &["run", "--state", "checkpoint", "counter.ptl"]
        )),
        "4\n"
    );
    assert_eq!(
        ok(in_session(
            &t.root,
            "s",
            &["run", "--state", "checkpoint", "counter.ptl"]
        )),
        "5\n"
    );

    // export / save move a state between the session and a file.
    let file = t.dir("exported.json");
    ok(in_session(
        &t.root,
        "s",
        &[
            "session",
            "state",
            "export",
            "default",
            "--to",
            file.to_str().unwrap(),
        ],
    ));
    assert_eq!(
        run(
            &t.root,
            &["run", "--state-storage", "exported.json", "counter.ptl"]
        )
        .0,
        "4\n"
    );
    ok(in_session(
        &t.root,
        "s",
        &[
            "session",
            "state",
            "save",
            "imported",
            "--from-file",
            "exported.json",
        ],
    ));
    assert_eq!(
        ok(in_session(
            &t.root,
            "s",
            &["run", "--state", "imported", "counter.ptl"]
        )),
        "5\n"
    );

    // Another session (or a fork of this one) has its own state.
    start(&t.root, "other", &[]);
    assert_eq!(
        ok(in_session(&t.root, "other", &["run", "counter.ptl"])),
        "1\n"
    );
    start(&t.root, "child", &["--from", "s"]);
    assert_eq!(
        ok(in_session(&t.root, "child", &["run", "counter.ptl"])),
        "4\n"
    );

    ok(in_session(&t.root, "s", &["session", "state", "rm", "alt"]));
    let (_, _, code) = in_session(&t.root, "s", &["session", "state", "show", "alt"]);
    assert_eq!(code, 1);

    // --state without a session is refused.
    let (_, err, code) = run(&t.root, &["run", "--state", "x", "counter.ptl"]);
    assert_eq!(code, 1);
    assert!(
        err.contains("--state names a state kept in a session"),
        "{err}"
    );
}

#[test]
fn materialize_abandon_and_gc() {
    let t = project("sess-gc");
    t.write(
        "petal.toml",
        "[package]\nname = \"proj\"\n\n[sessions]\ngc_blob_days = 3\n",
    );
    start(&t.root, "s", &[]);
    ok(in_session(
        &t.root,
        "s",
        &[
            "session",
            "edit",
            "helper.ptl",
            "--old",
            "\"hi\"",
            "--new",
            "\"m\"",
        ],
    ));
    let to = t.dir("../sess-gc-out");
    let _ = std::fs::remove_dir_all(&to);
    let printed = ok(in_session(
        &t.root,
        "s",
        &["session", "materialize", "--to", to.to_str().unwrap()],
    ));
    assert_eq!(printed.trim(), to.to_str().unwrap());
    assert_eq!(
        std::fs::read_to_string(to.join("helper.ptl")).unwrap(),
        "pub fn greet()\n  \"m\"\n"
    );
    assert_eq!(
        std::fs::read_to_string(to.join("main.ptl")).unwrap(),
        t.read("main.ptl")
    );
    let _ = std::fs::remove_dir_all(&to);

    ok(run(&t.root, &["session", "abandon", "s"]));
    let gc: Value = serde_json::from_str(&ok(run(&t.root, &["session", "gc", "--json"]))).unwrap();
    assert_eq!(gc["blob_days"], 3);
    let gc: Value = serde_json::from_str(&ok(run(
        &t.root,
        &["session", "gc", "--blob-days", "0", "--json"],
    )))
    .unwrap();
    assert_eq!(gc["blob_days"], 0);
    assert_eq!(gc["sessions_swept"], serde_json::json!(["s"]));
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
    let call = serde_json::json!({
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
fn the_mcp_session_tools_and_the_session_argument() {
    let t = project("sess-mcp");
    let (text, err) = mcp_call(&t.root, "SessionStart", serde_json::json!({"name": "m"}));
    assert!(!err, "{text}");
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap()["owner"],
        "mcp"
    );
    let (text, err) = mcp_call(
        &t.root,
        "SessionEdit",
        serde_json::json!({"session": "m", "path": "helper.ptl", "old": "\"hi\"", "new": "\"mcp\""}),
    );
    assert!(!err, "{text}");
    let (text, err) = mcp_call(
        &t.root,
        "SessionEdit",
        serde_json::json!({"session": "m", "path": "helper.ptl", "old": "absent", "new": "x"}),
    );
    assert!(err && text.contains("not found"), "{text}");
    let (text, _) = mcp_call(
        &t.root,
        "SessionRead",
        serde_json::json!({"session": "m", "path": "helper.ptl"}),
    );
    assert_eq!(text, "pub fn greet()\n  \"mcp\"\n");
    mcp_call(
        &t.root,
        "SessionWrite",
        serde_json::json!({"session": "m", "path": "new.ptl", "content": "print(1)\n"}),
    );
    let (text, _) = mcp_call(
        &t.root,
        "SessionStatus",
        serde_json::json!({"session": "m"}),
    );
    let status: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(status["files"].as_array().unwrap().len(), 2);
    // A snippet tool in the session: its --json output says so.
    let (text, err) = mcp_call(
        &t.root,
        "LintSnippet",
        serde_json::json!({"code": "print(1)", "session": "m"}),
    );
    assert!(!err, "{text}");
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap()["session"]["name"],
        "m"
    );
    let (text, err) = mcp_call(
        &t.root,
        "SessionCommit",
        serde_json::json!({"session": "m"}),
    );
    assert!(!err, "{text}");
    assert_eq!(t.read("helper.ptl"), "pub fn greet()\n  \"mcp\"\n");
    assert_eq!(t.read("new.ptl"), "print(1)\n");
}

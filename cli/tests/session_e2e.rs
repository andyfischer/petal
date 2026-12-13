//! The sessions feature end to end, the way agents use it: several sessions
//! on one checkout at once, edited through `petal session edit` and through
//! the Claude Code redirect hook, inspected, compared, merged and committed;
//! sessions used only for runtime state; and frozen against live sessions.
//!
//! The per-command tests live in `session_cli.rs`, `session_hook.rs` and
//! `session_impact_cli.rs`. These tests chain the commands so a seam between
//! them (a hook edit the diff cannot see, a merge the commit gate rejects)
//! fails here. Every `petal` here runs with a fake `git` first on `PATH` that
//! leaves a marker when called: Petal must never call git itself.

mod common;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use common::{Tree, output, petal};
use serde_json::{Value, json};

/// A project with two modules that two agents can change independently.
fn project(tag: &str) -> Tree {
    let t = Tree::new(tag);
    t.write("petal.toml", "[package]\nname = \"ballgame\"\n");
    t.write(
        "main.ptl",
        "import ./physics\nimport ./render\nprint(render.label())\nprint(physics.gravity())\n",
    );
    t.write("physics.ptl", "pub fn gravity()\n  10\n");
    t.write("render.ptl", "pub fn label()\n  \"ball\"\n");
    t.write("assets/notes.txt", "not petal\n");
    install_fake_git(&t);
    t
}

/// A `git` that records that it ran, under `<root>/.fakebin` (skipped by
/// [`disk`] so the marker check stays separate).
fn install_fake_git(t: &Tree) {
    let bin = t.dir(".fakebin");
    std::fs::create_dir_all(&bin).unwrap();
    let git = bin.join("git");
    std::fs::write(
        &git,
        format!(
            "#!/bin/sh\necho \"$@\" >> '{}'\nexit 0\n",
            git_marker(t).display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn git_marker(t: &Tree) -> PathBuf {
    t.dir(".fakebin/git-was-called")
}

fn assert_git_never_called(t: &Tree) {
    let marker = git_marker(t);
    assert!(
        !marker.exists(),
        "petal invoked git: {}",
        std::fs::read_to_string(&marker).unwrap_or_default()
    );
}

/// `petal` in `dir`, with the fake git first on `PATH` and `session` (if
/// any) in `PETAL_SESSION`, as an agent's shell would have it.
fn cmd(dir: &Path, session: Option<&str>) -> Command {
    let mut c = petal();
    let path = std::env::var("PATH").unwrap_or_default();
    c.current_dir(dir)
        .env("PATH", format!("{}:{path}", dir.join(".fakebin").display()));
    if let Some(s) = session {
        c.env("PETAL_SESSION", s);
    }
    c
}

fn run(dir: &Path, session: Option<&str>, args: &[&str]) -> (String, String, i32) {
    output(cmd(dir, session).args(args))
}

fn ok(result: (String, String, i32)) -> String {
    let (out, err, code) = result;
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    out
}

fn json_of(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("{e}: {text}"))
}

/// Every file under the project except the store and the fake git: what an
/// agent would see with `ls -R` and `cat`.
fn disk(t: &Tree) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if rel == ".petal" || rel == ".fakebin" {
                continue;
            }
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                out.insert(rel, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(&t.root, &t.root, &mut out);
    out
}

/// Feed one Claude Code PreToolUse payload to `petal session hook`.
fn hook(dir: &Path, session: &str, tool: &str, input: Value) -> Value {
    let payload = json!({
        "session_id": "e2e",
        "hook_event_name": "PreToolUse",
        "cwd": dir.display().to_string(),
        "tool_name": tool,
        "tool_input": input,
    });
    let mut child = cmd(dir, Some(session))
        .args(["session", "hook"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    json_of(&stdout)
}

#[test]
fn two_agents_edit_inspect_merge_and_commit_without_touching_git() {
    let t = project("e2e-agents");
    let before = disk(&t);
    for s in ["a", "b"] {
        let out = ok(run(&t.root, None, &["session", "start", s]));
        assert_eq!(out, format!("export PETAL_SESSION={s}\n"));
    }

    // Two agents at once, in separate processes, each knowing only its
    // PETAL_SESSION. Agent a uses the session CLI; agent b edits with
    // Claude Code's own tools, which the hook redirects.
    let root = t.root.clone();
    let agent_a = std::thread::spawn(move || {
        ok(run(
            &root,
            Some("a"),
            &[
                "session",
                "edit",
                "physics.ptl",
                "--old",
                "  10",
                "--new",
                "  20",
            ],
        ));
        ok(run(&root, Some("a"), &["run", "main.ptl"]))
    });
    let root = t.root.clone();
    let agent_b = std::thread::spawn(move || {
        let file = root.join("render.ptl").display().to_string();
        let d = hook(
            &root,
            "b",
            "Edit",
            json!({"file_path": file, "old_string": "\"ball\"", "new_string": "\"orb\""}),
        );
        let h = &d["hookSpecificOutput"];
        assert_eq!(h["permissionDecision"], "deny", "{d}");
        let reason = h["permissionDecisionReason"].as_str().unwrap();
        assert!(reason.contains("redirected into Petal session"), "{reason}");
        // A later Read of the file comes back with the session's text.
        let d = hook(&root, "b", "Read", json!({"file_path": file}));
        let reason = d["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(reason.contains("\"orb\""), "{reason}");
        ok(run(&root, Some("b"), &["run", "main.ptl"]))
    });
    assert_eq!(agent_a.join().unwrap(), "ball\n20\n");
    assert_eq!(agent_b.join().unwrap(), "orb\n10\n");

    // Each session's lint sees that session's code: a broken call that
    // exists only in a's overlay fails a's lint and nobody else's.
    ok(run(&t.root, Some("a"), &["lint", "."]));
    ok(run(&t.root, Some("b"), &["lint", "."]));
    ok(run(
        &t.root,
        Some("a"),
        &[
            "session",
            "write",
            "scratch.ptl",
            "--content",
            "print(nowhere())\n",
        ],
    ));
    let (_, err, code) = run(&t.root, Some("a"), &["lint", "scratch.ptl"]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("nowhere"), "{err}");
    let (_, _, code) = run(&t.root, Some("b"), &["lint", "scratch.ptl"]);
    assert_ne!(code, 0, "b must not see a's scratch file");
    ok(run(&t.root, Some("a"), &["session", "rm", "scratch.ptl"]));

    // Nothing reached the disk; the plain view is the original program.
    assert_eq!(disk(&t), before);
    assert_eq!(ok(run(&t.root, None, &["run", "main.ptl"])), "ball\n10\n");

    // Each diff names its own file and value change.
    let da = json_of(&ok(run(&t.root, Some("a"), &["session", "diff", "--json"])));
    let db = json_of(&ok(run(&t.root, None, &["session", "diff", "b", "--json"])));
    let paths = |r: &Value| -> Vec<String> {
        r["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["path"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(paths(&da), ["physics.ptl"], "{da:#}");
    assert_eq!(paths(&db), ["render.ptl"], "{db:#}");
    assert_eq!(da["files"][0]["values"][0]["new"], 20, "{da:#}");

    let v = json_of(&ok(run(
        &t.root,
        None,
        &["session", "interfere", "a", "b", "--json"],
    )));
    assert_eq!(v["verdict"], "independent", "{v:#}");
    assert_eq!(v["auto_merge_safe"], true, "{v:#}");

    let m = json_of(&ok(run(
        &t.root,
        None,
        &["session", "merge", "a", "b", "--into", "c", "--json"],
    )));
    assert_eq!(m["ok"], true, "{m:#}");
    assert_eq!(
        ok(run(&t.root, Some("c"), &["run", "main.ptl"])),
        "orb\n20\n"
    );
    assert_eq!(disk(&t), before, "merge must not write the disk");

    // Commit writes both changes and lists them for the agent to stage.
    let r = json_of(&ok(run(
        &t.root,
        Some("c"),
        &["session", "commit", "--json"],
    )));
    assert_eq!(r["ok"], true, "{r:#}");
    let mut written: Vec<&str> = r["written"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap())
        .collect();
    written.sort();
    assert_eq!(written, ["physics.ptl", "render.ptl"], "{r:#}");
    assert_eq!(ok(run(&t.root, None, &["run", "main.ptl"])), "orb\n20\n");
    assert_eq!(t.read("physics.ptl"), "pub fn gravity()\n  20\n");
    assert_eq!(t.read("render.ptl"), "pub fn label()\n  \"orb\"\n");
    let mut after = disk(&t);
    after.remove("physics.ptl");
    after.remove("render.ptl");
    let mut untouched = before.clone();
    untouched.remove("physics.ptl");
    untouched.remove("render.ptl");
    assert_eq!(after, untouched, "commit wrote files it did not report");

    // The sources now agree with the disk.
    let s = json_of(&ok(run(
        &t.root,
        Some("a"),
        &["session", "status", "--json"],
    )));
    assert_eq!(s["conflicts"], json!([]), "{s:#}");

    assert_git_never_called(&t);
}

#[test]
fn a_session_used_only_for_state_never_touches_the_projects_state_file() {
    let t = Tree::new("e2e-state");
    install_fake_git(&t);
    t.write("petal.toml", "[package]\nname = \"counter\"\n");
    t.write("counter.ptl", "state hits = 0\nhits += 1\nprint(hits)\n");
    // The project keeps its own state file, written outside any session.
    assert_eq!(
        ok(run(
            &t.root,
            None,
            &["run", "--state-storage", "state.json", "counter.ptl"]
        )),
        "1\n"
    );
    let before = disk(&t);

    ok(run(&t.root, None, &["session", "start", "s"]));
    // No code changes: the session's own state persists between runs.
    assert_eq!(ok(run(&t.root, Some("s"), &["run", "counter.ptl"])), "1\n");
    assert_eq!(ok(run(&t.root, Some("s"), &["run", "counter.ptl"])), "2\n");
    // The project's state file, read through the session, starts from the
    // disk copy and is then saved into the overlay, not the disk.
    for want in ["2\n", "3\n"] {
        assert_eq!(
            ok(run(
                &t.root,
                Some("s"),
                &["run", "--state-storage", "state.json", "counter.ptl"]
            )),
            want
        );
    }
    assert_eq!(disk(&t), before);

    // Fork the session state into a frozen checkpoint: every run replays
    // from it and produces the same output.
    ok(run(
        &t.root,
        Some("s"),
        &["session", "state", "fork", "default", "snap", "--freeze"],
    ));
    let replay = |n: usize| -> Vec<String> {
        (0..n)
            .map(|_| {
                ok(run(
                    &t.root,
                    Some("s"),
                    &["run", "--state", "snap", "counter.ptl"],
                ))
            })
            .collect()
    };
    assert_eq!(replay(2), ["3\n", "3\n"]);
    let shown = ok(run(
        &t.root,
        Some("s"),
        &["session", "state", "show", "snap"],
    ));
    assert_eq!(
        shown,
        ok(run(
            &t.root,
            Some("s"),
            &["session", "state", "show", "snap"]
        ))
    );
    // The live state moved on independently of the checkpoint.
    assert_eq!(ok(run(&t.root, Some("s"), &["run", "counter.ptl"])), "3\n");
    assert_eq!(replay(1), ["3\n"]);

    // A forked session carries the state and the checkpoint.
    ok(run(
        &t.root,
        None,
        &["session", "start", "s2", "--from", "s"],
    ));
    assert_eq!(
        ok(run(
            &t.root,
            Some("s2"),
            &["run", "--state", "snap", "counter.ptl"]
        )),
        "3\n"
    );

    assert_eq!(disk(&t), before, "a state-only session wrote the disk");
    assert_eq!(
        ok(run(
            &t.root,
            None,
            &["run", "--state-storage", "state.json", "counter.ptl"]
        )),
        "2\n",
        "the project's own state file kept its pre-session value"
    );
    assert_git_never_called(&t);
}

#[test]
fn a_frozen_session_ignores_disk_edits_that_a_live_one_follows() {
    let t = project("e2e-freeze");
    ok(run(
        &t.root,
        None,
        &["session", "start", "frozen", "--freeze"],
    ));
    ok(run(&t.root, None, &["session", "start", "live"]));

    // The disk moves after both started: a changed file, a deleted file, a
    // new file and a changed non-Petal file.
    t.write("physics.ptl", "pub fn gravity()\n  99\n");
    t.write("extra.ptl", "print(\"extra\")\n");
    std::fs::remove_file(t.dir("assets/notes.txt")).unwrap();

    assert_eq!(
        ok(run(&t.root, Some("frozen"), &["run", "main.ptl"])),
        "ball\n10\n"
    );
    assert_eq!(
        ok(run(&t.root, Some("live"), &["run", "main.ptl"])),
        "ball\n99\n"
    );
    assert_eq!(
        ok(run(
            &t.root,
            Some("frozen"),
            &["session", "cat", "assets/notes.txt"]
        )),
        "not petal\n"
    );
    let (_, _, code) = run(
        &t.root,
        Some("live"),
        &["session", "cat", "assets/notes.txt"],
    );
    assert_ne!(code, 0);
    let (_, _, code) = run(&t.root, Some("frozen"), &["run", "extra.ptl"]);
    assert_ne!(code, 0, "the snapshot predates extra.ptl");
    assert_eq!(
        ok(run(&t.root, Some("live"), &["run", "extra.ptl"])),
        "extra\n"
    );

    // An edit in the frozen session diffs against its snapshot, so the
    // disk's later change is not reported as the session's.
    ok(run(
        &t.root,
        Some("frozen"),
        &[
            "session",
            "edit",
            "render.ptl",
            "--old",
            "ball",
            "--new",
            "orb",
        ],
    ));
    assert_eq!(
        ok(run(&t.root, Some("frozen"), &["run", "main.ptl"])),
        "orb\n10\n"
    );
    let d = json_of(&ok(run(
        &t.root,
        Some("frozen"),
        &["session", "diff", "--json"],
    )));
    let paths: Vec<&str> = d["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["render.ptl"], "{d:#}");
    assert_eq!(t.read("render.ptl"), "pub fn label()\n  \"ball\"\n");
    assert_git_never_called(&t);
}

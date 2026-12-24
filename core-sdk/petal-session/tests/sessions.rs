//! The session store end to end, on temp project directories.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use petal_session::*;

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("petal.toml"), "[package]\nname = \"t\"\n").unwrap();
    fs::write(
        dir.path().join("main.ptl"),
        "a = 1\nb = 2\nc = 3\nd = 4\ne = 5\n",
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/lib.ptl"), "fn f() { 1 }\n").unwrap();
    dir
}

fn why() -> EditReason {
    EditReason::new("test", "because")
}

fn start(store: &SessionStore, name: &str) {
    store.start(name, &StartOptions::default()).unwrap();
}

fn disk(root: &Path, rel: &str) -> String {
    fs::read_to_string(root.join(rel)).unwrap()
}

// ----- the edit log ----------------------------------------------------------

#[test]
fn an_edit_keeps_its_author_and_the_callers_meta() {
    let dir = project();
    let store = SessionStore::open(dir.path()).unwrap();
    start(&store, "s");
    let by = EditReason::new("world_place", "a crate by the gate")
        .by("agent:builder")
        .with_meta(r#"{"object":"prop.crate_9","action":"place"}"#);
    store.write("s", "content/a.json", b"{}\n", &by).unwrap();
    store.write("s", "content/b.json", b"{}\n", &why()).unwrap();
    let log = store.log("s").unwrap();
    assert_eq!(log[0].author.as_deref(), Some("agent:builder"));
    assert_eq!(log[0].meta.as_deref(), Some(r#"{"object":"prop.crate_9","action":"place"}"#));
    assert_eq!((log[1].author.as_deref(), log[1].meta.as_deref()), (None, None));
    assert_eq!(store.schema_version().unwrap(), 2);
}

// ----- roots and paths -------------------------------------------------------

#[test]
fn root_discovery_prefers_dot_petal_then_petal_toml() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path();
    fs::create_dir_all(ws.join("pkg/sub")).unwrap();
    fs::write(ws.join("pkg/petal.toml"), "").unwrap();
    assert_eq!(find_project_root(&ws.join("pkg/sub")), ws.join("pkg"));
    fs::create_dir_all(ws.join(".petal")).unwrap();
    fs::write(ws.join(".petal/sessions.db"), "").unwrap();
    assert_eq!(find_project_root(&ws.join("pkg/sub")), ws.to_path_buf());
    let lone = tempfile::tempdir().unwrap();
    assert_eq!(find_project_root(lone.path()), lone.path().to_path_buf());
}

#[test]
fn paths_are_normalized_and_confined() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    assert_eq!(store.rel("./src/../src/lib.ptl").unwrap(), "src/lib.ptl");
    assert_eq!(
        store.rel(p.path().join("src/lib.ptl")).unwrap(),
        "src/lib.ptl"
    );
    let canon = p.path().canonicalize().unwrap();
    assert_eq!(store.rel(canon.join("new/x.ptl")).unwrap(), "new/x.ptl");
    assert!(matches!(
        store.rel("../escape.ptl"),
        Err(SessionError::PathOutsideRoot(_))
    ));
    assert!(matches!(
        store.rel("/etc/passwd"),
        Err(SessionError::PathOutsideRoot(_))
    ));
    assert!(matches!(
        store.rel("."),
        Err(SessionError::PathOutsideRoot(_))
    ));
    start(&store, "s");
    assert!(store.write("s", "../x", "y", &why()).is_err());
}

// ----- CRUD ------------------------------------------------------------------

#[test]
fn crud_reads_through_the_overlay_and_leaves_disk_alone() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    let info = store
        .start(
            "s",
            &StartOptions {
                purpose: Some("try".into()),
                owner: Some("agent-a".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(info.status, SessionStatus::Open);
    assert_eq!(info.rev, 0);
    assert_eq!(info.purpose.as_deref(), Some("try"));
    assert!(matches!(
        store.start("s", &StartOptions::default()),
        Err(SessionError::SessionExists(_))
    ));

    // Untouched: disk.
    assert_eq!(
        store.read_string("s", "src/lib.ptl").unwrap(),
        "fn f() { 1 }\n"
    );
    // Write, add, remove.
    store
        .write("s", "src/lib.ptl", "fn f() { 2 }\n", &why())
        .unwrap();
    store
        .write("s", "src/new/extra.ptl", "x = 1\n", &why())
        .unwrap();
    store.remove("s", "main.ptl", &why()).unwrap();
    assert_eq!(
        store.read_string("s", "src/lib.ptl").unwrap(),
        "fn f() { 2 }\n"
    );
    assert_eq!(store.read("s", "main.ptl").unwrap(), None);
    assert!(!store.exists("s", "main.ptl").unwrap());
    assert!(store.is_dir("s", "src/new").unwrap());
    assert!(store.is_file("s", "src/new/extra.ptl").unwrap());
    assert!(matches!(
        store.remove("s", "main.ptl", &why()),
        Err(SessionError::NoSuchFile(_))
    ));

    // The merged directory view.
    let names = |dir: &str| -> Vec<String> {
        store
            .list_dir("s", dir)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect()
    };
    assert!(!names("").contains(&"main.ptl".to_string()));
    assert_eq!(names("src"), vec!["lib.ptl", "new"]);
    assert!(
        store
            .list_dir("s", "src")
            .unwrap()
            .iter()
            .any(|e| e.name == "new" && e.is_dir)
    );
    assert!(matches!(
        store.list_dir("s", "nope"),
        Err(SessionError::NoSuchFile(_))
    ));

    // Disk is untouched.
    assert_eq!(disk(p.path(), "src/lib.ptl"), "fn f() { 1 }\n");
    assert!(p.path().join("main.ptl").exists());
    assert!(!p.path().join("src/new").exists());

    let info = store.get("s").unwrap();
    assert_eq!(info.rev, 3);
    assert_eq!(info.files_touched, 3);
    assert_eq!(store.list().unwrap().len(), 1);
    assert_eq!(store.log("s").unwrap().len(), 3);
    let log = store.log("s").unwrap();
    assert_eq!(log[0].tool.as_deref(), Some("test"));
    assert_eq!(log[2].after_hash, None);

    // Abandoned sessions refuse changes.
    store.abandon("s", None).unwrap();
    assert!(matches!(
        store.write("s", "a", "b", &why()),
        Err(SessionError::NotOpen { .. })
    ));
    assert!(matches!(
        store.get("zzz"),
        Err(SessionError::NoSuchSession(_))
    ));
}

#[test]
fn blobs_are_deduplicated_and_noop_writes_do_not_bump() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    start(&store, "a");
    start(&store, "b");
    let rev = store.write("a", "x.ptl", "same\n", &why()).unwrap();
    assert_eq!(store.write("a", "x.ptl", "same\n", &why()).unwrap(), rev);
    store.write("b", "x.ptl", "same\n", &why()).unwrap();
    store.write("b", "y.ptl", "same\n", &why()).unwrap();
    let a = store.overlay("a").unwrap();
    let b = store.overlay("b").unwrap();
    assert_eq!(a[0].hash, b[0].hash);
    assert_eq!(b[0].hash, b[1].hash);
    assert_eq!(a[0].hash.as_deref(), Some(hash_bytes(b"same\n").as_str()));
    // One blob, collected only once everything is unreferenced.
    let gc = store.gc(&GcPolicy::default()).unwrap();
    assert_eq!(gc.blobs_deleted, 0);
}

#[test]
fn expected_rev_is_optimistic_concurrency() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    start(&store, "s");
    assert_eq!(store.rev("s").unwrap(), 0);
    let r1 = store
        .write("s", "a.ptl", "1", &why().expecting_rev(0))
        .unwrap();
    assert_eq!(r1, 1);
    let err = store
        .write("s", "a.ptl", "2", &why().expecting_rev(0))
        .unwrap_err();
    assert!(matches!(
        err,
        SessionError::RevMismatch {
            expected: 0,
            actual: 1,
            ..
        }
    ));
    assert_eq!(store.read_string("s", "a.ptl").unwrap(), "1");
    assert!(store.undo("s", 1, Some(0)).is_err());
    assert!(
        store
            .put_attachment("s", "state", "k", b"v", Some(5))
            .is_err()
    );
    store
        .write("s", "a.ptl", "2", &why().expecting_rev(1))
        .unwrap();
}

// ----- edit and undo ---------------------------------------------------------

#[test]
fn edit_requires_a_unique_match() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    start(&store, "s");
    fs::write(p.path().join("dup.ptl"), "x = 1\nx = 1\n").unwrap();
    assert!(matches!(
        store.edit("s", "dup.ptl", "x = 1", "x = 2", false, &why()),
        Err(SessionError::EditNotUnique { count: 2, .. })
    ));
    assert!(matches!(
        store.edit("s", "dup.ptl", "zzz", "y", false, &why()),
        Err(SessionError::EditNotFound { .. })
    ));
    assert!(matches!(
        store.edit("s", "dup.ptl", "", "y", false, &why()),
        Err(SessionError::EditInvalid(_))
    ));
    assert!(matches!(
        store.edit("s", "nope.ptl", "a", "b", false, &why()),
        Err(SessionError::NoSuchFile(_))
    ));
    // Failed edits change nothing.
    assert_eq!(store.rev("s").unwrap(), 0);
    assert!(store.overlay("s").unwrap().is_empty());

    store
        .edit("s", "dup.ptl", "x = 1", "x = 2", true, &why())
        .unwrap();
    assert_eq!(store.read_string("s", "dup.ptl").unwrap(), "x = 2\nx = 2\n");
    store
        .edit("s", "main.ptl", "c = 3", "c = 30", false, &why())
        .unwrap();
    assert!(
        store
            .read_string("s", "main.ptl")
            .unwrap()
            .contains("c = 30")
    );
}

#[test]
fn undo_reverts_edits_in_order() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    start(&store, "s");
    store
        .edit("s", "main.ptl", "a = 1", "a = 10", false, &why())
        .unwrap();
    store
        .edit("s", "main.ptl", "b = 2", "b = 20", false, &why())
        .unwrap();
    store.write("s", "new.ptl", "n\n", &why()).unwrap();
    store.remove("s", "src/lib.ptl", &why()).unwrap();

    store.undo("s", 2, None).unwrap();
    assert!(store.exists("s", "src/lib.ptl").unwrap());
    assert!(!store.exists("s", "new.ptl").unwrap());
    let main = store.read_string("s", "main.ptl").unwrap();
    assert!(main.contains("a = 10") && main.contains("b = 20"));

    store.undo("s", 1, None).unwrap();
    let main = store.read_string("s", "main.ptl").unwrap();
    assert!(main.contains("a = 10") && main.contains("b = 2\n"));
    store.undo("s", 5, None).unwrap();
    assert!(store.overlay("s").unwrap().is_empty());
    assert!(matches!(
        store.undo("s", 1, None),
        Err(SessionError::NothingToUndo)
    ));
    let log = store.log("s").unwrap();
    assert_eq!(log.len(), 4);
    assert!(log.iter().all(|e| e.undone));
}

// ----- fork and freeze -------------------------------------------------------

#[test]
fn forks_copy_the_parent_and_are_isolated() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    start(&store, "parent");
    store
        .write("parent", "main.ptl", "parent\n", &why())
        .unwrap();
    store.put_state("parent", "save", b"level=3").unwrap();
    let child = store
        .start(
            "child",
            &StartOptions {
                from: Some("parent".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(child.parent.as_deref(), Some("parent"));
    assert_eq!(store.read_string("child", "main.ptl").unwrap(), "parent\n");
    assert_eq!(
        store.get_state("child", "save").unwrap().unwrap(),
        b"level=3"
    );

    store.write("child", "main.ptl", "child\n", &why()).unwrap();
    store.put_state("child", "save", b"level=4").unwrap();
    store.write("parent", "other.ptl", "o\n", &why()).unwrap();
    assert_eq!(store.read_string("parent", "main.ptl").unwrap(), "parent\n");
    assert_eq!(
        store.get_state("parent", "save").unwrap().unwrap(),
        b"level=3"
    );
    assert!(!store.exists("child", "other.ptl").unwrap());
    // The child's base for main.ptl is still the disk at the parent's first touch.
    assert_eq!(
        store.overlay("child").unwrap()[0].base_hash,
        Some(hash_bytes(b"a = 1\nb = 2\nc = 3\nd = 4\ne = 5\n"))
    );
}

#[test]
fn frozen_sessions_ignore_later_disk_changes() {
    let p = project();
    fs::create_dir_all(p.path().join("target/debug")).unwrap();
    fs::write(p.path().join("target/debug/big"), "build output").unwrap();
    fs::write(p.path().join(".gitignore"), "ignored.txt\n").unwrap();
    fs::write(p.path().join("ignored.txt"), "x").unwrap();
    let store = SessionStore::open(p.path()).unwrap();
    let info = store
        .start(
            "frozen",
            &StartOptions {
                freeze: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(info.frozen);
    start(&store, "live");

    fs::write(p.path().join("src/lib.ptl"), "changed on disk\n").unwrap();
    fs::write(p.path().join("later.ptl"), "new on disk\n").unwrap();
    fs::remove_file(p.path().join("main.ptl")).unwrap();

    assert_eq!(
        store.read_string("frozen", "src/lib.ptl").unwrap(),
        "fn f() { 1 }\n"
    );
    assert!(store.exists("frozen", "main.ptl").unwrap());
    assert!(!store.exists("frozen", "later.ptl").unwrap());
    assert!(!store.exists("frozen", "target/debug/big").unwrap());
    assert!(!store.exists("frozen", "ignored.txt").unwrap());
    assert!(store.exists("frozen", ".gitignore").unwrap());
    assert!(
        store
            .list_dir("frozen", "")
            .unwrap()
            .iter()
            .any(|e| e.name == "main.ptl")
    );
    assert_eq!(
        store.read_string("live", "src/lib.ptl").unwrap(),
        "changed on disk\n"
    );

    // A fork of a frozen session reads the same snapshot.
    store
        .start(
            "frozen-kid",
            &StartOptions {
                from: Some("frozen".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(store.get("frozen-kid").unwrap().frozen);
    assert_eq!(
        store.read_string("frozen-kid", "src/lib.ptl").unwrap(),
        "fn f() { 1 }\n"
    );

    // A frozen session's base is the snapshot, so its edit is stale vs disk.
    store
        .edit("frozen", "src/lib.ptl", "1", "2", false, &why())
        .unwrap();
    let st = store.status("frozen").unwrap();
    assert_eq!(st.files[0].state, FileState::Conflict);

    // The base view: the snapshot when frozen, the disk otherwise; the base
    // a file was first touched at is a blob.
    assert_eq!(
        store.read_base("frozen", "src/lib.ptl").unwrap().unwrap(),
        b"fn f() { 1 }\n"
    );
    assert_eq!(store.read_base("frozen", "later.ptl").unwrap(), None);
    store.write("live", "src/lib.ptl", "live\n", &why()).unwrap();
    assert_eq!(
        store.read_base("live", "src/lib.ptl").unwrap().unwrap(),
        b"changed on disk\n"
    );
    let base = store.overlay("frozen").unwrap()[0].base_hash.clone().unwrap();
    assert_eq!(store.blob(&base).unwrap().unwrap(), b"fn f() { 1 }\n");
    assert_eq!(store.blob("no-such-hash").unwrap(), None);
}

// ----- status, commit, rebase -------------------------------------------------

#[test]
fn status_reports_clean_stale_and_applied() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    start(&store, "s");
    store
        .edit("s", "main.ptl", "a = 1", "a = 10", false, &why())
        .unwrap();
    store
        .edit("s", "src/lib.ptl", "1", "2", false, &why())
        .unwrap();
    store.write("s", "added.ptl", "new\n", &why()).unwrap();
    store.write("s", "applied.ptl", "same\n", &why()).unwrap();
    store.write("s", "conflict.ptl", "mine\n", &why()).unwrap();

    // Disk moves: main.ptl elsewhere (merges), applied.ptl matches, conflict.ptl differs.
    fs::write(
        p.path().join("main.ptl"),
        "a = 1\nb = 2\nc = 3\nd = 4\ne = 50\n",
    )
    .unwrap();
    fs::write(p.path().join("applied.ptl"), "same\n").unwrap();
    fs::write(p.path().join("conflict.ptl"), "theirs\n").unwrap();

    let st = store.status("s").unwrap();
    let state = |path: &str| st.files.iter().find(|f| f.path == path).unwrap().state;
    assert_eq!(state("src/lib.ptl"), FileState::Clean);
    assert_eq!(state("added.ptl"), FileState::Clean);
    assert_eq!(state("main.ptl"), FileState::Stale);
    assert_eq!(state("applied.ptl"), FileState::AlreadyApplied);
    assert_eq!(state("conflict.ptl"), FileState::Conflict);
    assert_eq!(st.conflicts().len(), 1);
    assert_eq!(st.stale().len(), 2);
}

#[test]
fn commit_clean_writes_and_marks_committed() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    start(&store, "s");
    store
        .edit("s", "main.ptl", "a = 1", "a = 10", false, &why())
        .unwrap();
    store.write("s", "dir/new.ptl", "new\n", &why()).unwrap();
    store.remove("s", "src/lib.ptl", &why()).unwrap();

    let dry = store
        .commit(
            "s",
            &CommitOptions {
                dry_run: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(dry.dry_run);
    assert_eq!(
        disk(p.path(), "main.ptl"),
        "a = 1\nb = 2\nc = 3\nd = 4\ne = 5\n"
    );

    let report = store.commit("s", &CommitOptions::default()).unwrap();
    assert_eq!(report.written, vec!["dir/new.ptl", "main.ptl"]);
    assert_eq!(report.removed, vec!["src/lib.ptl"]);
    assert!(disk(p.path(), "main.ptl").starts_with("a = 10\n"));
    assert_eq!(disk(p.path(), "dir/new.ptl"), "new\n");
    assert!(!p.path().join("src/lib.ptl").exists());
    assert_eq!(store.get("s").unwrap().status, SessionStatus::Committed);
    assert!(
        store
            .status("s")
            .unwrap()
            .files
            .iter()
            .all(|f| f.state == FileState::AlreadyApplied)
    );
    // No temp files left behind.
    assert!(
        fs::read_dir(p.path()).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp"))
    );
    assert!(matches!(
        store.commit("s", &CommitOptions::default()),
        Err(SessionError::NotOpen { .. })
    ));
}

#[test]
fn commit_merges_a_stale_file() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    start(&store, "s");
    store
        .edit("s", "main.ptl", "a = 1", "a = 10", false, &why())
        .unwrap();
    fs::write(
        p.path().join("main.ptl"),
        "a = 1\nb = 2\nc = 3\nd = 4\ne = 50\n",
    )
    .unwrap();
    let report = store.commit("s", &CommitOptions::default()).unwrap();
    assert_eq!(report.plan.files[0].state, FileState::Stale);
    assert_eq!(
        disk(p.path(), "main.ptl"),
        "a = 10\nb = 2\nc = 3\nd = 4\ne = 50\n"
    );
}

#[test]
fn commit_conflict_or_failed_gate_writes_nothing() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    start(&store, "s");
    store
        .edit("s", "main.ptl", "a = 1", "a = 10", false, &why())
        .unwrap();
    store.write("s", "fine.ptl", "fine\n", &why()).unwrap();
    fs::write(
        p.path().join("main.ptl"),
        "a = 99\nb = 2\nc = 3\nd = 4\ne = 5\n",
    )
    .unwrap();

    let err = store.commit("s", &CommitOptions::default()).unwrap_err();
    assert!(
        matches!(&err, SessionError::Conflicts(paths) if paths == &vec!["main.ptl".to_string()])
    );
    assert_eq!(
        disk(p.path(), "main.ptl"),
        "a = 99\nb = 2\nc = 3\nd = 4\ne = 5\n"
    );
    assert!(!p.path().join("fine.ptl").exists());
    assert_eq!(store.get("s").unwrap().status, SessionStatus::Open);
    assert!(!disk(p.path(), "main.ptl").contains("<<<<"));

    // --only the clean file commits it alone and keeps the session open.
    let gate_fail = |_: &CommitPlan| Err("does not compile".to_string());
    let err = store
        .commit(
            "s",
            &CommitOptions {
                only: Some(vec!["fine.ptl".into()]),
                gate: Some(&gate_fail),
                ..Default::default()
            },
        )
        .unwrap_err();
    assert!(matches!(err, SessionError::GateFailed(_)));
    assert!(!p.path().join("fine.ptl").exists());

    let gate_ok = |plan: &CommitPlan| {
        assert_eq!(plan.result_for("fine.ptl"), Some(Some(&b"fine\n"[..])));
        Ok(())
    };
    let report = store
        .commit(
            "s",
            &CommitOptions {
                only: Some(vec!["fine.ptl".into()]),
                gate: Some(&gate_ok),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(report.partial);
    assert_eq!(disk(p.path(), "fine.ptl"), "fine\n");
    assert_eq!(store.get("s").unwrap().status, SessionStatus::Open);
}

#[test]
fn merge_hook_runs_before_the_line_merge() {
    let p = project();
    let mut store = SessionStore::open(p.path()).unwrap();
    store.set_merge_hook(Arc::new(|input: &MergeInput<'_>| {
        if input.path.ends_with(".ptl") {
            MergeResult::Merged(format!("{}{}", input.disk, input.session))
        } else {
            MergeResult::Declined
        }
    }));
    start(&store, "s");
    store
        .edit("s", "main.ptl", "a = 1", "a = 10", false, &why())
        .unwrap();
    fs::write(p.path().join("main.ptl"), "a = 99\n").unwrap();
    let report = store.commit("s", &CommitOptions::default()).unwrap();
    assert_eq!(report.written, vec!["main.ptl"]);
    assert!(disk(p.path(), "main.ptl").starts_with("a = 99\na = 10\n"));
}

#[test]
fn rebase_moves_stale_files_and_keeps_conflicts() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    start(&store, "s");
    store
        .edit("s", "main.ptl", "a = 1", "a = 10", false, &why())
        .unwrap();
    store.write("s", "c.ptl", "mine\n", &why()).unwrap();
    fs::write(
        p.path().join("main.ptl"),
        "a = 1\nb = 2\nc = 3\nd = 4\ne = 50\n",
    )
    .unwrap();
    fs::write(p.path().join("c.ptl"), "theirs\n").unwrap();

    let report = store.rebase("s", None).unwrap();
    assert_eq!(report.rebased, vec!["main.ptl"]);
    assert_eq!(report.conflicts.len(), 1);
    assert_eq!(report.conflicts[0].0, "c.ptl");
    assert_eq!(
        store.read_string("s", "main.ptl").unwrap(),
        "a = 10\nb = 2\nc = 3\nd = 4\ne = 50\n"
    );
    assert_eq!(store.read_string("s", "c.ptl").unwrap(), "mine\n");
    let st = store.status("s").unwrap();
    let state = |path: &str| st.files.iter().find(|f| f.path == path).unwrap().state;
    assert_eq!(state("main.ptl"), FileState::Clean);
    assert_eq!(state("c.ptl"), FileState::Conflict);
    // Disk untouched by rebase.
    assert_eq!(
        disk(p.path(), "main.ptl"),
        "a = 1\nb = 2\nc = 3\nd = 4\ne = 50\n"
    );

    // Undoing the rebase puts the old base back, so the file is stale again.
    store.undo("s", 1, None).unwrap();
    assert_eq!(
        store
            .status("s")
            .unwrap()
            .files
            .iter()
            .find(|f| f.path == "main.ptl")
            .unwrap()
            .state,
        FileState::Stale
    );
}

#[test]
fn materialize_writes_the_merged_view() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    start(&store, "s");
    store
        .write("s", "src/lib.ptl", "session\n", &why())
        .unwrap();
    store.remove("s", "main.ptl", &why()).unwrap();
    store.write("s", "added/x.txt", "x\n", &why()).unwrap();
    let out = tempfile::tempdir().unwrap();
    let report = store.materialize("s", out.path()).unwrap();
    assert_eq!(report.files, 3); // petal.toml, src/lib.ptl, added/x.txt
    assert_eq!(disk(out.path(), "src/lib.ptl"), "session\n");
    assert_eq!(disk(out.path(), "added/x.txt"), "x\n");
    assert!(!out.path().join("main.ptl").exists());
    assert!(!out.path().join(".petal").exists());
    assert!(store.materialize("s", p.path()).is_err());
    // Into a project subdirectory: the view's main.ptl would land on
    // src/main.ptl.
    assert!(store.materialize("s", p.path().join("src")).is_err());
    assert_eq!(disk(p.path(), "src/lib.ptl"), "fn f() { 1 }\n");
    store
        .materialize("s", p.path().join(".petal/view"))
        .unwrap();
}

// ----- attachments -------------------------------------------------------------

#[test]
fn attachments_and_frozen_state() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    start(&store, "s");
    let r = store.put_state("s", "current", b"{\"hp\":3}").unwrap();
    assert_eq!(r, 1);
    store
        .put_attachment("s", "inputs", "walk", b"LLRR", None)
        .unwrap();
    assert_eq!(store.list_attachments("s", None).unwrap().len(), 2);
    assert_eq!(store.list_states("s").unwrap().len(), 1);

    store.snapshot_state("s", "current", "checkpoint").unwrap();
    store.put_state("s", "current", b"{\"hp\":1}").unwrap();
    assert_eq!(
        store.get_state("s", "checkpoint").unwrap().unwrap(),
        b"{\"hp\":3}"
    );
    let cp = store
        .get_attachment("s", STATE_KIND, "checkpoint")
        .unwrap()
        .unwrap();
    assert!(cp.info.frozen);
    assert_eq!(cp.info.size, 8);
    assert!(matches!(
        store.put_state("s", "checkpoint", b"x"),
        Err(SessionError::AttachmentFrozen { .. })
    ));
    assert!(matches!(
        store.remove_attachment("s", STATE_KIND, "checkpoint", None),
        Err(SessionError::AttachmentFrozen { .. })
    ));

    // A fork replays from the frozen checkpoint; it stays frozen there.
    store
        .start(
            "replay",
            &StartOptions {
                from: Some("s".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let cp = store
        .get_attachment("replay", STATE_KIND, "checkpoint")
        .unwrap()
        .unwrap();
    assert!(cp.info.frozen);
    store
        .copy_attachment("replay", STATE_KIND, "checkpoint", "current", false, None)
        .unwrap();
    assert_eq!(
        store.get_state("replay", "current").unwrap().unwrap(),
        b"{\"hp\":3}"
    );
    assert_eq!(
        store.get_state("s", "current").unwrap().unwrap(),
        b"{\"hp\":1}"
    );

    store
        .set_attachment_frozen("s", STATE_KIND, "checkpoint", false, None)
        .unwrap();
    store
        .remove_attachment("s", STATE_KIND, "checkpoint", None)
        .unwrap();
    assert!(store.get_state("s", "checkpoint").unwrap().is_none());
    assert!(matches!(
        store.remove_attachment("s", STATE_KIND, "nope", None),
        Err(SessionError::NoSuchAttachment { .. })
    ));
    // State-only sessions: no overlay at all.
    assert!(store.overlay("replay").unwrap().is_empty());
}

// ----- GC ---------------------------------------------------------------------

#[test]
fn gc_policy_parses_the_sessions_table() {
    assert_eq!(
        GcPolicy::from_petal_toml("[package]\nname = \"x\"\n").unwrap(),
        GcPolicy::default()
    );
    let p = GcPolicy::from_petal_toml(
        "[sessions]\ngc_blob_days = 3\ngc_sweep_unreferenced = false\ngc_keep_kinds = [\"impact-report\", \"inputs\"]\nother = 1\n",
    )
    .unwrap();
    assert_eq!(p.blob_days, 3);
    assert!(!p.sweep_unreferenced);
    assert_eq!(p.keep_kinds, vec!["impact-report", "inputs"]);
    assert!(GcPolicy::from_petal_toml("[sessions]\ngc_blob_days = -1\n").is_err());
    assert!(GcPolicy::from_petal_toml("[sessions]\ngc_blob_days = \"x\"\n").is_err());
    assert!(GcPolicy::from_petal_toml("sessions = 3\n").is_err());
}

#[test]
fn gc_sweeps_old_finished_sessions_but_keeps_logs_and_reports() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    start(&store, "old");
    start(&store, "open");
    store
        .write("old", "gone.ptl", "unique old content\n", &why())
        .unwrap();
    store
        .put_attachment("old", IMPACT_REPORT_KIND, "r1", b"{\"v\":1}", None)
        .unwrap();
    store
        .put_attachment("old", IMPACT_REPORT_KIND, "r2", b"{\"v\":2}", None)
        .unwrap();
    store.put_state("old", "s", b"state").unwrap();
    store
        .write("open", "kept.ptl", "open content\n", &why())
        .unwrap();
    store.abandon("old", None).unwrap();

    // Too recent: nothing swept, nothing unreferenced.
    let r = store.gc(&GcPolicy::default()).unwrap();
    assert!(r.sessions_swept.is_empty());
    assert_eq!(r.blobs_deleted, 0);

    let later = petal_session_now() + 15 * 86400;
    let r = store.gc_at(&GcPolicy::default(), later).unwrap();
    assert_eq!(r.sessions_swept, vec!["old"]);
    assert!(r.blobs_deleted >= 2); // gone.ptl, r1, state (the base is shared with nothing)
    assert_eq!(store.log("old").unwrap().len(), 1);
    let left = store.list_attachments("old", None).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].key, "r2");
    assert_eq!(
        store
            .get_attachment("old", IMPACT_REPORT_KIND, "r2")
            .unwrap()
            .unwrap()
            .value,
        b"{\"v\":2}"
    );
    assert_eq!(
        store.read_string("open", "kept.ptl").unwrap(),
        "open content\n"
    );
    // Second run is a no-op.
    assert_eq!(
        store.gc_at(&GcPolicy::default(), later).unwrap(),
        GcReport::default()
    );

    // blob_days = 0 sweeps a just-finished session at once.
    start(&store, "quick");
    store.write("quick", "q.ptl", "q\n", &why()).unwrap();
    store.abandon("quick", None).unwrap();
    let r = store
        .gc(&GcPolicy {
            blob_days: 0,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.sessions_swept, vec!["quick"]);
}

fn petal_session_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

// ----- concurrency --------------------------------------------------------------

#[test]
fn concurrent_writers_in_separate_sessions() {
    let p = project();
    // Create the db first so the threads race only on writes.
    drop(SessionStore::open(p.path()).unwrap());
    let root = p.path().to_path_buf();
    let threads: Vec<_> = (0..6)
        .map(|t| {
            let root = root.clone();
            std::thread::spawn(move || {
                let store = SessionStore::open(&root).unwrap();
                let name = format!("s{t}");
                store.start(&name, &StartOptions::default()).unwrap();
                for i in 0..25 {
                    store
                        .write(
                            &name,
                            "main.ptl",
                            format!("thread {t} write {i}\n"),
                            &EditReason::new("t", "w"),
                        )
                        .unwrap();
                    store
                        .put_state(&name, "n", i.to_string().as_bytes())
                        .unwrap();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let store = SessionStore::open(&root).unwrap();
    for t in 0..6 {
        let name = format!("s{t}");
        assert_eq!(
            store.read_string(&name, "main.ptl").unwrap(),
            format!("thread {t} write 24\n")
        );
        assert_eq!(store.get_state(&name, "n").unwrap().unwrap(), b"24");
        assert_eq!(store.rev(&name).unwrap(), 50);
        assert_eq!(store.log(&name).unwrap().len(), 25);
    }
    assert_eq!(
        disk(&root, "main.ptl"),
        "a = 1\nb = 2\nc = 3\nd = 4\ne = 5\n"
    );
}

#[test]
fn reopening_keeps_the_schema_version() {
    let p = project();
    let v = SessionStore::open(p.path())
        .unwrap()
        .schema_version()
        .unwrap();
    assert_eq!(v, petal_session::schema::MIGRATIONS.len() as i64);
    let store = SessionStore::open(p.path()).unwrap();
    assert_eq!(store.schema_version().unwrap(), v);
}

#[test]
fn concurrent_first_open_creates_the_schema_once() {
    let p = project();
    let root = p.path().to_path_buf();
    let threads: Vec<_> = (0..6)
        .map(|t| {
            let root = root.clone();
            std::thread::spawn(move || {
                let store = SessionStore::open(&root).unwrap();
                store
                    .start(&format!("s{t}"), &StartOptions::default())
                    .unwrap();
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let store = SessionStore::open(&root).unwrap();
    assert_eq!(store.list().unwrap().len(), 6);
    assert_eq!(
        store.schema_version().unwrap(),
        petal_session::schema::MIGRATIONS.len() as i64
    );
}

// ----- review regressions -----------------------------------------------------

/// A home directory has `~/.petal/` (the global package cache) but no store:
/// a project under it must not resolve to the home directory.
#[test]
fn a_petal_dir_without_a_store_is_not_a_project_root() {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir_all(home.path().join(".petal/cache")).unwrap();
    let proj = home.path().join("proj");
    fs::create_dir_all(proj.join("src")).unwrap();
    fs::write(proj.join("petal.toml"), "").unwrap();
    assert_eq!(find_project_root(&proj.join("src")), proj);
    // Once the home dir has a store, it is a workspace root like any other.
    fs::write(home.path().join(".petal/sessions.db"), "").unwrap();
    assert_eq!(find_project_root(&proj.join("src")), home.path().to_path_buf());
}

/// GC must not delete the content of an open session's earlier edits: undo
/// restores them.
#[test]
fn gc_keeps_what_an_open_sessions_undo_needs() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    start(&store, "s");
    store.write("s", "new.ptl", "first\n", &why()).unwrap();
    store.write("s", "new.ptl", "second\n", &why()).unwrap();
    store
        .gc_at(&GcPolicy::default(), petal_session_now() + 100 * 86400)
        .unwrap();
    store.undo("s", 1, None).unwrap();
    assert_eq!(store.read_string("s", "new.ptl").unwrap(), "first\n");
}

/// A stale file whose merge equals the disk is skipped by the commit; the
/// session must still be able to read it afterwards (its blob is stored).
#[test]
fn a_skipped_stale_file_stays_readable_after_a_partial_commit() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    start(&store, "s");
    store
        .edit("s", "main.ptl", "a = 1", "a = 10", false, &why())
        .unwrap();
    store.write("s", "other.ptl", "o\n", &why()).unwrap();
    // The disk makes the same change and one more.
    fs::write(
        p.path().join("main.ptl"),
        "a = 10\nb = 2\nc = 3\nd = 4\ne = 50\n",
    )
    .unwrap();
    let report = store
        .commit(
            "s",
            &CommitOptions {
                only: Some(vec!["main.ptl".into()]),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(report.plan.files[0].action, PlanAction::Skip);
    assert_eq!(
        store.read_string("s", "main.ptl").unwrap(),
        "a = 10\nb = 2\nc = 3\nd = 4\ne = 50\n"
    );
}

/// The store's own directory and git's are never session files: a commit
/// would overwrite the database (or git's data) underneath them.
#[test]
fn the_store_and_git_directories_cannot_be_written() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    start(&store, "s");
    for path in [".petal/sessions.db", ".petal/x", ".git/config", "./.git/HEAD"] {
        assert!(
            matches!(
                store.write("s", path, "junk", &why()),
                Err(SessionError::ReservedPath(_))
            ),
            "{path}"
        );
    }
    // A file merely named like them, deeper down, is fine.
    store.write("s", "docs/.git-notes", "ok", &why()).unwrap();
}

/// A symlink inside the project that points outside it must not let a
/// commit write outside the root.
#[cfg(unix)]
#[test]
fn a_symlink_out_of_the_project_is_outside_the_root() {
    let p = project();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), p.path().join("link")).unwrap();
    let store = SessionStore::open(p.path()).unwrap();
    start(&store, "s");
    assert!(matches!(
        store.write("s", "link/evil.txt", "x", &why()),
        Err(SessionError::PathOutsideRoot(_))
    ));
    assert!(matches!(
        store.write("s", p.path().join("link/evil.txt"), "x", &why()),
        Err(SessionError::PathOutsideRoot(_))
    ));
}

/// Two commits of one session at once (an agent retrying) must not both
/// write: the second waits out the first's lock.
#[test]
fn the_commit_lock_is_not_shared_by_two_commits_of_one_session() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    start(&store, "s");
    store
        .edit("s", "main.ptl", "a = 1", "a = 10", false, &why())
        .unwrap();
    let root = p.path().to_path_buf();
    let gate = |_: &CommitPlan| -> std::result::Result<(), String> {
        // While the first commit is in its gate, a second process commits.
        let other = SessionStore::open(&root).unwrap();
        match other.commit("s", &CommitOptions::default()) {
            Err(SessionError::Locked { .. }) => Ok(()),
            other => Err(format!("second commit was not locked out: {other:?}")),
        }
    };
    store
        .commit(
            "s",
            &CommitOptions {
                gate: Some(&gate),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(disk(p.path(), "main.ptl"), "a = 10\nb = 2\nc = 3\nd = 4\ne = 5\n");
}

/// A commit whose gate outlasts the stale-lock timeout, and whose lock was
/// taken over meanwhile, writes nothing.
#[test]
fn a_commit_that_lost_its_lock_during_the_gate_writes_nothing() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    start(&store, "s");
    start(&store, "t");
    store
        .edit("s", "main.ptl", "a = 1", "a = 10", false, &why())
        .unwrap();
    store.write("t", "t.ptl", "t\n", &why()).unwrap();
    let root = p.path().to_path_buf();
    let gate = |_: &CommitPlan| -> std::result::Result<(), String> {
        // The gate ran past the stale timeout and `t`'s commit took the
        // lock over; it still holds it.
        let db = rusqlite::Connection::open(root.join(".petal/sessions.db")).unwrap();
        db.execute(
            "INSERT OR REPLACE INTO commit_lock (id, session_id, acquired_at)
             VALUES (1, (SELECT id FROM sessions WHERE name = 't'), strftime('%s','now'))",
            [],
        )
        .unwrap();
        Ok(())
    };
    let r = store.commit(
        "s",
        &CommitOptions {
            gate: Some(&gate),
            ..Default::default()
        },
    );
    assert!(matches!(r, Err(SessionError::Locked { .. })), "{r:?}");
    assert_eq!(disk(p.path(), "main.ptl"), "a = 1\nb = 2\nc = 3\nd = 4\ne = 5\n");
}

/// An edit that lands while the commit's gate runs must not be lost: the
/// commit writes nothing and says the session moved.
#[test]
fn an_edit_during_the_gate_stops_the_commit_instead_of_being_lost() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    start(&store, "s");
    store
        .edit("s", "main.ptl", "a = 1", "a = 10", false, &why())
        .unwrap();
    let root = p.path().to_path_buf();
    let gate = |_: &CommitPlan| -> std::result::Result<(), String> {
        let other = SessionStore::open(&root).unwrap();
        other
            .edit("s", "main.ptl", "b = 2", "b = 20", false, &why())
            .unwrap();
        other.write("s", "late.ptl", "late\n", &why()).unwrap();
        Ok(())
    };
    let r = store.commit(
        "s",
        &CommitOptions {
            gate: Some(&gate),
            ..Default::default()
        },
    );
    assert!(matches!(r, Err(SessionError::RevMismatch { .. })), "{r:?}");
    assert_eq!(disk(p.path(), "main.ptl"), "a = 1\nb = 2\nc = 3\nd = 4\ne = 5\n");
    assert_eq!(store.get("s").unwrap().status, SessionStatus::Open);
    // A retry commits both edits and the new file.
    store.commit("s", &CommitOptions::default()).unwrap();
    assert_eq!(disk(p.path(), "main.ptl"), "a = 10\nb = 20\nc = 3\nd = 4\ne = 5\n");
    assert_eq!(disk(p.path(), "late.ptl"), "late\n");
}

/// A session GC has swept has no files left: forking it must fail, not give
/// a session whose (frozen) view is an empty project.
#[test]
fn a_swept_session_cannot_be_forked() {
    let p = project();
    let store = SessionStore::open(p.path()).unwrap();
    store
        .start(
            "old",
            &StartOptions {
                freeze: true,
                ..Default::default()
            },
        )
        .unwrap();
    store.abandon("old", None).unwrap();
    store
        .gc(&GcPolicy {
            blob_days: 0,
            ..Default::default()
        })
        .unwrap();
    let r = store.start(
        "child",
        &StartOptions {
            from: Some("old".into()),
            ..Default::default()
        },
    );
    assert!(matches!(r, Err(SessionError::Config(_))), "{r:?}");
}

//! `--set NAME=VALUE`: a run with a top-level `let` replaced, and nothing
//! written.

mod common;
use common::{fresh_dir, petal_in};

const MAIN: &str = "import ./engine: speed\nimport ./view\n\
let NAME = \"ann\"\n@tunable(0, 10) let GAIN = 2.0\n\
let LAYOUT = {\n  page: 480,\n  gap: 1.5,\n}\nstate runs = 0\nruns += 1\nvar seen = 1\n\
print(NAME, GAIN, LAYOUT.page, LAYOUT.gap, speed(), view.PAGE, runs)\n\
fn boom() [1][LAYOUT.page]\ntest \"page\" do expect_eq(LAYOUT.page, 480) end\n";

fn project(tag: &str) -> std::path::PathBuf {
    let dir = fresh_dir(tag);
    std::fs::write(dir.join("main.ptl"), MAIN).unwrap();
    std::fs::write(dir.join("engine.ptl"), "let MASS = 4100.0\nlet PAGE = 1\npub fn speed() MASS / 2\n").unwrap();
    std::fs::write(dir.join("view.ptl"), "pub let PAGE = const(7)\n").unwrap();
    dir
}

#[test]
fn a_set_replaces_a_value_for_one_run_and_writes_no_file() {
    let dir = project("set-values");
    let run = |sets: &[&str]| {
        let mut args = vec!["run"];
        for set in sets {
            args.extend(["--set", set]);
        }
        args.push("main.ptl");
        let (out, err, code) = petal_in(&dir, &args);
        assert_eq!(code, 0, "{sets:?}: {err}");
        (out, err)
    };
    assert_eq!(run(&[]).0, "ann 2.0 480 1.5 2050.0 7 1\n");
    // A float stays one, or `MASS / 2` would truncate.
    let (out, err) = run(&["MASS=3725"]);
    assert_eq!(out, "ann 2.0 480 1.5 1862.5 7 1\n");
    assert!(err.contains("set MASS = 3725.0 (engine.ptl:1, was 4100.0)"), "{err}");
    let (out, err) = run(&["NAME:=b=o{b}", "GAIN=1 + 0.5", "LAYOUT.page=1040", "view.PAGE=9", "engine.MASS=10"]);
    assert_eq!(out, "b=o{b} 1.5 1040 1.5 5.0 9 1\n");
    assert!(err.contains("set LAYOUT.page = 1040 (main.ptl:6, was 480)"), "{err}");
    let (out, _) = run(&["LAYOUT={page: 3, gap: 2}"]);
    assert_eq!(out, "ann 2.0 3 2.0 2050.0 7 1\n");
    assert_eq!(std::fs::read_to_string(dir.join("main.ptl")).unwrap(), MAIN);
}

#[test]
fn a_set_that_names_nothing_replaceable_is_an_error() {
    let dir = project("set-errors");
    for (set, says) in [
        ("MAS=1", "did you mean `MASS`?"),
        ("engin.MASS=1", "did you mean `engine.MASS`?"),
        ("zzzzzz=1", "there are "),
        ("PAGE=1", "view.PAGE"),
        ("PAGE=1", "engine.PAGE"),
        ("LAYOUT.pge=1", "has no field `pge`"),
        ("runs=4", "--from"),
        ("seen=4", "`var`"),
        ("NAME", "NAME=VALUE"),
        ("NAME=(1", "is not a Petal expression"),
        ("NAME=1\nlet x = 2", "is not a Petal expression"),
    ] {
        let (out, err, code) = petal_in(&dir, &["run", "--set", set, "main.ptl"]);
        assert!(code != 0 && out.is_empty(), "{set}: {out}");
        assert!(err.contains(says), "{set}: {err}");
    }
    let (_, err, code) = petal_in(&dir, &["run", "--set", "x=1", "-e", "let x = 2"]);
    assert!(code != 0 && err.contains("name the one .ptl file"), "{err}");
    // The commands that write files have no such option.
    for args in [
        vec!["fmt", "--set", "MASS=1", "engine.ptl"],
        vec!["lint", "--fix", "--set", "MASS=1", "engine.ptl"],
        vec!["suggest", "--set", "MASS=1", "engine.ptl"],
        vec!["solve", "--set", "MASS=1", "engine.ptl"],
    ] {
        let (_, _, code) = petal_in(&dir, &args);
        assert_ne!(code, 0, "{args:?}");
        assert!(std::fs::read_to_string(dir.join("engine.ptl")).unwrap().contains("4100.0"));
    }
}

#[test]
fn test_why_and_the_ui_host_take_a_set() {
    let dir = project("set-commands");
    let (out, err, code) = petal_in(&dir, &["test", "main.ptl"]);
    assert_eq!(code, 0, "{out}{err}");
    let (out, _, code) = petal_in(&dir, &["test", "--set", "LAYOUT.page=3", "main.ptl"]);
    assert!(code == 1 && out.contains('3'), "{out}");
    let (out, err, code) = petal_in(&dir, &["why", "GAIN", "--set", "GAIN=5", "main.ptl"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("5.0"), "{out}");
    std::fs::write(dir.join("app.ptl"), "import ui\nimport ./view\ndraw_text(\"{view.PAGE}\", 0, 0, 10, :ffffff)\n").unwrap();
    let (out, err, code) =
        petal_in(&dir, &["run", "--host", "ui-headless", "--frames", "1", "--set", "view.PAGE=44", "app.ptl"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("text \"44\""), "{out}");
}

#[test]
fn state_files_are_still_written_and_a_sessions_state_is_not() {
    let dir = project("set-state");
    let (_, err, code) = petal_in(&dir, &["run", "--set", "GAIN=5", "--save", "s.json", "main.ptl"]);
    assert_eq!(code, 0, "{err}");
    assert!(std::fs::read_to_string(dir.join("s.json")).unwrap().contains("runs"));

    let petal = |args: &[&str]| {
        let (out, err, code) = petal_in(&dir, args);
        assert_eq!(code, 0, "{args:?}: {err}");
        (out, err)
    };
    petal(&["session", "start", "s"]);
    petal(&["--session", "s", "run", "main.ptl"]);
    let (out, err) = petal(&["--session", "s", "run", "--set", "GAIN=5", "main.ptl"]);
    assert!(out.starts_with("ann 5.0") && out.ends_with(" 2\n"), "{out}");
    assert!(err.contains("not saved: --set"), "{err}");
    assert!(petal(&["--session", "s", "run", "main.ptl"]).0.ends_with(" 2\n"));
}

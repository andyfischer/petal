//! `petal lint` as the one command that checks code without running it: the
//! compile check of every program it walks, then the rules; modules checked
//! through their importers; `--single-file`; and what fails the exit code.

mod common;

use common::{Tree, petal_in_offline as petal_in};

/// `main.ptl` imports `level.ptl`, which has a type warning; `bad.ptl` reads
/// a name nothing defines; `style.ptl` is clean but for a `var` that could be
/// a `let`.
fn project(tag: &str) -> Tree {
    let t = Tree::new(tag);
    t.write("main.ptl", "import ./level\nprint(level.size())\n");
    t.write("level.ptl", "pub fn size()\n  let x: int = \"s\"\n  return 3\nend\n");
    t.write("bad.ptl", "print(nope)\n");
    t.write("style.ptl", "var y = 2\nprint(y)\n");
    t
}

#[test]
fn a_walk_checks_each_program_and_a_module_through_its_importer() {
    let t = project("walk");
    let (out, err, code) = petal_in(&t.root, &["lint"]);
    assert_eq!(code, 1, "{err}");
    // The program with an error, under its header, and the closing line.
    assert!(err.contains("==> ./bad.ptl <=="), "{err}");
    assert!(err.contains("undefined variable `nope`"), "{err}");
    assert!(err.contains("check failed for 1 of 3 program(s): ./bad.ptl"), "{err}");
    // The module's warning is found through the program that imports it,
    // and reported under the module's name, once…
    assert!(err.contains("==> ./level.ptl <=="), "{err}");
    assert_eq!(err.matches("[level.ptl line 2, column 16]").count(), 1, "{err}");
    // …so the importer, clean itself, gets no header.
    assert!(!err.contains("==> ./main.ptl <=="), "{err}");
    // A clean program prints no header; its rule finding goes to stdout.
    assert!(!err.contains("==> ./style.ptl <=="), "{err}");
    assert!(out.contains("./style.ptl:1:1: prefer-let:"), "{out}");
}

#[test]
fn warnings_and_rule_findings_fail_only_a_strict_lint() {
    let t = project("strict");
    let (_, err, code) = petal_in(&t.root, &["lint", "main.ptl", "level.ptl", "style.ptl"]);
    assert_eq!(code, 0, "{err}");
    let (_, err, code) = petal_in(&t.root, &["lint", "--strict", "style.ptl"]);
    assert_eq!(code, 1, "{err}");
    // Once fixed, a finding no longer counts.
    let (_, err, code) = petal_in(&t.root, &["lint", "--strict", "--fix", "style.ptl"]);
    assert_eq!(code, 0, "{err}");
    // `--lenient` passes a check error, but not a program that does not compile.
    assert_eq!(petal_in(&t.root, &["lint", "--lenient", "bad.ptl"]).2, 0);
    t.write("broken.ptl", "print(\n");
    assert_eq!(petal_in(&t.root, &["lint", "--lenient", "broken.ptl"]).2, 1);
}

#[test]
fn single_file_checks_a_module_as_its_own_program() {
    let t = project("single");
    let (_, err, code) = petal_in(&t.root, &["lint", "--single-file", "level.ptl"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("type mismatch"), "{err}");
    assert!(!err.contains("==>"), "{err}");

    let (_, err, code) = petal_in(&t.root, &["lint", "--single-file", "."]);
    assert_eq!(code, 1);
    assert!(err.contains("is a directory"), "{err}");
    let (_, err, code) = petal_in(&t.root, &["lint", "--single-file", "a.ptl", "b.ptl"]);
    assert_eq!(code, 1);
    assert!(err.contains("--single-file takes one file"), "{err}");
}

#[test]
fn json_is_one_object_per_file_or_a_files_array_over_a_walk() {
    let t = project("json");
    let (out, err, code) = petal_in(&t.root, &["lint", "--json", "--single-file", "style.ptl"]);
    assert_eq!(code, 0, "{err}");
    let one: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(one["ok"], true);
    assert_eq!(one["warnings"], serde_json::json!([]));
    assert_eq!(one["findings"][0]["rule"], "prefer-let");

    let (out, _, code) = petal_in(&t.root, &["lint", "--json"]);
    assert_eq!(code, 1);
    let all: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(all["ok"], false);
    let files = all["files"].as_array().unwrap();
    let entry = |name: &str| {
        files
            .iter()
            .find(|f| f["file"] == name)
            .unwrap_or_else(|| panic!("no entry for {name}: {out}"))
    };
    assert_eq!(entry("./bad.ptl")["ok"], false);
    assert_eq!(entry("./level.ptl")["module"], true);
    assert!(entry("./level.ptl").get("warnings").is_none());
    assert_eq!(entry("./main.ptl")["warnings"][0]["file"], "level.ptl");
}

/// `petal lint app.ptl` names the host interfaces the program's packages
/// require, as `--single-file` does: the check passes with no host, and a run
/// will need one. A walk over several programs does not, since the line would
/// be about only one of them.
#[test]
fn one_program_says_which_host_interfaces_it_requires() {
    let t = Tree::new("requires");
    t.write("app.ptl", "import bloom\nprint(1)\n");
    t.write("other.ptl", "print(2)\n");
    let line = "requires host interfaces: ui >=0.1 (bloom)";
    for args in [&["lint", "app.ptl"][..], &["lint", "--single-file", "app.ptl"]] {
        let (out, err, code) = petal_in(&t.root, args);
        assert_eq!(code, 0, "{args:?}: {err}");
        assert!(out.contains(line), "{args:?}: {out}");
    }
    let (out, err, code) = petal_in(&t.root, &["lint", "app.ptl", "other.ptl"]);
    assert_eq!(code, 0, "{err}");
    assert!(!out.contains("requires host interfaces"), "{out}");
}

/// A module two programs import reports its findings once, under its own
/// name; each importer it fails says where the error is.
#[test]
fn a_module_imported_twice_is_reported_once() {
    let t = Tree::new("twice");
    t.write("helper.ptl", "pub fn add(a, b)\n  let x: int = \"s\"\n  a + b\nend\n");
    t.write("a.ptl", "import ./helper\nprint(helper.add(1, 2))\n");
    t.write("b.ptl", "import ./helper\nprint(helper.add(3, 4))\n");
    let (out, err, code) = petal_in(&t.root, &["lint"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(err.matches("type mismatch").count(), 1, "{err}");
    assert_eq!(err.matches("==> ./helper.ptl <==").count(), 1, "{err}");
    assert!(out.contains("lint: 3 files, 1 warning"), "{out}");

    t.write("helper.ptl", "pub fn add(a, b)\n  nope(a) + b\nend\n");
    let (_, err, code) = petal_in(&t.root, &["lint", "a.ptl", "b.ptl"]);
    assert_eq!(code, 1, "{err}");
    assert_eq!(err.matches("unknown function `nope`").count(), 1, "{err}");
    assert!(err.contains("==> helper.ptl <=="), "{err}");
    assert_eq!(
        err.matches("1 error found by check (in imported module: helper.ptl)").count(),
        2,
        "{err}"
    );
}

/// A lint that finds nothing says so in one line on stdout; `--json` stays
/// one JSON document.
#[test]
fn a_clean_lint_prints_a_summary_line() {
    let t = Tree::new("clean");
    t.write("a.ptl", "print(1)\n");
    t.write("b.ptl", "print(2)\n");
    let (out, err, code) = petal_in(&t.root, &["lint"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(err, "");
    assert_eq!(out.trim(), "lint: 2 files, no problems");
    let (out, err, code) = petal_in(&t.root, &["lint", "a.ptl"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!((out.trim(), err.as_str()), ("lint: 1 file, no problems", ""));
    let (out, err, code) = petal_in(&t.root, &["lint", "--json", "a.ptl"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(err, "");
    serde_json::from_str::<serde_json::Value>(&out).expect("--json output is JSON");
}

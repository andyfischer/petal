//! The commands and flags renamed or merged on 2026-12-12 (`show <stage>`,
//! `graph --dot`, `migrate`, `refactor`, `run --report`), what their old names
//! answer, and the one-JSON-object rule for reports.

use std::process::Command;

fn petal(args: &[&str]) -> (String, String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_petal")).args(args).output().expect("runs");
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap_or(-1),
    )
}

fn json(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("not one JSON document ({e}):\n{text}"))
}

#[test]
fn old_command_names_point_to_the_new_ones() {
    for (old, new) in [
        ("show-tokens", "petal show tokens"),
        ("show-ast", "petal show ast"),
        ("show-ir", "petal show ir"),
        ("show-bytecode", "petal show bytecode"),
        ("show-static", "petal show static"),
        ("show-graph", "petal graph --dot"),
        ("migrate-old-code", "petal migrate"),
        ("fix-imports", "petal lint --fix"),
        ("apply-change", "petal refactor"),
    ] {
        for args in [vec![old, "x.ptl"], vec!["help", old]] {
            let (out, err, code) = petal(&args);
            assert_eq!(code, 1, "{args:?}");
            assert!(out.is_empty(), "{args:?}: {out}");
            assert!(err.contains(new), "{args:?}: {err}");
        }
    }
}

#[test]
fn old_run_flags_point_to_report() {
    for (old, new) in [
        ("--observe", "--report observe"),
        ("--trace-emits", "--report emits"),
        ("--profile", "--report profile"),
        ("--profile-slow", "--report profile:<us>"),
        ("--dup-stats", "--report dups"),
        ("--effect-audit", "--report effects"),
        ("--static-audit", "--report static"),
    ] {
        let (out, err, code) = petal(&["run", old, "-e", "print(1)"]);
        assert_eq!((out.as_str(), code), ("", 1), "{old}: {err}");
        assert!(err.contains(new), "{old}: {err}");
    }
    let (_, err, code) = petal(&["run", "--report", "observed", "-e", "print(1)"]);
    assert_eq!(code, 1);
    assert!(err.contains("Unknown report 'observed'"), "{err}");
}

#[test]
fn reports_under_json_are_one_object_holding_the_programs_output() {
    let src = "import io\nprint(\"hi\")\nlet b = 6\npush_output(symbol(\"s\"), b)";
    let (out, err, code) = petal(&["run", "--json", "--report", "observe,emits", "-e", src]);
    assert_eq!(code, 0, "{err}");
    let doc = json(&out);
    assert_eq!(doc["output"], "hi\n");
    assert_eq!(doc["observations"]["b"], 6);
    assert_eq!(doc["channels"]["s"][0]["value"], 6);

    let (out, _, code) =
        petal(&["run", "--json", "--runs", "2", "--report", "observe", "-e", "print(1)"]);
    assert_eq!((json(&out)["output"].as_str(), code), (Some("1\n1\n"), 0));

    let (out, _, code) =
        petal(&["run", "--json", "--report", "observe", "-e", "print(1)\nlet a = 1\nlet z = [1][5]"]);
    let doc = json(&out);
    assert_eq!(code, 1);
    assert_eq!((&doc["error"], &doc["phase"]), (&true.into(), &"runtime".into()));
    assert_eq!((&doc["output"], &doc["observations"]["a"]), (&"1\n".into(), &1.into()));
}

#[test]
fn explain_json_is_one_object_and_its_errors_are_json() {
    let (out, err, code) = petal(&["explain", "--json", "--term", "a", "-e", "print(\"hi\")\nlet a = 2"]);
    assert_eq!(code, 0, "{err}");
    let doc = json(&out);
    assert_eq!((&doc["output"], &doc["name"]), (&"hi\n".into(), &"a".into()));

    for cmd in ["explain", "graph"] {
        let (out, _, code) = petal(&[cmd, "--json", "--term", "nope", "-e", "let a = 2"]);
        let doc = json(&out);
        assert_eq!((&doc["phase"], code), (&"term".into(), 1), "{cmd}");
        assert_eq!(doc["available_terms"], serde_json::json!(["a"]), "{cmd}");
        let (out, _, code) = petal(&[cmd, "--json", "--term", "a", "-e", "let a = ("]);
        assert_eq!((&json(&out)["phase"], code), (&"parse".into(), 1), "{cmd}");
    }
}

#[test]
fn graph_dot_draws_the_whole_graph_or_what_a_term_reaches() {
    let src = "let a = 2\nlet b = a * 3\nlet c = 9";
    let (whole, _, code) = petal(&["graph", "--dot", "-e", src]);
    assert_eq!(code, 0);
    assert!(whole.contains(": c ("), "{whole}");
    let (some, _, code) = petal(&["graph", "--dot", "--term", "b", "-e", src]);
    assert_eq!(code, 0);
    assert!(some.contains(": a (") && some.contains(": b (") && !some.contains(": c ("), "{some}");
    let (_, _, code) = petal(&["graph", "--dot", "--json", "-e", src]);
    assert_eq!(code, 1);
}

#[test]
fn flags_that_were_silently_ignored_now_work_or_are_refused() {
    let (out, _, code) = petal(&["show", "static", "--deps", "--json", "-e", "fn f(x)\n  x + 1"]);
    assert_eq!((&json(&out)["functions"][0]["name"], code), (&"f".into(), 0));

    let (_, err, code) = petal(&["lint", "--strict", "--lenient", "-e", "1"]);
    assert_eq!(code, 1);
    assert!(err.contains("--strict and --lenient"), "{err}");

    let (_, err, code) = petal(&["ir-equal", "-e", "1", "2"]);
    assert_eq!(code, 1);
    assert!(err.contains("Unexpected option '-e'"), "{err}");
}

#[test]
fn lint_fix_passes_once_the_missing_import_is_added() {
    let (out, err, code) = petal(&["lint", "--fix", "-e", "print(normalize([3, 4]))"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, "import vec2\n\nprint(normalize([3, 4]))\n");
}

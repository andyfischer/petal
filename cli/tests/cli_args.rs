//! CLI-level tests for how `petal` answers a command line it cannot use:
//! mistyped commands and options, and the diagnostics a newcomer hits first
//! (docs/tasks/todo.md item 9). These shell out to the built binary, since
//! every one of them is about what the process prints and how it exits.

mod common;

use std::path::PathBuf;

use common::petal_in;

fn petal(args: &[&str]) -> (String, String, i32) {
    petal_in(&std::env::temp_dir(), args)
}

/// A fresh directory holding `files` (name, contents).
fn dir_with(tag: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = common::fresh_dir(tag);
    for (name, contents) in files {
        std::fs::write(dir.join(name), contents).unwrap();
    }
    dir
}

#[test]
fn a_mistyped_command_is_an_unknown_command_not_a_missing_file() {
    let (_, err, code) = petal(&["repl"]);
    assert_eq!(code, 1);
    assert!(err.contains("'repl' is not a petal command"), "{err}");
    assert!(err.contains("petal run -e"), "{err}");
    assert!(!err.contains("Error reading file"), "{err}");

    let (_, err, _) = petal(&["tests"]);
    assert!(err.contains("'tests' is not a petal command"), "{err}");
    assert!(err.contains("Did you mean 'petal test'?"), "{err}");

    let (_, err, _) = petal(&["lintt", "x.ptl"]);
    assert!(err.contains("Did you mean 'petal lint'?"), "{err}");
    let (_, err, _) = petal(&["compile", "x.ptl"]);
    assert!(err.contains("Did you mean 'petal lint'"), "{err}");
}

#[test]
fn the_file_shorthand_survives() {
    // A missing `.ptl` is still a missing file, and options still lead.
    let (_, err, code) = petal(&["no-such-file.ptl"]);
    assert_eq!(code, 1);
    assert!(err.contains("Error reading file 'no-such-file.ptl'"), "{err}");

    let (out, _, code) = petal(&["-e", "print(1)"]);
    assert_eq!((out.as_str(), code), ("1\n", 0));

    // An existing file with no extension runs.
    let dir = dir_with("shorthand", &[("script", "print(2)\n")]);
    let (out, err, code) = petal_in(&dir, &["script"]);
    assert_eq!((out.as_str(), code), ("2\n", 0), "{err}");
}

#[test]
fn an_unknown_option_is_named_instead_of_read_as_the_file() {
    for cmd in ["run", "bench", "explain"] {
        let (_, err, code) = petal(&[cmd, "-e", "print(1)", "--iter", "3"]);
        assert_eq!(code, 1, "{cmd}");
        assert!(err.contains("Unknown option '--iter'"), "{cmd}: {err}");
        assert!(err.contains(&format!("petal help {cmd}")), "{cmd}: {err}");
        assert!(!err.contains("Error reading file"), "{cmd}: {err}");
    }
    // The shorthand reports against `run`.
    let (_, err, _) = petal(&["--jsno", "x.ptl"]);
    assert!(err.contains("Unknown option '--jsno'") && err.contains("petal help run"), "{err}");
}

#[test]
fn a_second_source_is_refused() {
    let (_, err, code) = petal(&["run", "a.ptl", "b.ptl"]);
    assert_eq!(code, 1);
    assert!(err.contains("Unexpected argument 'b.ptl'"), "{err}");
}

#[test]
fn the_export_spelling_is_a_style_finding_that_fails_only_a_strict_lint() {
    // The old spelling is a rule's (`old-syntax`), not the compile check's:
    // plain `lint` reports it, pointing at `migrate`, and passes…
    let old = "export fn f()\n  1\nend\nprint(f())\n";
    let (out, err, code) = petal(&["lint", "-e", old]);
    assert!(out.contains("old-syntax"), "{out}");
    assert!(out.contains("petal migrate"), "{out}");
    assert!(!err.contains("warning:"), "{err}");
    assert_eq!(code, 0, "{err}");
    // …and `--strict` fails on it, as on any warning.
    assert_eq!(petal(&["lint", "--strict", "-e", old]).2, 1);
    let (_, _, code) = petal(&["lint", "--strict", "-e", "let x: int = \"s\""]);
    assert_eq!(code, 1);
}

#[test]
fn check_is_gone_and_says_to_use_lint() {
    let (out, err, code) = petal(&["check", "x.ptl"]);
    assert_eq!((out.as_str(), code), ("", 1));
    assert!(err.contains("petal lint --single-file <file>"), "{err}");
}

#[test]
fn run_refuses_a_ui_script_at_load_and_says_which_runner_takes_it() {
    // (`ui.screen_width` is one of its exports; a member it does not export,
    // such as `ui.label`, is an error for `check` on its own.)
    let src = "import ui\nprint(\"ran\")\nui.screen_width()";
    // `check` accepts it: the bundled `ui` package declares the natives…
    assert_eq!(petal(&["lint", "--single-file", "-e", src]).2, 0);
    // …and `run` refuses it before any line runs, naming what is missing.
    let (out, err, code) = petal(&["run", "-e", src]);
    assert_eq!(code, 1);
    assert!(!out.contains("ran"), "{out}");
    assert!(err.contains("the program imports `ui`, which needs native fns"), "{err}");
    assert!(err.contains("--host ui-headless"), "{err}");
    // Without the import the two agree as well: the name is unknown.
    assert_eq!(petal(&["lint", "--single-file", "-e", "ui.label(\"x\", 0, 0)"]).2, 1);
    assert_eq!(petal(&["run", "-e", "ui.label(\"x\", 0, 0)"]).2, 1);

    // A name nobody provides gets no such note.
    let (_, err, _) = petal(&["run", "-e", "frob()"]);
    assert!(!err.contains("ui-headless"), "{err}");
}

/// Indentation closes a block, so one with no `end` is complete (these were
/// the "… is unclosed; expected `end`" errors); a block with no body at all
/// names the opener it follows.
#[test]
fn a_block_with_no_end_runs_and_one_with_no_body_names_its_opener() {
    let (out, err, code) = petal(&["run", "-e", "let a = 1\nfn f()\n  print(a)\nf()\n"]);
    assert_eq!((out.trim(), code), ("1", 0), "{err}");
    let (out, err, code) = petal(&["run", "-e", "for x in [1] do\n  print(x)\n"]);
    assert_eq!((out.trim(), code), ("1", 0), "{err}");
    let (out, err, code) = petal(&["run", "-e", "let g = fn(x)\n  x\nprint(g(2))\n"]);
    assert_eq!((out.trim(), code), ("2", 0), "{err}");

    let (_, err, _) = petal(&["run", "-e", "let a = 1\nfn f()\nprint(a)\n"]);
    assert!(err.contains("expected an indented block after the `fn` header"), "{err}");
    let (_, err, _) = petal(&["run", "-e", "let x = 1\nwhile x < 2 do\nprint(x)\n"]);
    assert!(err.contains("expected an indented block after `do`"), "{err}");
    assert!(err.contains("line 3"), "{err}");
}

#[test]
fn a_cross_module_stack_trace_names_the_entry_file() {
    let dir = dir_with(
        "trace",
        &[
            ("m.ptl", "fn boom(x)\n  x.foo\nend\npub fn go(v)\n  boom(v)\nend\n"),
            ("main.ptl", "import ./m\nfn outer(v)\n  m.go(v)\nend\nouter([1][0])\n"),
        ],
    );
    let (_, err, code) = petal_in(&dir, &["run", "main.ptl"]);
    assert_eq!(code, 1);
    assert!(err.contains("in boom() [m.ptl line 5, column 3]"), "{err}");
    assert!(err.contains("in go() [main.ptl line 3, column 3]"), "{err}");
    assert!(err.contains("in outer() [main.ptl line 5, column 1]"), "{err}");

    // A single-file trace keeps the bare entry-file position.
    let (_, err, _) = petal(&["run", "-e", "fn boom(x)\n  x.foo\nend\nboom([1][0])"]);
    assert!(err.contains("in boom() [line 4, column 1]"), "{err}");
}

/// `petal show static`: the classifier's answer as text and as JSON, the
/// entry file's declarations by default and every module's with `--all`.
#[test]
fn show_static_reports_class_reason_and_readers() {
    let dir = dir_with(
        "show-static",
        &[
            ("lib.ptl", "pub let BASE = [1, 2, 3]\npub fn twice(x) x * 2 end\n"),
            (
                "app.ptl",
                "import ./lib\n\
                 native fn text_width(s)\n\
                 state live = 0\n\
                 let TABLE = [lib.twice(lib.BASE[0]), 2]\n\
                 fn label_w(s) text_width(s) + 4 end\n\
                 let LAB_W = label_w(\"x\")\n\
                 print(TABLE, live)\n",
            ),
        ],
    );
    let (out, err, code) = petal_in(&dir, &["show", "static", "app.ptl"]);
    assert_eq!(code, 0, "{err}");
    let line = |needle: &str| -> &str {
        out.lines()
            .find(|l| l.contains(needle))
            .unwrap_or_else(|| panic!("no line with {needle:?} in\n{out}"))
    };
    assert!(line("let TABLE").starts_with("static"), "{out}");
    assert!(line("let TABLE").contains("read by dynamic code"), "{out}");
    assert!(line("fn label_w").contains("not static-pure"), "{out}");
    assert!(line("let LAB_W").starts_with("dynamic"), "{out}");
    assert!(out.contains("= LAB_W calls label_w at app.ptl:6"), "{out}");
    assert!(
        out.contains(
            "= label_w calls text_width, a native that is not registered here at app.ptl:5"
        ),
        "{out}"
    );
    // The module's declarations are not the entry file's.
    assert!(!out.contains("BASE"), "{out}");
    assert!(out.contains("4 declarations: 1 static (1 read by dynamic code)"), "{out}");

    let (out, _, code) = petal_in(&dir, &["show", "static", "--all", "app.ptl"]);
    assert_eq!(code, 0);
    assert!(out.lines().any(|l| l.starts_with("static") && l.contains("let ./lib::BASE")), "{out}");

    let (out, err, code) = petal_in(&dir, &["show", "static", "--json", "app.ptl"]);
    assert_eq!(code, 0, "{err}");
    let json: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
    assert_eq!(json["summary"]["declarations"], 4);
    let decls = json["declarations"].as_array().unwrap();
    let table = decls.iter().find(|d| d["name"] == "TABLE").unwrap();
    assert_eq!(table["class"], "static");
    assert_eq!(table["read_by_dynamic"], true);
    let deps: Vec<&str> = table["depends_on"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d.as_str())
        .collect();
    assert_eq!(deps, ["./lib::BASE", "./lib::twice"]);
    let lab = decls.iter().find(|d| d["name"] == "LAB_W").unwrap();
    assert_eq!(lab["class"], "dynamic");
    assert_eq!(lab["reason"][0]["text"], "calls label_w");
    assert_eq!(lab["reason"][0]["file"], "app.ptl");

    // A compile error is reported as one, not as a classification.
    let (_, err, code) = petal_in(&dir, &["show", "static", "-e", "let x = ("]);
    assert_eq!(code, 1);
    assert!(!err.is_empty());

    let (out, _, code) = petal(&["help", "show"]);
    assert_eq!(code, 0);
    assert!(out.contains("petal show static [--json] [--deps] [--all] <file>"), "{out}");
}

/// `petal run --report static` / `--static-only`: the summary goes to stderr,
/// a clean audit exits 0, and the static-only build runs a script whose host
/// natives are not here — printing nothing, since nothing dynamic runs.
#[test]
fn run_static_audit_and_static_only() {
    let dir = dir_with(
        "static-audit",
        &[
            (
                "app.ptl",
                "native fn host_width()\n\
                 fn row(a, b) { a: a, b: b * 2 } end\n\
                 let ROWS = [row(1, 2), row(3, 4)]\n\
                 let N = len(ROWS)\n\
                 print(\"drawn\", host_width() / N)\n",
            ),
            (
                "plain.ptl",
                "let ROWS = sort([3, 1, 2])\nstate n = 0\nn = n + len(ROWS)\nprint(n)\n",
            ),
            ("raises.ptl", "let ROWS = [1, 2]\nlet BAD = ROWS[0].missing.deeper\nprint(BAD)\n"),
        ],
    );
    // Without its host the script does not even link.
    let (_, err, code) = petal_in(&dir, &["run", "app.ptl"]);
    assert_ne!(code, 0, "{err}");

    let (out, err, code) = petal_in(&dir, &["run", "--static-only", "app.ptl"]);
    assert_eq!(code, 0, "{err}");
    assert!(!out.contains("drawn"), "{out}");
    assert!(err.contains("static audit: built 2 static declarations alone"), "{err}");
    assert!(err.contains("0 failures"), "{err}");

    let (out, err, code) = petal_in(&dir, &["run", "--report", "static", "plain.ptl"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains('3'), "{out}");
    assert!(err.contains("static audit: 1 static declarations"), "{err}");
    assert!(err.contains("0 failures"), "{err}");

    // A build that raises fails, and the audit names the declaration.
    let (_, err, code) = petal_in(&dir, &["run", "--static-only", "raises.ptl"]);
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("1 failure") && err.contains("BAD (") && err.contains(") raised:"), "{err}");
}

/// `petal --version` says which build this is: the version, the commit and
/// its date, and the build date. A stale binary gives no other sign.
#[test]
fn version_prints_the_commit_and_the_build_date() {
    for flag in ["--version", "version", "-V"] {
        let (out, err, code) = petal(&[flag]);
        assert_eq!(code, 0, "{err}");
        let line = out.trim();
        assert_eq!(line, petal::version::describe(), "{flag}");
        assert!(line.starts_with("petal 0."), "{line}");
        assert!(line.contains(", built 20"), "{line}");
        assert_eq!(out.lines().count(), 1, "{out}");
    }
    // In a checkout the commit is a real one. (A source tree with no `.git`,
    // unpacked from an archive, says `unknown` or what its VENDORED.md names.)
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    if root.join(".git").exists() {
        let commit = petal::version::GIT_COMMIT;
        assert_ne!(commit, "unknown");
        let hash = commit.trim_end_matches("-dirty");
        assert!(hash.len() == 10 && hash.bytes().all(|b| b.is_ascii_hexdigit()), "{commit}");
        assert_eq!(petal::version::GIT_DATE.len(), 10);
    }
}

/// `petal run --report profile` reports by source line too: native time by calling
/// line, the slow native calls, and allocations by line. `profile:<us>`
/// moves the slow threshold.
#[test]
fn profile_reports_by_source_line() {
    let src = "let rows = for i in range(0, 50) do\n  {id: i, name: \"n\" ++ str(i)}\nend\nprint(len(rows))";
    let (out, err, code) = petal(&["run", "--report", "profile", "-e", src]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.trim(), "50");
    assert!(err.contains("natives by calling line:"), "{err}");
    let str_line = err
        .lines()
        .find(|l| l.trim_start().starts_with("str ") && l.contains(":2 "))
        .unwrap_or_else(|| panic!("no `str` call site on line 2 in:\n{err}"));
    assert!(str_line.contains("50 calls"), "{str_line}");
    assert!(err.contains("allocations by line ("), "{err}");
    let alloc_line = err
        .lines()
        .skip_while(|l| !l.contains("allocations by line"))
        .find(|l| l.contains(":2 "))
        .unwrap_or_else(|| panic!("line 2 allocates nothing in:\n{err}"));
    assert!(alloc_line.contains("map 50"), "{alloc_line}");

    // A threshold nothing reaches lists no slow call; the rest is still there.
    let (_, err, code) = petal(&["run", "--report", "profile:60000000", "-e", src]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("natives by calling line:"), "{err}");
    assert!(!err.contains("or longer, by calling line"), "{err}");
    // A threshold of zero lists every timed call.
    let (_, err, _) = petal(&["run", "--report", "profile:0", "-e", src]);
    assert!(err.contains("native calls of 0.0 µs or longer"), "{err}");
    assert!(err.contains("50 of 50"), "{err}");

    let (_, err, code) = petal(&["run", "--report", "profile:soon", "-e", src]);
    assert_ne!(code, 0);
    assert!(err.contains("Invalid report 'profile:soon'"), "{err}");
}

/// `--term NAME` is the binding the source writes, not a function's
/// capture of it: the capture has no location, is `<not executed>` until
/// the function runs, and its forward walk never leaves the function.
#[test]
fn a_term_name_is_the_top_level_binding_not_its_capture() {
    let dir = dir_with(
        "term-capture",
        &[(
            "shop.ptl",
            "let TAX = 0.2\nfn order_total(items)\n  let sum = items[0] + items[1]\n  sum * (1 + TAX)\nend\nlet total = order_total([10, 20])\nprint(total)\n",
        )],
    );
    let (out, err, code) = petal_in(&dir, &["explain", "--term", "TAX", "shop.ptl"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("TAX [line 1"), "{out}");
    assert!(out.contains("= 0.2"), "{out}");
    let (out, err, code) =
        petal_in(&dir, &["graph", "--term", "TAX", "--direction", "forward", "shop.ptl"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains(" total"), "the forward walk reaches `total`: {out}");
}

/// `run --trace` printed nothing; it is gone, and says what to use.
#[test]
fn run_trace_is_removed_with_a_pointer() {
    let (_, err, code) = petal(&["run", "--trace", "-e", "print(1)"]);
    assert_ne!(code, 0);
    assert!(err.contains("--record-trace"), "{err}");
}

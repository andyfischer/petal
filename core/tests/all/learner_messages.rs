//! Check-time and run-time messages for the mistakes coding agents made
//! while learning Petal from the CLI alone (the agent-eval harness,
//! tools/agent-eval.ts): each names the Petal way to write the thing.
//! The parse-time ones are in `parse_hints.rs`.

use petal::diagnostic::Diagnostic;
use petal::env::Env;

/// The diagnostics of compiling `src`.
fn diagnostics(src: &str) -> Vec<Diagnostic> {
    let mut env = Env::new();
    let pid = env.load_program(src).unwrap_or_else(|e| panic!("{src}\n-- {e}"));
    env.get_program(pid).unwrap().warnings.clone()
}

fn messages(src: &str) -> Vec<String> {
    diagnostics(src).into_iter().map(|d| d.message).collect()
}

/// The error running `src` stops with.
fn run_err(src: &str) -> String {
    let mut env = Env::new();
    let pid = env.load_program(src).unwrap_or_else(|e| panic!("{src}\n-- {e}"));
    let sid = env.create_stack(pid).unwrap();
    env.run(sid).expect_err("expected a run-time error").to_string()
}

/// Run `src` and return what it printed.
fn run(src: &str) -> Vec<String> {
    let mut env = Env::new();
    let pid = env.load_program(src).unwrap_or_else(|e| panic!("{src}\n-- {e}"));
    let sid = env.create_stack(pid).unwrap();
    env.run(sid).unwrap_or_else(|e| panic!("{src}\n-- {e}"));
    env.take_output()
}

#[test]
fn adding_a_string_and_a_number_names_concatenation() {
    let err = run_err("fn f()\n  3\nend\nprint(\"average: \" + f())\n");
    assert!(err.contains("Cannot add string and int"), "{err}");
    assert!(err.contains("use ++ to concatenate"), "{err}");
    assert!(err.contains("\"average: {x}\""), "{err}");
    let err = run_err("fn f()\n  1.5\nend\nprint(f() + \"s\")\n");
    assert!(err.contains("Cannot add float and string — use ++"), "{err}");
    // Other operators keep the plain message.
    let err = run_err("fn f()\n  3\nend\nprint(\"a\" - f())\n");
    assert!(err.contains("Cannot subtract string and int"), "{err}");
    assert!(!err.contains("++"), "{err}");
}

#[test]
fn an_arity_error_on_a_fn_that_hides_a_builtin_says_so() {
    let src = "fn remove(a, b, c)\n  a\nend\nlet m = {a: 1}\nprint(remove(m, \"a\"))\n";
    let found = messages(src);
    let msg = found
        .iter()
        .find(|m| m.contains("`remove` expects 3 arguments, got 2"))
        .unwrap_or_else(|| panic!("{found:?}"));
    assert!(msg.contains("your `fn remove` hides the builtin `remove(record, key)`"), "{msg}");
    assert!(msg.contains("`import core` and write `core.remove(…)`"), "{msg}");
    // With the import, `core.remove` reaches the builtin.
    let src = "import core\nfn remove(a, b, c)\n  a\nend\nlet m = {a: 1, b: 2}\nprint(core.remove(m, \"a\"))\n";
    assert_eq!(run(src), ["{ b: 2 }"]);
}

#[test]
fn an_arity_error_on_a_fn_with_no_builtin_namesake_has_no_note() {
    let found = messages("fn area(a, b)\n  a * b\nend\nprint(area(1))\n");
    assert!(found.iter().any(|m| m.contains("`area` expects 2 arguments, got 1")), "{found:?}");
    assert!(!found.iter().any(|m| m.contains("hides the builtin")), "{found:?}");
}

#[test]
fn core_without_its_import_says_what_core_is() {
    let found = messages("let m = {a: 1}\nprint(core.remove(m, \"a\"))\n");
    let msg = found
        .iter()
        .find(|m| m.contains("undefined variable `core`"))
        .unwrap_or_else(|| panic!("{found:?}"));
    assert!(msg.contains("`core` names the builtins after `import core`"), "{msg}");
}

#[test]
fn set_at_on_a_list_is_flagged_and_names_index_assignment() {
    let src = "let xs = [1, 2]\nlet ys = set_at(xs, 0, 5)\nprint(ys)\n";
    let found = messages(src);
    assert!(
        found.iter().any(|m| m.contains("argument 1 to `set_at`: expected `f64_array`, found `list`")
            && m.contains("for a list write `xs[i] = v`")),
        "{found:?}"
    );
    let err = run_err(src);
    assert!(
        err.contains("Cannot set_at() on list: set_at takes an f64_array; for a list write `xs[i] = v`"),
        "{err}"
    );
    // ...and what it names works on a `let` list.
    assert_eq!(run("let xs = [1, 2]\nxs[0] = 5\nprint(xs)\n"), ["[5, 2]"]);
    // An f64_array is still fine.
    let found = messages("let a = f64_array(3)\nlet b = set_at(a, 1, 5.5)\nprint(b[1])\n");
    assert!(!found.iter().any(|m| m.contains("set_at")), "{found:?}");
}

#[test]
fn elsif_warns_at_check_time() {
    let found = diagnostics("let a = 1\nif a > 1 then\n  print(1)\nelsif a > 0 then\n  print(2)\nend\n");
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(!found[0].is_error());
    assert!(found[0].message.starts_with("`elsif` is deprecated; write `else if`"), "{}", found[0].message);
    assert_eq!((found[0].span.start.line, found[0].span.start.column), (4, 1));
    // A field named `elsif` is not the keyword.
    assert!(diagnostics("let r = {elsif: 1}\nprint(r.elsif)\n").is_empty());
}

#[test]
fn string_escapes_r_0_and_unicode() {
    assert_eq!(run("print(len(\"a\\rb\"))\nprint(len(\"\\0\"))\nprint(\"\\u{e9}\\u{1F600}\")\n"), [
        "3", "1", "é😀"
    ]);
    // The carriage return is the character itself, so a split on it works.
    assert_eq!(run("print(len(split(\"a\\r\\nb\", \"\\r\")))\n"), ["2"]);
}

#[test]
fn an_unknown_escape_is_kept_and_warned_about() {
    let src = "let p = \"\\d+\"\nprint(p)\n";
    assert_eq!(run(src), ["\\d+"]);
    let found = diagnostics(src);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(!found[0].is_error());
    assert!(found[0].message.starts_with("unknown escape `\\d`"), "{}", found[0].message);
    assert!(found[0].message.contains("raw string"), "{}", found[0].message);
    assert_eq!((found[0].span.start.line, found[0].span.start.column), (1, 10));
    // A raw string and a doubled backslash say it on purpose.
    assert!(diagnostics("let p = \"\"\"\\d+\"\"\"\nlet q = \"\\\\d+\"\nprint(p ++ q)\n").is_empty());
}

/// The first error of a compile of `src`.
fn first_error(src: &str) -> String {
    let mut env = Env::new();
    match env.load_program(src) {
        Err(e) => e.to_string(),
        Ok(pid) => {
            let p = env.get_program(pid).unwrap();
            p.warnings
                .iter()
                .find(|d| d.severity == petal::diagnostic::Severity::Error)
                .map(|d| d.message.clone())
                .unwrap_or_else(|| panic!("no error for {src:?}"))
        }
    }
}

/// A write with the wrong keyword gets the fix `petal lint` keeps: lint's
/// `prefer-let` turns a `var` no nested function mentions into a `let`, so
/// `var` + `set` is only advised for a write from a nested function.
#[test]
fn a_write_keyword_mismatch_offers_the_fix_lint_keeps() {
    // `x = …` on a `var` in its own function: `let` first, `set` as the alternative.
    let e = first_error("var w = 0\nfor i in [1, 2] do w = w + i end\nprint(w)\n");
    assert!(e.contains("`w` is a `var`, which is written with `set w = ...`"), "{e}");
    assert!(e.contains("declare it `let w = ...` instead and keep `w = ...`"), "{e}");
    // `x = …` on a `var` from a nested function: `set` is the fix.
    let e = first_error("var z = 0\nlet f = fn() z = 1 end\nf()\nprint(z)\n");
    assert!(e.contains("`z` is a `var` declared outside this function"), "{e}");
    assert!(e.contains("`set z = ...`"), "{e}");
    assert!(!e.contains("let z"), "{e}");
    // `set x = …` on a `let` in its own function: plain `=`, no `var`.
    let e = first_error("let a = 1\nset a = 2\nprint(a)\n");
    assert!(e.contains("`a` is not a `var`; write `a = ...`"), "{e}");
    assert!(!e.contains("var a"), "{e}");
    // `set x = …` on a `let` from a nested function: it must become a `var`.
    let e = first_error("let z = 0\nlet f = fn() set z = 1 end\nf()\nprint(z)\n");
    assert!(e.contains("`z` is not a `var`"), "{e}");
    assert!(e.contains("declare it `var z = ...`"), "{e}");
}

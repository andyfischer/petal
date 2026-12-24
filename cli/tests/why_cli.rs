//! `petal why`, `petal affects`, the trace under a failed run or test, and
//! `petal run --save` / `--from` / `--vars`.

mod common;

use std::path::PathBuf;

use common::petal_in;

const PAY: &str = "\
fn rate(hours) if hours > 40 then 1.5 else 1.0 end
fn pay(hours, base)
  let r = rate(hours)
  hours * base * r
end
let total = pay(45, 20)
print(\"Total {total} euro\")
test \"overtime\" do
  expect_eq(total, 950)
end
";

fn dir_with(tag: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = common::fresh_dir(tag);
    for (name, contents) in files {
        std::fs::write(dir.join(name), contents).unwrap();
    }
    dir
}

/// The labels and values of an answer, without places: `total = 1350.0`.
fn steps(out: &str) -> Vec<String> {
    out.lines().map(|l| l.trim().split("   ").next().unwrap_or("").trim().to_string()).collect()
}

fn why(tag: &str, code: &str, query: &str) -> String {
    let d = dir_with(tag, &[("a.ptl", code)]);
    let (out, err, code) = petal_in(&d, &["why", query, "a.ptl"]);
    assert_eq!(code, 0, "{out}{err}");
    out
}

#[test]
fn why_follows_a_value_through_calls_and_the_branch_taken() {
    let out = why("why-calls", PAY, "total");
    assert_eq!(
        steps(&out),
        ["total = 1350.0  (from pay(hours: 45, base: 20))", "r = 1.5  (from rate(hours: 45))", "hours > 40 = true"],
        "{out}"
    );
    assert!(out.contains("a.ptl:6  let total = pay(45, 20)"), "{out}");
    assert!(out.contains("a.ptl:3  let r = rate(hours)"), "{out}");
    // The program's own output is not in the way.
    assert!(!out.contains("euro"), "{out}");
}

#[test]
fn why_starts_from_a_local_a_line_a_function_or_printed_text() {
    for (tag, query) in [("local", "pay.r"), ("line", "a.ptl:3")] {
        let out = why(tag, PAY, query);
        assert!(out.starts_with("r = 1.5"), "{query}: {out}");
    }
    let out = why("fn", PAY, "rate");
    assert!(out.starts_with("r = 1.5  (from rate(hours: 45))"), "{out}");
    let out = why("text", PAY, "Total 1350");
    assert!(out.starts_with("printed: Total 1350.0 euro\ntotal = 1350.0"), "{out}");
}

/// Each call of a recursive function has its own values.
#[test]
fn why_keeps_the_calls_of_a_recursive_function_apart() {
    let code = "fn fact(n)\n  let before = n\n  if n < 2 then return 1 end\n  let rest = fact(n - 1)\n  before * rest\nend\nlet f = fact(4)\n";
    let out = why("why-rec", code, "f");
    assert!(out.contains("before = 4"), "{out}");
    assert!(out.contains("rest = 6  (from fact(n: 3))"), "{out}");
    assert!(out.contains("rest = 2  (from fact(n: 2))"), "{out}");
}

#[test]
fn why_names_the_set_that_wrote_a_var_and_the_field_a_value_came_from() {
    let code = "var n = 0\nfn bump(k) set n = get n + k end\nlet a = {step: 3}\nbump(a.step)\nbump(4)\nlet last = get n\n";
    let out = why("why-var", code, "last");
    assert!(out.contains("n = 7  (set here)"), "{out}");
    assert!(out.contains("n = 3  (set here)"), "{out}");
    let code = "let base = 12\nlet item = {name: \"a\", price: base}\nfn cost(i) i.price * 2 end\nlet c = cost(item)\n";
    let out = why("why-field", code, "c");
    assert!(out.contains("i.price = 12"), "{out}");
    assert!(out.contains("base = 12"), "{out}");
    assert!(!out.contains("name:") || out.contains("i: {"), "{out}");
}

#[test]
fn why_follows_a_loop_and_the_run_it_is_asked_about() {
    let code = "let xs = [1, 2, 3]\nlet sum = 0\nfor x in xs do\n  sum = sum + x\nend\nlet twice = sum * 2\n";
    let out = why("why-loop", code, "twice");
    assert!(out.contains("sum = 6"), "{out}");
    assert!(out.contains("x = 3  (xs[2])"), "{out}");
    let d = dir_with("why-runs", &[("a.ptl", "state n = 0\nn += 2\nlet m = n\n")]);
    let (out, _, _) = petal_in(&d, &["why", "m", "--runs", "3", "a.ptl"]);
    assert!(out.starts_with("m = 6"), "{out}");
}

/// The question is about one number, so the answer leaves out the lists,
/// records and callbacks that only carried it.
#[test]
fn why_follows_one_element_through_lists_records_and_callbacks() {
    let code = "fn area(i) {id: i, y: i * 10}\nlet lists = for i in range(3) do [area(i), area(i + 5)]\nlet all = flat_map(lists, fn(x) -> x)\nlet sorted = sort_by(all, fn(a) -> 0 - a.y)\nlet y = prepend(sorted, area(9))[2].y\nlet shown = map([\"id\", \"y\"], fn(k) -> sorted[1][k])\nprint(join(map(shown, fn(n) -> \"<{n}>\"), \" \"))\n";
    let out = why("why-part", code, "y");
    assert_eq!(steps(&out), ["y = 60", "i = 6  (passed in here)", "i = 1"], "{out}");
    // Quoting a number asks about that number, not its line.
    let out = why("why-quoted", code, "<60>");
    assert!(out.starts_with("printed: <6> <60>\n"), "{out}");
    assert!(out.contains("i = 6  (passed in here)"), "{out}");
    assert!(!out.contains("<6> =") && out.lines().count() < 8, "{out}");
}

/// A list changed in place later is shown as it was when it was used, and a
/// number carried through many passes of a loop is followed all the way.
#[test]
fn why_shows_values_as_they_were_and_goes_back_through_long_loops() {
    let code = "let w = {n: [5], tick: 0}\nlet early = w.n[0] * 2\nfor i in range(3000) do\n  w.tick += 1\nend\nlet late = w.n[0]\nw.n[0] = 7\nlet last = w.n\n";
    let out = why("why-late", code, "late");
    assert!(out.starts_with("late = 5") && out.contains("a.ptl:1  let w"), "{out}");
    let out = why("why-early", code, "early");
    assert!(out.contains("w.n[0] = 5"), "{out}");
}

/// Text is searched for as it is printed, so a line early in a long run is
/// still in the trace when the run ends.
#[test]
fn why_finds_text_printed_early_in_a_long_run() {
    let code = "let first = 6 * 7\nprint(\"first {first}\")\nlet n = 0\nfor i in range(400000) do\n  n += i\nend\n";
    let out = why("why-long", code, "first 42");
    assert!(out.contains("first = 42"), "{out}");
}

#[test]
fn why_says_what_it_can_be_asked() {
    let d = dir_with("why-miss", &[("a.ptl", PAY)]);
    let (_, err, code) = petal_in(&d, &["why", "totals", "a.ptl"]);
    assert_eq!(code, 1);
    assert!(err.contains("Names like it: total"), "{err}");
    assert!(err.contains("`petal why \"Total 950\" a.ptl`"), "{err}");
    // Either order, and the old option.
    for args in [&["why", "a.ptl", "total"][..], &["why", "--term", "total", "a.ptl"]] {
        let (out, err, _) = petal_in(&d, args);
        assert!(out.starts_with("total = 1350.0"), "{args:?}: {out}{err}");
    }
    let (out, _, _) = petal_in(&d, &["why", "total", "--json", "a.ptl"]);
    let json: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(json["steps"][0]["label"], "total");
    assert_eq!(json["steps"][0]["from"][0]["value"], "1.5");
}

#[test]
fn a_failed_check_shows_where_its_value_came_from() {
    let d = dir_with("why-test", &[("a.ptl", PAY)]);
    let (out, _, code) = petal_in(&d, &["test", "a.ptl"]);
    assert_eq!(code, 1);
    let at = out.find("expected 950, got 1350.0").unwrap_or_else(|| panic!("{out}"));
    assert!(out[at..].contains("total = 1350.0  (from pay(hours: 45, base: 20))"), "{out}");
    assert!(out[at..].contains("r = 1.5"), "{out}");
}

#[test]
fn a_runtime_error_shows_where_its_values_came_from() {
    let code = "let staff = [{name: \"Ann\", hours: 45}, {name: \"Bo\"}]\nfn pay(p) p.hours * 20 end\nfor p in staff do print(\"{p.name} {pay(p)}\") end\n";
    let d = dir_with("why-error", &[("a.ptl", code)]);
    let (out, err, code) = petal_in(&d, &["run", "a.ptl"]);
    assert_eq!((out.as_str(), code), ("Ann 900\n", 1), "the second run prints nothing: {err}");
    let at = err.find("Where the values came from:").unwrap_or_else(|| panic!("{err}"));
    assert!(err[at..].contains("p = {name: \"Bo\"}  (passed in here)"), "{err}");
    assert!(err[at..].contains("(staff[1])"), "{err}");
    let (out, _, _) = petal_in(&d, &["why", "error", "a.ptl"]);
    assert!(out.contains("(staff[1])"), "{out}");
    // Bare errors stay bare: tools compare them.
    let (_, err, _) = petal_in(&d, &["run", "--error-format", "bare", "a.ptl"]);
    assert!(!err.contains("Where the values"), "{err}");
}

#[test]
fn affects_lists_the_lines_a_change_reaches() {
    let code = "let TAX = 0.2\nlet other = 5\nfn taxed(x) x * (1 + TAX) end\nlet t = taxed(10)\nprint(\"t {t}\")\nprint(other)\n";
    let d = dir_with("affects", &[("a.ptl", code)]);
    let (out, err, code) = petal_in(&d, &["affects", "TAX", "a.ptl"]);
    assert_eq!(code, 0, "{err}");
    for line in ["a.ptl:3 ", "a.ptl:4 ", "a.ptl:5 "] {
        assert!(out.contains(line), "{line}: {out}");
    }
    assert!(!out.contains("a.ptl:6"), "{out}");
    assert!(out.contains("3 lines (1 print)"), "{out}");
    let (_, err, code) = petal_in(&d, &["affects", "tx", "a.ptl"]);
    assert_eq!(code, 1);
    assert!(err.contains("No binding or function named 'tx'"), "{err}");
}

#[test]
fn affects_follows_an_argument_into_the_function() {
    let code = "let rate = 2\nfn double(x)\n  let y = x * 2\n  print(y)\n  0\nend\nlet z = double(rate)\n";
    let d = dir_with("affects-arg", &[("a.ptl", code)]);
    let (out, _, _) = petal_in(&d, &["affects", "rate", "a.ptl"]);
    assert!(out.contains("a.ptl:3 "), "{out}");
    assert!(out.contains("a.ptl:4 "), "{out}");
}

#[test]
fn from_starts_at_a_saved_state_and_never_writes_it() {
    let d = dir_with("save-from", &[("a.ptl", "state n = 0\nn += 1\nprint(n)\n")]);
    let (out, err, code) = petal_in(&d, &["run", "--runs", "3", "--save", "s.json", "a.ptl"]);
    assert_eq!((out.as_str(), code), ("1\n2\n3\n", 0), "{err}");
    let before = std::fs::read(d.join("s.json")).unwrap();
    for _ in 0..2 {
        let (out, err, _) = petal_in(&d, &["run", "--from", "s.json", "a.ptl"]);
        assert_eq!(out, "4\n", "{err}");
        assert!(!err.contains("warning"), "{err}");
    }
    assert_eq!(std::fs::read(d.join("s.json")).unwrap(), before);
    petal_in(&d, &["run", "--from", "s.json", "--save", "t.json", "a.ptl"]);
    let (out, _, _) = petal_in(&d, &["run", "--from", "t.json", "a.ptl"]);
    assert_eq!(out, "5\n");
    let (_, err, code) = petal_in(&d, &["run", "--from", "none.json", "a.ptl"]);
    assert_eq!(code, 1);
    assert!(err.contains("no such file"), "{err}");
}

#[test]
fn vars_prints_values_without_functions() {
    let d = dir_with("vars", &[("a.ptl", PAY)]);
    let (out, _, _) = petal_in(&d, &["run", "--vars", "a.ptl"]);
    assert!(out.contains("pay.r ") && out.contains("total "), "{out}");
    assert!(!out.contains("<function>") && !out.contains("__test"), "{out}");
}

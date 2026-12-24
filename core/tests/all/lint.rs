// Source→source regression tests for `petal lint` (core/src/lint/) and the
// `petal fmt` layout it is followed by (core/src/fmt/).
//
// Every case asserts the exact output of "fix, then format" for a given input
// source — `lint --fix` followed by `fmt` — so any behavior change in the
// re-indenter or a rewrite shows up as a readable string diff. `assert_lints_to` also re-lints its own output and
// asserts a fixed point, so idempotence is pinned by every positive case.
//
// Note on test sources: multi-line Petal programs are written as Rust string
// literals with real newlines starting at column 0, so what you see is
// byte-for-byte what the linter sees.

use petal::lint::{
    LintOptions, LintOutcome, NO_REDUNDANT_CAST, PREFER_COMPOUND_ASSIGN, PREFER_LET,
    PREFER_MATCH, PREFER_REPEAT, lint_source,
};

fn lint_outcome(src: &str) -> LintOutcome {
    lint_source(src, &LintOptions::default()).expect("lint_source should succeed")
}

fn lint(src: &str) -> String {
    petal::fmt::format_source(&lint_outcome(src).output).expect("fmt should succeed")
}

#[track_caller]
fn assert_lints_to(src: &str, expected: &str) {
    let out = lint(src);
    assert_eq!(out, expected, "lint output mismatch");
    let again = lint(&out);
    assert_eq!(again, out, "lint is not idempotent on its own output");
}

/// The source is already in house style: lint must not touch it.
#[track_caller]
fn assert_fixed_point(src: &str) {
    assert_lints_to(src, src);
}

// ═══════════════════════════════════════════════════════════════════════════
// Pass 1 — re-indentation
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn flat_fn_body_gets_indented() {
    assert_lints_to(
        "\
fn greet(name)
print(\"hi {name}\")
end
greet(\"petal\")
",
        "\
fn greet(name)
  print(\"hi {name}\")
end
greet(\"petal\")
",
    );
}

#[test]
fn over_indentation_is_flattened() {
    assert_lints_to(
        "\
fn f(a)
        if a then
                return 1
        end
        return 2
end
",
        "\
fn f(a)
  if a then
    return 1
  end
  return 2
end
",
    );
}

#[test]
fn tab_indentation_becomes_two_spaces() {
    assert_lints_to(
        "\
fn f()
\tlet x = 1
\t\tx
end
",
        "\
fn f()
  let x = 1
  x
end
",
    );
}

#[test]
fn nesting_adds_two_spaces_per_level() {
    assert_lints_to(
        "\
fn f(items)
for item in items do
if item > 0 then
while item > 0 do
print(item)
end
end
end
end
",
        "\
fn f(items)
  for item in items do
    if item > 0 then
      while item > 0 do
        print(item)
      end
    end
  end
end
",
    );
}

#[test]
fn elsif_and_else_align_with_their_if() {
    assert_lints_to(
        "\
fn describe(n)
if n < 0 then
\"negative\"
   elsif n == 0 then
\"zero\"
      else
\"positive\"
end
end
",
        "\
fn describe(n)
  if n < 0 then
    \"negative\"
  elsif n == 0 then
    \"zero\"
  else
    \"positive\"
  end
end
",
    );
}

#[test]
fn match_arrow_arms_indent_one_level() {
    assert_lints_to(
        "\
fn label(n)
match n
when 0 -> \"zero\"
when 1 -> \"one\"
when _ -> \"many\"
end
end
",
        "\
fn label(n)
  match n
    when 0 -> \"zero\"
    when 1 -> \"one\"
    when _ -> \"many\"
  end
end
",
    );
}

#[test]
fn match_do_arm_bodies_indent_one_deeper() {
    assert_lints_to(
        "\
let r = match 2
when 1 do
print(\"one\")
true
end
when _ -> false
end
",
        "\
let r = match 2
  when 1 do
    print(\"one\")
    true
  end
  when _ -> false
end
",
    );
}

#[test]
fn when_guard_if_does_not_open_a_block() {
    assert_lints_to(
        "\
fn f(t)
match t
when x if x < 0 -> \"neg\"
when x if x > 0 do
print(x)
\"pos\"
end
when _ -> \"zero\"
end
end
",
        "\
fn f(t)
  match t
    when x if x < 0 -> \"neg\"
    when x if x > 0 do
      print(x)
      \"pos\"
    end
    when _ -> \"zero\"
  end
end
",
    );
}

#[test]
fn enum_variants_indent_one_level() {
    assert_lints_to(
        "\
enum Light
Red,
Yellow,
Green(brightness),
end
",
        "\
enum Light
  Red,
  Yellow,
  Green(brightness),
end
",
    );
}

#[test]
fn multiline_list_and_record_indent_one_level() {
    assert_lints_to(
        "\
let xs = [
1,
2,
3
]
let point = {
x: 1,
y: 2
}
",
        "\
let xs = [
  1,
  2,
  3
]
let point = {
  x: 1,
  y: 2
}
",
    );
}

#[test]
fn multiline_call_args_indent_and_closer_realigns() {
    assert_lints_to(
        "\
print(
1,
2
)
",
        "\
print(
  1,
  2
)
",
    );
}

#[test]
fn closer_run_realigns_with_the_opening_line() {
    // `column([` opens two constructs on one line; its contents indent once
    // and the `])` run realigns with the opening line.
    assert_lints_to(
        "\
layout(
column([
editor(),
toolbar()
])
)
",
        "\
layout(
  column([
    editor(),
    toolbar()
  ])
)
",
    );
}

#[test]
fn arrow_lambda_stays_inline() {
    assert_fixed_point(
        "\
let doubled = map([1, 2, 3], fn(x) -> x * 2)
let evens = filter([1, 2, 3, 4], fn(x) -> x % 2 == 0)
",
    );
}

#[test]
fn block_lambda_body_indents_and_end_closes() {
    assert_lints_to(
        "\
let f = fn(x)
let y = x * 2
y + 1
end
",
        "\
let f = fn(x)
  let y = x * 2
  y + 1
end
",
    );
}

#[test]
fn block_lambda_as_call_argument() {
    assert_lints_to(
        "\
let ys = map([1, 2], fn(x)
x * 10
end)
",
        "\
let ys = map([1, 2], fn(x)
  x * 10
end)
",
    );
}

#[test]
fn jsx_children_indent_and_close_tag_dedents() {
    assert_lints_to(
        "\
let e = <div class=\"box\">
<p>hi</p>
<br/>
</div>
",
        "\
let e = <div class=\"box\">
  <p>hi</p>
  <br/>
</div>
",
    );
}

#[test]
fn gt_inside_jsx_attribute_brace_is_not_a_tag_end() {
    // The full parser currently rejects `>` inside a JSX attribute brace, so
    // this case is pinned at the re-indenter layer (which is token-driven and
    // must not mistake that `>` for the end of the opening tag).
    let src = "\
let e = <div wide={x > 1}>
<p>y</p>
</div>
";
    let out = petal::fmt::reindent(src).expect("reindent");
    assert_eq!(
        out,
        "\
let e = <div wide={x > 1}>
  <p>y</p>
</div>
",
    );
}

#[test]
fn raw_string_interior_lines_are_untouched() {
    assert_lints_to(
        "\
fn banner()
let s = \"\"\"
   spaced   art
      more art
\"\"\"
s
end
",
        "\
fn banner()
  let s = \"\"\"
   spaced   art
      more art
\"\"\"
  s
end
",
    );
}

#[test]
fn comments_indent_with_their_block() {
    assert_lints_to(
        "\
fn f()
// leading comment
let x = 1 // trailing comment
    // over-indented comment
x
end
",
        "\
fn f()
  // leading comment
  let x = 1 // trailing comment
  // over-indented comment
  x
end
",
    );
}

#[test]
fn comment_only_file_is_a_fixed_point() {
    assert_fixed_point("// just a comment\n");
}

#[test]
fn trailing_whitespace_is_trimmed() {
    assert_lints_to(
        "let x = 1   \nlet y = 2\t\nprint(x + y)  \n",
        "let x = 1\nlet y = 2\nprint(x + y)\n",
    );
}

#[test]
fn whitespace_only_lines_become_empty() {
    assert_lints_to("let x = 1\n   \nprint(x)\n", "let x = 1\n\nprint(x)\n");
}

#[test]
fn interior_blank_lines_are_preserved() {
    assert_fixed_point(
        "\
fn f()

  let x = 1

  x
end
",
    );
}

#[test]
fn final_newline_is_added_and_eof_blanks_dropped() {
    assert_lints_to("let x = 1", "let x = 1\n");
    assert_lints_to("let x = 1\n\n\n\n", "let x = 1\n");
}

#[test]
fn empty_source_stays_empty() {
    assert_lints_to("", "");
}

#[test]
fn inline_if_expression_is_neutral() {
    assert_fixed_point(
        "\
let n = 42
let parity = if n % 2 == 0 then \"even\" else \"odd\" end
print(parity)
",
    );
}

#[test]
fn string_interpolation_is_neutral() {
    assert_fixed_point(
        "\
let total = 7
print(\"sum = {total + (3 * 2)} done\")
",
    );
}

#[test]
fn well_formatted_program_is_a_fixed_point() {
    assert_fixed_point(
        "\
// A realistic program already in house style.
enum Shape
  Circle(r),
  Square(s),
end

fn area(shape)
  match shape
    when Shape.Circle(r) -> 3 * r * r
    when Shape.Square(s) -> s * s
  end
end

fn describe(shapes)
  for s in shapes do
    print(\"area = {area(s)}\")
  end
end

describe([Shape.Circle(1), Shape.Square(2)])
",
    );
}

#[test]
fn kitchen_sink_reindent() {
    assert_lints_to(
        "\
enum Op
Inc,
Dec,
end
fn apply(op, n)
    match op
   when Op.Inc do
  n + 1
     end
     when Op.Dec -> n - 1
      end
end
fn run(ops)
let n = 0
for op in ops do
print(apply(op, n))
end
end
run([
Op.Inc,
Op.Dec
])
",
        "\
enum Op
  Inc,
  Dec,
end
fn apply(op, n)
  match op
    when Op.Inc do
      n + 1
    end
    when Op.Dec -> n - 1
  end
end
fn run(ops)
  let n = 0
  for op in ops do
    print(apply(op, n))
  end
end
run([
  Op.Inc,
  Op.Dec
])
",
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// Pass 2 — identity casts: `int(n)` where `n` is already an `int`
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn identity_cast_on_a_typed_local_is_dropped() {
    assert_lints_to(
        "\
let n = 5
let m = int(n)
print(m)
",
        "\
let n = 5
let m = n
print(m)
",
    );
}

#[test]
fn each_cast_builtin_drops_on_its_own_type() {
    assert_lints_to(
        "let a = int(1)\nlet b = float(1.5)\nlet c = str(\"hi\")\nprint([a, b, c])\n",
        "let a = 1\nlet b = 1.5\nlet c = \"hi\"\nprint([a, b, c])\n",
    );
}

/// The whole point of the rule: int arithmetic stays int (`7 / 2` is `3`), so
/// wrapping it is a no-op — while a float operand anywhere makes the cast real.
#[test]
fn int_arithmetic_needs_no_int_cast_but_float_arithmetic_does() {
    assert_lints_to(
        "let w = 100\nprint(int(w / 2))\n",
        "let w = 100\nprint(w / 2)\n",
    );
    assert_fixed_point("let w = 100\nprint(int(w * 0.6))\n");
}

/// `clamp` is int-preserving (405562a), so an all-int clamp is an `int`: the
/// redundant cast is the `int` and the `float` is a real conversion. The pair
/// is kept both ways round because it is the result *type* that decides, not
/// the spelling of the call.
#[test]
fn builtin_result_types_drive_the_rule() {
    assert_lints_to(
        "let v = clamp(3, 0, 10)\nprint(int(v))\n",
        "let v = clamp(3, 0, 10)\nprint(v)\n",
    );
    assert_fixed_point("let v = clamp(3, 0, 10)\nprint(float(v))\n");
    // One float argument makes the whole call a float, flipping which cast is
    // the identity.
    assert_lints_to(
        "let v = clamp(3.0, 0, 10)\nprint(float(v))\n",
        "let v = clamp(3.0, 0, 10)\nprint(v)\n",
    );
    // `len` is an int; `sqrt` is a float.
    assert_lints_to(
        "let xs = [1, 2]\nprint(int(len(xs)))\n",
        "let xs = [1, 2]\nprint(len(xs))\n",
    );
    assert_fixed_point("print(int(sqrt(2.0)))\n");
}

/// `round`/`floor`/`ceil`/`abs` preserve int-ness rather than producing one, so
/// the cast is redundant on an int and load-bearing on a float.
#[test]
fn type_preserving_math_builtins_follow_their_argument() {
    assert_lints_to(
        "let n = 5\nprint(int(round(n)))\n",
        "let n = 5\nprint(round(n))\n",
    );
    assert_fixed_point("print(int(round(2.5)))\n");
}

#[test]
fn nested_identity_casts_all_collapse() {
    assert_lints_to(
        "let n = 5\nprint(int(int(int(n))))\n",
        "let n = 5\nprint(n)\n",
    );
}

#[test]
fn parens_are_kept_where_precedence_needs_them() {
    // Operand of a binary op: the argument must stay grouped.
    assert_lints_to(
        "let n = 5\nprint(2 * int(n + 1))\n",
        "let n = 5\nprint(2 * (n + 1))\n",
    );
    // Already-delimited slots drop the parens entirely.
    assert_lints_to(
        "let n = 5\nlet m = int(n + 1)\nprint(m)\n",
        "let n = 5\nlet m = n + 1\nprint(m)\n",
    );
    assert_lints_to(
        "let n = 5\nprint(int(n + 1))\n",
        "let n = 5\nprint(n + 1)\n",
    );
}

/// An argument with an explicit comma on each side is unambiguous, so the
/// grouping goes away with the cast.
#[test]
fn comma_delimited_slots_drop_their_parens() {
    assert_lints_to(
        "let n = 5\nprint(int(n + 1), int(n + 2))\n",
        "let n = 5\nprint(n + 1, n + 2)\n",
    );
    assert_lints_to(
        "let n = 5\nprint([1, int(n + 1)])\n",
        "let n = 5\nprint([1, n + 1])\n",
    );
}

/// Commas are required between elements, so a list or argument slot is always
/// bounded by a real separator — `print(int(n + 1), int(n + 2))` cannot become
/// a single juxtaposed element once the parens go. The fix therefore always
/// applies here; it no longer has to inspect the source for real commas first.
#[test]
fn a_list_slot_drops_its_parens() {
    // Commas are required between elements, so a cast in a list/argument slot
    // is always separated from its neighbours: the parens can always go.
    assert_lints_to(
        "let n = 5\nprint(int(n + 1), int(n + 2))\n",
        "let n = 5\nprint(n + 1, n + 2)\n",
    );
    assert_lints_to(
        "let n = 5\nlet xs = [int(n + 1), 2]\nprint(xs)\n",
        "let n = 5\nlet xs = [n + 1, 2]\nprint(xs)\n",
    );
    assert_lints_to(
        "let n = 5\nlet r = { k: int(n + 1) }\nprint(r)\n",
        "let n = 5\nlet r = {k: n + 1}\nprint(r)\n",
    );
}

#[test]
fn a_trailing_comment_survives_the_rewrite() {
    assert_lints_to(
        "let n = 5\nlet m = int(n) // keep me\nprint(m)\n",
        "let n = 5\nlet m = n // keep me\nprint(m)\n",
    );
}

/// A comment between the argument and the closing paren would be inside the
/// text the fix deletes, so the span check rejects the edit and the cast stays.
#[test]
fn a_comment_inside_the_call_parens_blocks_the_fix() {
    assert_fixed_point("let n = 5\nlet m = int(n // why\n)\nprint(m)\n");
}

#[test]
fn casts_are_left_alone_when_the_type_is_unknown() {
    // A parameter with no annotation infers `any`: nothing is provable.
    assert_fixed_point("fn f(x)\n  int(x)\nend\nprint(f(1))\n");
    // A `var` cell may be re-`set` from anywhere, so its initializer says
    // nothing about what a read observes. (It has to be written from a
    // function, or the `var` rule would make it a `let`.)
    assert_fixed_point("var n = 5\nfn bump()\n  set n = 2.5\nend\nbump()\nprint(int(n))\n");
    // A user function of the same name shadows the builtin.
    assert_fixed_point("fn int(v)\n  v * 2\nend\nlet n = 5\nprint(int(n))\n");
    // So does a local binding.
    assert_fixed_point("let n = 5\nlet int = fn(v)\n  v\nend\nprint(int(n))\n");
}

#[test]
fn declared_types_make_the_rule_fire() {
    assert_lints_to(
        "fn f(x: int) -> int\n  int(x)\nend\nprint(f(1))\n",
        "fn f(x: int) -> int\n  x\nend\nprint(f(1))\n",
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// Both passes together, outcome metadata, and failure modes
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn casts_and_reindent_compose_in_one_pass() {
    assert_lints_to(
        "\
fn widths()
let w = 640
let cols = 4
let out = []
for i in range(0, cols) do
out = append(out, int(w / cols))
end
out
end
print(widths())
",
        "\
fn widths()
  let w = 640
  let cols = 4
  let out = []
  for i in range(0, cols) do
    out = append(out, w / cols)
  end
  out
end
print(widths())
",
    );
}

#[test]
fn outcome_reports_no_change_for_clean_source() {
    let src = "let x = 1\nprint(x)\n";
    let outcome = lint_outcome(src);
    assert!(!outcome.changed(src));
    assert!(outcome.findings.is_empty());
}

#[test]
fn outcome_counts_findings_per_rule() {
    // Layout alone is not a lint finding: that is `petal fmt`'s business.
    let src = "fn f()\nlet x = 1\nx\nend\n";
    let outcome = lint_outcome(src);
    assert!(outcome.findings.is_empty());
    assert!(!outcome.changed(src));

    let outcome = lint_outcome("let n = 5\nprint(int(n) + int(n))\n");
    assert_eq!(outcome.count(NO_REDUNDANT_CAST), 2);
    assert!(
        outcome.findings[0].message.contains("already an int"),
        "{:?}",
        outcome.findings
    );
}

/// A file whose imports can't resolve here still gets both passes: the cast
/// rule is a source-level analysis and needs no compile step. Names that come
/// from the unresolved import simply infer `any`, so nothing is proposed for
/// them.
#[test]
fn unresolvable_import_does_not_block_the_rules() {
    let outcome = lint_outcome(
        "\
import nosuchmodule
fn f()
let n = 5
int(n)
end
",
    );
    assert_eq!(outcome.count(NO_REDUNDANT_CAST), 1);
    assert_eq!(
        outcome.output,
        "\
import nosuchmodule
fn f()
  let n = 5
  n
end
",
    );
}

#[test]
fn unparseable_source_is_an_error() {
    assert!(lint_source("fn (", &LintOptions::default()).is_err());
    assert!(lint_source("let = 3\n", &LintOptions::default()).is_err());
}

// ═══════════════════════════════════════════════════════════════════════════
// Pass 3 — `if`/`elsif` chain to `match`
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn string_chain_becomes_a_match() {
    assert_lints_to(
        "\
fn object_kind(ch)
  if ch == \"@\" then \"spawn\"
  elsif ch == \"o\" then \"coin\"
  elsif ch == \"w\" then \"walker\"
  else nil
  end
end
",
        "\
fn object_kind(ch)
  match ch
    when \"@\" -> \"spawn\"
    when \"o\" -> \"coin\"
    when \"w\" -> \"walker\"
    when _ -> nil
  end
end
",
    );
}

/// An `if` that falls off the end yields nil, but a `match` with no arm left
/// is a runtime error — so the wildcard has to be written out.
#[test]
fn a_chain_with_no_else_gains_an_explicit_nil_arm() {
    assert_lints_to(
        "\
fn f(c)
  if c == \"a\" then 1
  elsif c == \"b\" then 2
  elsif c == \"c\" then 3
  end
end
",
        "\
fn f(c)
  match c
    when \"a\" -> 1
    when \"b\" -> 2
    when \"c\" -> 3
    when _ -> nil
  end
end
",
    );
}

#[test]
fn bool_and_nil_literals_convert() {
    assert_lints_to(
        "\
fn f(c)
  if c == true then \"yes\"
  elsif c == false then \"no\"
  elsif c == nil then \"unset\"
  else \"other\"
  end
end
",
        "\
fn f(c)
  match c
    when true -> \"yes\"
    when false -> \"no\"
    when nil -> \"unset\"
    when _ -> \"other\"
  end
end
",
    );
}

#[test]
fn a_field_path_is_a_valid_subject() {
    assert_lints_to(
        "\
fn f(ev)
  if ev.kind == \"down\" then 1
  elsif ev.kind == \"up\" then 2
  elsif ev.kind == \"move\" then 3
  else 0
  end
end
",
        "\
fn f(ev)
  match ev.kind
    when \"down\" -> 1
    when \"up\" -> 2
    when \"move\" -> 3
    when _ -> 0
  end
end
",
    );
}

/// A numeric literal pattern matches what the literal is `==` to (`when 1`
/// matches `1.0`, as `n == 1` is true of it), so a numeric chain converts
/// like any other — and takes the same arm for a float subject.
#[test]
fn a_numeric_chain_becomes_a_match_that_takes_the_same_arms() {
    let chain = "\
fn f(n)
  if n == 1 then \"a\"
  elsif n == 2.5 then \"b\"
  elsif n == 3 then \"c\"
  else \"z\"
  end
end
";
    let matched = "\
fn f(n)
  match n
    when 1 -> \"a\"
    when 2.5 -> \"b\"
    when 3 -> \"c\"
    when _ -> \"z\"
  end
end
";
    assert_lints_to(chain, matched);
    let probe = "print(f(1), f(1.0), f(2.5), f(3.0), f(4), f(\"1\"), f(nil))\n";
    let run = |body: &str| {
        let mut env = petal::env::Env::new();
        env.run_source(&format!("{body}{probe}")).unwrap();
        env.take_output()
    };
    assert_eq!(run(chain), ["a a b c z z z"]);
    assert_eq!(run(matched), run(chain));
}

/// A chain written on one line closes on that line; the `match` it becomes
/// closes on a line of its own, with or without an `else` to carry over.
#[test]
fn a_one_line_chain_becomes_a_match_that_closes_on_its_own_line() {
    assert_lints_to(
        "fn f(x)\n  let r = if x == 1 then \"a\" elsif x == 2 then \"b\" elsif x == 3 then \"c\" else \"d\" end\n  r\nend\n",
        "fn f(x)\n  let r = match x\n    when 1 -> \"a\"\n    when 2 -> \"b\"\n    when 3 -> \"c\"\n    when _ -> \"d\"\n  end\n  r\nend\n",
    );
    assert_lints_to(
        "fn f(x)\n  let r = if x == 1 then \"a\" elsif x == 2 then \"b\" elsif x == 3 then \"c\" end\n  r\nend\n",
        "fn f(x)\n  let r = match x\n    when 1 -> \"a\"\n    when 2 -> \"b\"\n    when 3 -> \"c\"\n    when _ -> nil\n  end\n  r\nend\n",
    );
}

/// An arm whose body is a block over several lines starts that block on its
/// own line, so its branches indent as a body rather than level with the arms.
#[test]
fn a_block_bodied_arm_starts_its_block_on_its_own_line() {
    assert_lints_to(
        "\
fn f(mode, hit)
  if mode == \"inspect\" then if hit then
    print(1)
    print(2)
  end
  elsif mode == \"demolish\" then print(3)
  elsif mode == \"place\" then print(4)
  else
    if hit then
      print(5)
    end
  end
  nil
end
",
        "\
fn f(mode, hit)
  match mode
    when \"inspect\" ->
      if hit then
        print(1)
        print(2)
      end
    when \"demolish\" -> print(3)
    when \"place\" -> print(4)
    when _ ->
      if hit then
        print(5)
      end
  end
  nil
end
",
    );
}

/// A `"{…}"` hole holds one line, and the `match` is several: a chain
/// written inside a string is left alone, where rewriting it used to produce
/// a file that does not lex.
#[test]
fn a_chain_inside_a_string_stays_an_if() {
    assert_fixed_point(
        "fn f(x)\n  \"is {if x == 1 then \"a\" elsif x == 2 then \"b\" elsif x == 3 then \"c\" else \"d\" end}\"\nend\n",
    );
}

/// A name on the right is not a literal: `when limit` would bind `limit`
/// rather than compare against it.
#[test]
fn a_chain_against_names_stays_an_if() {
    assert_fixed_point(
        "\
fn f(n, a, b, c)
  if n == a then 1
  elsif n == b then 2
  elsif n == c then 3
  else 4
  end
end
",
    );
}

/// Two arms is `if … else … end`, which is the plainer spelling.
#[test]
fn a_two_arm_chain_stays_an_if() {
    assert_fixed_point(
        "\
fn f(c)
  if c == \"a\" then 1
  elsif c == \"b\" then 2
  else 3
  end
end
",
    );
}

#[test]
fn a_chain_over_two_different_subjects_stays_an_if() {
    assert_fixed_point(
        "\
fn f(c, d)
  if c == \"a\" then 1
  elsif d == \"b\" then 2
  elsif c == \"c\" then 3
  else 4
  end
end
",
    );
}

/// `match` reads the subject once where the chain read it per arm, so nothing
/// that could compute is moved into the head. (`key` is a parameter so the
/// missing-import lint does not reach for a bundled library's `key`.)
#[test]
fn a_call_subject_stays_an_if() {
    assert_fixed_point(
        "\
fn f(key)
  if key() == \"a\" then 1
  elsif key() == \"b\" then 2
  elsif key() == \"c\" then 3
  else 4
  end
end
",
    );
}

/// The rule is about lookups. A chain with a block of statements for a
/// branch is control flow, and is left as its author wrote it.
#[test]
fn a_multi_statement_arm_stays_an_if() {
    assert_fixed_point(
        "\
fn f(c)
  if c == \"a\" then
    print(1)
    print(2)
  elsif c == \"b\" then 2
  elsif c == \"c\" then 3
  else 4
  end
end
",
    );
}

/// A comment in the glue between arms has no home in the `match`, so the whole
/// chain is skipped rather than dropping it. (The re-indenter still moves the
/// comment line, so this is not a fixed point — what matters is that the
/// `elsif`s survive and the comment is still there.)
#[test]
fn a_comment_between_arms_blocks_the_fix() {
    let outcome = lint_outcome(
        "\
fn f(c)
  if c == \"a\" then 1
  elsif c == \"b\" then 2
  // fall through to c
  elsif c == \"c\" then 3
  else 4
  end
end
",
    );
    assert_eq!(outcome.count(PREFER_MATCH), 0);
    assert!(outcome.output.contains("elsif"), "{}", outcome.output);
    assert!(
        outcome.output.contains("// fall through to c"),
        "{}",
        outcome.output
    );
}

#[test]
fn a_trailing_comment_on_an_arm_blocks_the_fix() {
    assert_fixed_point(
        "\
fn f(c)
  if c == \"a\" then 1 // first
  elsif c == \"b\" then 2
  elsif c == \"c\" then 3
  else 4
  end
end
",
    );
}

/// The rule rewrites the glue only, so a comment inside an arm's *body* is
/// carried across untouched.
#[test]
fn a_comment_inside_an_arm_body_survives() {
    assert_lints_to(
        "\
fn f(c)
  if c == \"a\" then g(1, // why
    2)
  elsif c == \"b\" then 2
  elsif c == \"c\" then 3
  else 4
  end
end
",
        "\
fn f(c)
  match c
    when \"a\" -> g(1, // why
      2)
    when \"b\" -> 2
    when \"c\" -> 3
    when _ -> 4
  end
end
",
    );
}

#[test]
fn a_nested_chain_converts_too() {
    let outcome = lint_outcome(
        "\
fn f(a, b)
  if a == \"x\" then
    if b == \"p\" then 1
    elsif b == \"q\" then 2
    elsif b == \"r\" then 3
    else 0
    end
  elsif a == \"y\" then 9
  elsif a == \"z\" then 8
  else 7
  end
end
",
    );
    // The outer arm holds a single statement that is itself an `if`
    // expression, so it satisfies the one-expression rule and both chains
    // convert. Their splices are disjoint — the inner ones fall entirely
    // inside a body span the outer rewrite preserves.
    assert_eq!(outcome.count(PREFER_MATCH), 2);
    assert!(outcome.output.contains("match a"), "{}", outcome.output);
    assert!(outcome.output.contains("match b"), "{}", outcome.output);
    assert!(!outcome.output.contains("elsif"), "{}", outcome.output);
}

#[test]
fn a_chain_in_statement_position_converts() {
    assert_lints_to(
        "\
fn f(c)
  if c == \"a\" then print(1)
  elsif c == \"b\" then print(2)
  elsif c == \"c\" then print(3)
  end
  print(\"done\")
end
",
        "\
fn f(c)
  match c
    when \"a\" -> print(1)
    when \"b\" -> print(2)
    when \"c\" -> print(3)
    when _ -> nil
  end
  print(\"done\")
end
",
    );
}

#[test]
fn outcome_counts_converted_chains() {
    let outcome = lint_outcome(
        "\
fn f(c)
  if c == \"a\" then 1
  elsif c == \"b\" then 2
  elsif c == \"c\" then 3
  else 4
  end
end
",
    );
    assert_eq!(outcome.count(PREFER_MATCH), 1);
    assert_eq!(outcome.count(NO_REDUNDANT_CAST), 0);
    assert!(
        outcome.findings.iter().any(|f| f.message.contains("if/else if chain")),
        "{:?}",
        outcome.findings
    );
}

/// The two semantic rules compose: the cast inside an arm body goes, and the
/// chain around it becomes a `match`.
#[test]
fn casts_and_the_match_rule_compose_in_one_pass() {
    let outcome = lint_outcome(
        "\
fn f(c, n: int)
  if c == \"a\" then int(n)
  elsif c == \"b\" then int(n) + 1
  elsif c == \"c\" then 3
  else 0
  end
end
",
    );
    assert_eq!(outcome.count(NO_REDUNDANT_CAST), 2);
    assert_eq!(outcome.count(PREFER_MATCH), 1);
    assert_eq!(
        outcome.output,
        "\
fn f(c, n: int)
  match c
    when \"a\" -> n
    when \"b\" -> n + 1
    when \"c\" -> 3
    when _ -> 0
  end
end
",
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// `var` to `let`, and compound assignment
// ═══════════════════════════════════════════════════════════════════════════

/// The motivating case, from examples/games/asteroids: a `var` that is only
/// ever written in the scope that declares it is a `let` in disguise, and the
/// `x = x + e` writes that result fold into `x += e`.
#[test]
fn local_var_accumulator_becomes_let_with_compound_writes() {
    let src = "\
fn chip(x, y, cap, desc)
  40
end
let fy = 18
var fx = 30
set fx = fx + chip(fx, fy, \"← →\", \"turn\")
set fx = fx + chip(fx, fy, \"SPACE\", \"fire\")
print(get fx)
";
    let outcome = lint_outcome(src);
    assert_eq!(outcome.count(PREFER_LET), 1);
    assert_eq!(outcome.count(PREFER_COMPOUND_ASSIGN), 2);
    assert_lints_to(
        src,
        "\
fn chip(x, y, cap, desc)
  40
end
let fy = 18
let fx = 30
fx += chip(fx, fy, \"← →\", \"turn\")
fx += chip(fx, fy, \"SPACE\", \"fire\")
print(fx)
",
    );
}

/// A `var` a function writes is the reason `var` exists; it stays, though its
/// write still folds to the compound form.
#[test]
fn var_written_by_a_function_stays_a_var() {
    let src = "\
var hits = 0
fn hit()
  set hits = get hits + 1
end
hit()
print(hits)
";
    let outcome = lint_outcome(src);
    assert_eq!(outcome.count(PREFER_LET), 0);
    assert_lints_to(
        src,
        "\
var hits = 0
fn hit()
  set hits += 1
end
hit()
print(hits)
",
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// A string-building loop to `repeat`
// ═══════════════════════════════════════════════════════════════════════════

/// The hand-written `rep` helper the usage guide used to recommend, and a
/// literal padding loop: both become one `repeat` call. A loop whose piece
/// changes per pass is left for `prefer-compound-assign` alone.
#[test]
fn string_building_loop_becomes_repeat() {
    let src = "\
fn rep(s: string, n: int) -> string
  let out = \"\"
  for i in range(0, n) do out = out ++ s end
  out
end
let bar = \"[\"
for i in range(4) do
  bar = bar ++ \"=\"
end
let digits = \"\"
for i in range(0, 3) do
  digits = digits ++ i
end
print(rep(\"ab\", 2) ++ bar ++ digits)
";
    let outcome = lint_outcome(src);
    assert_eq!(outcome.count(PREFER_REPEAT), 2);
    assert_eq!(outcome.count(PREFER_COMPOUND_ASSIGN), 1);
    assert!(outcome.has_semantic_rewrite());
    assert_lints_to(
        src,
        "\
fn rep(s: string, n: int) -> string
  let out = \"\"
  out ++= repeat(s, n)
  out
end
let bar = \"[\"
bar ++= repeat(\"=\", 4)
let digits = \"\"
for i in range(0, 3) do
  digits ++= i
end
print(rep(\"ab\", 2) ++ bar ++ digits)
",
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// `else if` (docs/standard-docs/syntax/indentation.md)
// ═══════════════════════════════════════════════════════════════════════════

/// The chain rule reads `else if` exactly as it reads the old `elsif`.
#[test]
fn an_else_if_chain_becomes_a_match() {
    assert_lints_to(
        "\
fn object_kind(ch)
  if ch == \"@\" then \"spawn\"
  else if ch == \"o\" then \"coin\"
  else  if ch == \"w\" then \"walker\"
  else nil
  end
end
",
        "\
fn object_kind(ch)
  match ch
    when \"@\" -> \"spawn\"
    when \"o\" -> \"coin\"
    when \"w\" -> \"walker\"
    when _ -> nil
  end
end
",
    );
}

/// `elsif` is a deprecation warning of the check, so `petal run` says it
/// as well as `petal lint`; lint's own `old-syntax` rule leaves it to the
/// check, and `--fix` leaves it for `petal migrate`.
#[test]
fn elsif_is_a_check_warning_and_left_as_written() {
    let src = "fn f(a)\n  if a > 1 then\n    1\n  elsif a > 0 then\n    2\n  else\n    3\n  end\nend\n";
    let outcome = lint_source(src, &LintOptions::default()).unwrap();
    assert_eq!(outcome.output, src);
    assert!(outcome.findings.is_empty(), "{:?}", outcome.findings);
    let mut env = petal::env::Env::new();
    env.set_check_only(true);
    let pid = env.load_program(src).unwrap();
    let report = env.check_program(pid);
    assert!(report.passed());
    let found: Vec<(&str, u32, u32)> = report
        .diagnostics
        .iter()
        .map(|d| (d.message.as_str(), d.span.start.line, d.span.start.column))
        .collect();
    assert_eq!(
        found,
        [("`elsif` is deprecated; write `else if`; run `petal migrate` [elsif-to-else-if]", 4, 3)]
    );
    // The current spelling is not reported.
    let src = src.replace("elsif", "else if");
    let pid = env.load_program(&src).unwrap();
    assert!(env.check_program(pid).diagnostics.is_empty());
}

// ═══════════════════════════════════════════════════════════════════════════
// Blocks closed by indentation (docs/standard-docs/syntax/indentation.md)
// ═══════════════════════════════════════════════════════════════════════════

/// A chain with no `end` becomes a `match` with none.
#[test]
fn a_chain_closed_by_indentation_becomes_a_match_closed_the_same_way() {
    assert_lints_to(
        "\
fn object_kind(ch)
  if ch == \"@\" then \"spawn\"
  else if ch == \"o\" then \"coin\"
  else if ch == \"w\" then \"walker\"
  else nil
print(object_kind(\"o\"))
",
        "\
fn object_kind(ch)
  match ch
    when \"@\" -> \"spawn\"
    when \"o\" -> \"coin\"
    when \"w\" -> \"walker\"
    when _ -> nil
print(object_kind(\"o\"))
",
    );
    // With no `else`, the fallback is spelled out, and the line after the
    // chain stays outside the `match`.
    assert_lints_to(
        "\
fn f(x)
  let r = if x == 1 then \"a\"
    else if x == 2 then \"b\"
    else if x == 3 then \"c\"
  r
print(f(2))
",
        "\
fn f(x)
  let r = match x
    when 1 -> \"a\"
    when 2 -> \"b\"
    when 3 -> \"c\"
    when _ -> nil
  r
print(f(2))
",
    );
}

/// Bodies on the lines under their `then`, and a body that is itself a
/// block: nothing in the chain has an `end`, so the body lines must stay
/// right of their arm for the rewrite to read at all.
#[test]
fn a_chain_of_indented_bodies_with_no_end_becomes_a_match() {
    assert_lints_to(
        "\
fn f(mode, hit)
  if mode == \"inspect\" then
    if hit then
      print(1)
      print(2)
  else if mode == \"demolish\" then
    print(3)
  else if mode == \"place\" then
    draw(
      4,
    )
  else
    if hit then
      print(5)
    else
      print(6)
  nil
fn draw(n) print(n)
f(\"place\", true)
",
        "\
fn f(mode, hit)
  match mode
    when \"inspect\" ->
      if hit then
        print(1)
        print(2)
    when \"demolish\" -> print(3)
    when \"place\" ->
      draw(
        4,
      )
    when _ ->
      if hit then
        print(5)
      else
        print(6)
  nil
fn draw(n) print(n)
f(\"place\", true)
",
    );
}

/// A chain that keeps its `end` around blocks that have none.
#[test]
fn a_chain_with_an_end_around_blocks_without_becomes_a_match() {
    assert_lints_to(
        "\
fn f(mode, hit)
  if mode == \"a\" then
    if hit then
      print(1)
  else if mode == \"b\" then
    print(3)
  else if mode == \"c\" then
    print(4)
  end
  nil
f(\"a\", true)
",
        "\
fn f(mode, hit)
  match mode
    when \"a\" ->
      if hit then
        print(1)
    when \"b\" -> print(3)
    when \"c\" -> print(4)
    when _ -> nil
  end
  nil
f(\"a\", true)
",
    );
}

/// The other rewriting rules on source with no `end`: a loop becomes
/// `repeat`, a `var` becomes a `let`, a write becomes a compound one.
#[test]
fn the_rewriting_rules_work_without_ends() {
    let src = "\
fn rep(s: string, n: int) -> string
  let out = \"\"
  for i in range(0, n) do out = out ++ s
  out
let bar = \"[\"
for i in range(4) do
  bar = bar ++ \"=\"
fn total(xs)
  var sum = 0
  var seen = 0
  for x in xs do
    set sum = get sum + x
  get sum + get seen
print(rep(\"ab\", 2) ++ bar)
print(total([1, 2]))
";
    let outcome = lint_outcome(src);
    assert_eq!(outcome.count(PREFER_REPEAT), 2);
    assert_lints_to(
        src,
        "\
fn rep(s: string, n: int) -> string
  let out = \"\"
  out ++= repeat(s, n)
  out
let bar = \"[\"
bar ++= repeat(\"=\", 4)
fn total(xs)
  let sum = 0
  let seen = 0
  for x in xs do
    sum += x
  sum + seen
print(rep(\"ab\", 2) ++ bar)
print(total([1, 2]))
",
    );
}

// ═══════════════════════════════════════════════════════════════════════════
// quantifier-hole
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn a_hole_holding_only_a_number_is_reported_as_a_lost_regex_quantifier() {
    let src = "let year = \"^\\\\d{4}$\"\nprint(year)\n";
    let out = lint_outcome(src);
    let found: Vec<_> = out
        .findings
        .iter()
        .filter(|f| f.rule == petal::lint::QUANTIFIER_HOLE)
        .collect();
    assert_eq!(found.len(), 1, "{:?}", out.findings);
    let f = found[0];
    // At the `{`.
    assert_eq!((f.line, f.column), (1, 17), "{}", f.message);
    assert!(f.message.contains("inserts the number 4"), "{}", f.message);
    assert!(f.message.contains(r#""""^\d{4}$""""#), "{}", f.message);
    assert!(!f.fixable);
    assert_eq!(out.output, src, "report only");
}

#[test]
fn an_expression_hole_or_a_spaced_number_is_not_a_quantifier() {
    for src in [
        "let n = 3\nprint(\"{n} items\")\n",
        "print(\"{ 4 }\")\n",
        "print(\"\\{4}\")\n",
        "print(\"\"\"\\d{4}\"\"\")\n",
    ] {
        let out = lint_outcome(src);
        assert!(
            !out.findings.iter().any(|f| f.rule == petal::lint::QUANTIFIER_HOLE),
            "{src:?}: {:?}",
            out.findings
        );
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// dt-timer — a `state` that sums `dt()` (report only)
// ═══════════════════════════════════════════════════════════════════════════

fn dt_timer_lines(src: &str) -> Vec<usize> {
    lint_outcome(src)
        .findings
        .iter()
        .filter(|f| f.rule == petal::lint::DT_TIMER)
        .map(|f| f.line)
        .collect()
}

#[test]
fn dt_timer_reports_a_state_that_sums_dt() {
    let src = "\
state age = 0.0
state left = 3.0
state var held = 0.0
state row = {age: 0.0}
age += dt()
left -= dt()
set held += dt()
row.age += dt() * 2.0
age = dt() + age
age += ui.dt()
";
    assert_eq!(dt_timer_lines(src), vec![5, 6, 7, 8, 9, 10]);
    let out = lint_outcome(src);
    let first = out.findings.iter().find(|f| f.rule == petal::lint::DT_TIMER).unwrap();
    assert!(!first.fixable);
    assert!(first.message.contains("time() - at"), "{}", first.message);
    assert_eq!(out.output, src, "the rule reports and rewrites nothing");
}

#[test]
fn dt_timer_leaves_motion_and_locals_alone() {
    let src = "\
state x = 0.0
state vel = 4.0
state phase = 0.0
x += vel * dt()
phase += dt() * vel
fn f()
  let t = 0.0
  t += dt()
  t
end
";
    assert_eq!(dt_timer_lines(src), Vec::<usize>::new());
}

#[test]
fn dt_timer_leaves_a_clock_with_a_switch_alone() {
    let src = "\
state t = 0.0
state var held = 0.0
state playing = false
state paused = false
state var on = true
if playing then t += dt()
if !paused then
  if t < 9.0 then t += dt()
end
if playing && !mouse_pressed(0) then t += dt()
if get on then set held += dt()
";
    assert_eq!(dt_timer_lines(src), Vec::<usize>::new());
}

#[test]
fn dt_timer_still_reports_under_a_condition_that_is_no_switch() {
    let src = "\
state age = 0.0
state playing = false
state tip = \"\"
if playing then age = 0.0 else age += dt()
if playing then
  age = 0.0
else if age < 1.0 then
  age += dt()
end
if age < 2.0 then age += dt()
if tip != \"\" then age += dt()
let local_name = true
if local_name then age += dt()
if playing || local_name then age += dt()
if !(playing && local_name) then age += dt()
";
    assert_eq!(dt_timer_lines(src), vec![4, 8, 10, 11, 13, 14, 15]);
}

#[test]
fn dt_timer_is_silent_where_the_file_defines_dt_or_ignores_it() {
    let own = "\
fn dt()
  0.5
end
state age = 0.0
age += dt()
";
    assert_eq!(dt_timer_lines(own), Vec::<usize>::new());
    let ignored = "\
state age = 0.0
# petal-lint-ignore dt-timer -- a game: it draws every frame anyway
age += dt()
";
    assert_eq!(dt_timer_lines(ignored), Vec::<usize>::new());
}

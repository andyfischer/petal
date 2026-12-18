//! Parse errors that name the fix for a habit carried over from another
//! language, rather than blaming whatever token happened to come next.
//! First listed as #8 of the testbed takeaways (since removed; see git history).

use petal::lexer::Lexer;
use petal::parse::Parser;

fn parse_err(src: &str) -> String {
    let mut lexer = Lexer::new(src);
    if let Err(e) = lexer.tokenize() {
        return e;
    }
    let mut parser = Parser::new(lexer.tokens, lexer.token_spans);
    match parser.parse_program() {
        Ok(_) => panic!("expected a parse error for {src:?}, but it parsed"),
        Err(e) => e,
    }
}

fn parses(src: &str) {
    let mut lexer = Lexer::new(src);
    lexer
        .tokenize()
        .unwrap_or_else(|e| panic!("lex failed for {src:?}: {e}"));
    let mut parser = Parser::new(lexer.tokens, lexer.token_spans);
    parser
        .parse_program()
        .unwrap_or_else(|e| panic!("parse failed for {src:?}: {e}"));
}

#[test]
fn json_in_a_string_names_the_brace_escape() {
    let err = parse_err(r#"print("{\"a\": 1}")"#);
    assert!(
        err.contains("Expected string part in interpolation"),
        "{err}"
    );
    assert!(err.contains("write `\\{` for a literal brace"), "{err}");
}

#[test]
fn an_end_after_an_arrow_lambda_says_arrow_lambdas_take_none() {
    // In argument position the error is the missing comma...
    let err = parse_err("print(map([1], fn(b) -> b * 2 end))");
    assert!(err.contains("Expected ','"), "{err}");
    assert!(
        err.contains("an arrow lambda (`fn(x) -> expr`) takes no `end`"),
        "{err}"
    );
    // ...and at statement level it is the stray `end`.
    let err = parse_err("let f = fn(b) -> b * 2 end");
    assert!(err.contains("takes no `end`"), "{err}");
    // Across a newline too.
    let err = parse_err("let f = fn(b) -> b * 2\nend");
    assert!(err.contains("takes no `end`"), "{err}");
}

#[test]
fn a_stray_end_elsewhere_gets_no_lambda_hint() {
    let err = parse_err("let f = fn(b) -> b * 2\nprint(1)\nend");
    assert!(!err.contains("arrow lambda"), "{err}");
    parses("let f = fn(b) b * 2 end");
}

#[test]
fn an_empty_interpolation_hole_is_reported() {
    // Used to parse the *next* literal part as the hole's expression, so
    // `"{} items"` silently printed " items".
    let err = parse_err(r#"print("{} items")"#);
    assert!(err.contains("Empty interpolation hole"), "{err}");
    assert!(err.contains("[line 1, column 8]"), "{err}");
    let err = parse_err(r#"print("a { } b")"#);
    assert!(err.contains("Empty interpolation hole"), "{err}");
    // The escaped spelling is still a literal.
    parses(r#"print("\{} items {1}")"#);
}

#[test]
fn word_operators_name_the_symbol() {
    let err = parse_err("print(a and b)");
    assert!(err.contains("Petal spells logical and as `&&`"), "{err}");
    let err = parse_err("print(a or b)");
    assert!(err.contains("Petal spells logical or as `||`"), "{err}");
    let err = parse_err("if a and b then print(1) end");
    assert!(err.contains("`&&`"), "{err}");
    let err = parse_err("if not a then print(1) end");
    assert!(err.contains("Petal spells logical not as `!`"), "{err}");
}

// ---------------------------------------------------------------------------
// Imports
// ---------------------------------------------------------------------------

#[test]
fn an_import_inside_a_function_a_block_or_a_test_is_an_error() {
    for src in [
        "fn f()\n  import ./nope\n  1\nend\n",
        "if true then\n  import ./nope\nend\n",
        "fn f()\n  pub import ./nope\nend\n",
        "test \"t\" do\n  import ./nope\nend\n",
        "for i in [1] do\n  import ui\nend\n",
    ] {
        let err = parse_err(src);
        assert!(err.contains("only allowed at the top of a file"), "{src:?}: {err}");
        assert!(err.contains("line 2"), "{src:?}: {err}");
    }
    parses("import ./a\npub import ./b\nprint(1)\n");
}

#[test]
fn a_slip_after_an_import_path_names_its_fix() {
    let cases = [
        ("import ./my-mod\n", "must be quoted: write `import \"./my-mod\" as my_mod`"),
        ("import ui.hud\n", "write `import ui/hud`"),
        ("import ./level.ptl\n", "drop the extension and write `import ./level`"),
        ("import ./thing: v as vv\n", "a selective import cannot rename"),
        ("import ./my as m x\n", "an import ends at the end of its line"),
        ("import ./thing: *, x\n", "an import ends at the end of its line"),
    ];
    for (src, want) in cases {
        let err = parse_err(src);
        assert!(err.contains(want), "{src:?}: {err}");
    }
}

#[test]
fn an_import_still_ends_at_a_semicolon_or_a_line_break() {
    parses("import ./a; import ./b\nprint(1)\n");
    parses("import ./thing: a,\n  b\nprint(a)\n");
    parses("import \"./my-mod\" as my_mod\n");
    parses("import ./a as q");
}

#[test]
fn a_keyword_used_as_a_name_says_it_is_reserved_and_suggests_a_rename() {
    let err = parse_err("let when = 3");
    assert!(err.contains("Expected an identifier, got `when`"), "{err}");
    assert!(err.contains("`when` is a reserved word (it starts a `match` arm)"), "{err}");
    assert!(err.contains("`at` or `when_`"), "{err}");
    assert!(err.contains("[line 1, column 5]"), "{err}");

    let err = parse_err("var end = 1");
    assert!(err.contains("`end` is a reserved word (it closes a block)"), "{err}");
    assert!(err.contains("`end_time`"), "{err}");

    // Every place a name is declared shares the path.
    for src in [
        "fn f(end)\n  1\nend",
        "for when in [1] do\nend",
        "fn when()\n  1\nend",
        "let f = fn(a, when) -> a",
        "state when = 1",
    ] {
        let err = parse_err(src);
        assert!(err.contains("is a reserved word"), "{src:?}: {err}");
    }

    // Any other keyword gets the generic rename.
    let err = parse_err("let then = 3");
    assert!(err.contains("`then` is a reserved word, so"), "{err}");
    assert!(err.contains("`then_`"), "{err}");
}

#[test]
fn a_keyword_out_of_place_is_not_told_to_rename_itself() {
    // `in` here is the loop's own keyword with the variable missing.
    let err = parse_err("for in [1] do\nend");
    assert!(err.contains("Expected an identifier, got `in`"), "{err}");
    assert!(!err.contains("reserved word"), "{err}");
}

#[test]
fn a_keyword_stays_usable_as_a_record_field() {
    parses("let r = {when: 1, end: 2}\nprint(r.when + r.end)");
}

#[test]
fn a_regex_quantifier_in_a_string_is_reported_at_its_brace() {
    // `"\\d{1,2}"`: the comma is where parsing fails; the brace is what to change.
    let err = parse_err(r#"let p = "\\d{1,2}""#);
    assert!(err.contains("Expected string part in interpolation, got Comma (column 15)"), "{err}");
    assert!(err.contains("`{1,2}` looks like a regex quantifier"), "{err}");
    assert!(err.contains(r#""""\d{1,2}""""#), "{err}");
    assert!(err.ends_with("[line 1, column 13]"), "{err}");

    // `{2,}`, `{,3}`, and one followed by more pattern.
    let err = parse_err(r#"let p = "\\s{2,}""#);
    assert!(err.contains("`{2,}` looks like a regex quantifier"), "{err}");
    let err = parse_err(r#"let p = "a{,3}""#);
    assert!(err.contains("`{,3}` looks like a regex quantifier"), "{err}");
    assert!(err.ends_with("[line 1, column 11]"), "{err}");
    let err = parse_err(r#"let p = "(\\d{1,2})/(\\d{1,2})?""#);
    assert!(err.contains(r#""""(\d{1,2})/(\d{1,2})?""""#), "{err}");
}

#[test]
fn a_hole_that_is_not_a_quantifier_is_still_reported_at_its_brace() {
    // JSON in a string: no quantifier, the general help — raw strings included.
    let err = parse_err(r#"print("{\"a\": 1}")"#);
    assert!(err.ends_with("[line 1, column 8]"), "{err}");
    assert!(err.contains("ideal for a regex"), "{err}");
    assert!(!err.contains("quantifier"), "{err}");
    // A spaced pair is not a quantifier.
    let err = parse_err(r#"let p = "a{1, 2}""#);
    assert!(!err.contains("looks like a regex quantifier"), "{err}");
}

#[test]
fn an_unreadable_character_in_a_hole_is_reported_at_its_brace() {
    // `"^\\{?"`: the `\\` is a backslash, so the `{` opens a hole.
    let err = parse_err(r#"let p = "^\\{?""#);
    assert!(err.contains("Unexpected character '?' (column 14) inside an interpolation hole"), "{err}");
    assert!(err.contains("write `\\{` for a literal brace"), "{err}");
    assert!(err.ends_with("[line 1, column 13]"), "{err}");
}

#[test]
fn a_dot_segment_past_the_start_of_an_import_path_suggests_the_collapsed_path() {
    let cases = [
        ("import ./../lib/x\n", "did you mean `../lib/x`?"),
        ("import ./a/../b\n", "did you mean `./b`?"),
        ("import ../a/./b as c\n", "did you mean `../a/b`?"),
        ("import ./a/../../b\n", "did you mean `../b`?"),
        ("import \"./../lib/x\" as y\n", "did you mean \"../lib/x\"?"),
    ];
    for (src, want) in cases {
        let err = parse_err(src);
        assert!(err.contains("only allowed at the start") || err.contains("only use '.' and '..' at its start"), "{src:?}: {err}");
        assert!(err.contains(want), "{src:?}: {err}");
    }
    // A package path is not relative: collapsing it would change what it names.
    let err = parse_err("import a/../b\n");
    assert!(!err.contains("did you mean"), "{err}");
}

/// Asked for by scrape-lab (#26) and petal-creative (O22, O24, O32): each
/// cost a failed run before the message named the Petal spelling.
#[test]
fn a_list_spread_names_concatenation() {
    let err = parse_err("let xs = [2]\nprint([1, ...xs])\n");
    assert!(err.contains("A list has no spread"), "{err}");
    assert!(err.contains("`[a] ++ xs`"), "{err}");
    // A record spread still parses.
    parses("let r = {a: 1}\nprint({...r, b: 2})\n");
}

#[test]
fn a_quoted_record_key_names_the_computed_key() {
    let err = parse_err("print({\"X-Requested-With\": 1})\n");
    assert!(err.contains("A record key is a name, not a string"), "{err}");
    assert!(err.contains(r#"`{["X-Requested-With"]: ...}`"#), "{err}");
    parses("print({[\"X-Requested-With\"]: 1})\n");
}

#[test]
fn a_statement_in_an_arrow_lambda_names_the_block_form() {
    let err = parse_err("let f = fn(x) -> let y = x\n");
    assert!(err.contains("lambda is a single expression"), "{err}");
    let err = parse_err("let f = fn(x) ->\n  let y = x * 2\n  y\n");
    assert!(err.contains("drop the `->`"), "{err}");
    parses("let f = fn(x)\n  let y = x * 2\n  y\nend\n");
}

// ── Mistakes from the agent-eval runs (tools/agent-eval.ts) ────────────────

#[test]
fn a_match_arm_without_when_says_arms_start_with_when() {
    let err = parse_err("let x = 1\nlet g = match x\n  1 -> \"one\"\nprint(g)\n");
    assert!(err.contains("Match arms start with `when`: write `when 1 -> …`"), "{err}");
    let err = parse_err("let x = 1\nlet g = match x\n  _ -> \"one\"\n");
    assert!(err.contains("write `when _ -> …`"), "{err}");
    // An arm after a good one, too.
    let err = parse_err("let x = 1\nlet g = match x\n  when 1 -> \"one\"\n  2 -> \"two\"\n");
    assert!(err.contains("Match arms start with `when`"), "{err}");
    parses("let x = 1\nlet g = match x\n  when 1 -> \"one\"\n  when _ -> \"other\"\n");
}

#[test]
fn an_assignment_in_an_arrow_lambda_names_the_block_form() {
    for src in [
        "var total = 0\n[1, 2].forEach(fn(x) -> total += x)\n",
        "var total = 0\n[1, 2].forEach(fn(x) -> set total += x)\n",
        "var total = 0\n[1, 2].forEach(fn(x) -> total = x)\n",
    ] {
        let err = parse_err(src);
        // The message leads with the actual problem, not the parser's
        // "Expected ',' between arguments".
        assert!(
            err.starts_with("An assignment cannot be the body of an arrow lambda"),
            "{src:?}: {err}"
        );
        assert!(!err.contains("Expected"), "{src:?}: {err}");
        assert!(err.contains("`fn(x) set total += x end`"), "{err}");
    }
    parses("var total = 0\n[1, 2].forEach(fn(x) set total += x end)\n");
}

#[test]
fn a_dot_dot_range_names_range() {
    let err = parse_err("let n = 3\nfor i in 0..n do\n  print(i)\nend\n");
    assert!(err.contains("Expected `do`, got '..'"), "{err}");
    assert!(err.contains("Petal has no `..` range operator; write `range(0, n)`"), "{err}");
    let err = parse_err("let y = 0..3\n");
    assert!(err.contains("write `range(0, n)`"), "{err}");
    // `..` in a relative import is unaffected.
    parses("import ../lib/geom\n");
}

#[test]
fn bitwise_operators_name_the_bit_builtins() {
    let err = parse_err("let a = 1\nprint(a & 2)\n");
    assert!(err.contains("Unexpected character '&'"), "{err}");
    assert!(err.contains("`bit_and(a, b)`"), "{err}");
    let err = parse_err("print(1 | 2)\n");
    assert!(err.contains("`bit_or(a, b)`"), "{err}");
    let err = parse_err("let a = 1 | 2\n");
    assert!(err.contains("`bit_or(a, b)`"), "{err}");
    let err = parse_err("print(1 << 2)\n");
    assert!(err.contains("`bit_shl(a, n)`"), "{err}");
    let err = parse_err("print(8 >> 2)\n");
    assert!(err.contains("`bit_shr(a, n)`"), "{err}");
    let err = parse_err("print(1 ^ 2)\n");
    assert!(err.contains("`bit_xor(a, b)`"), "{err}");
    // An or-pattern is still `|`.
    parses("let x = 1\nlet y = match x\n  when 1 | 2 -> \"low\"\n  when _ -> \"high\"\n");
}

#[test]
fn a_destructuring_for_or_let_says_it_binds_one_name() {
    let err = parse_err("let pairs = [[1, 2]]\nfor [a, b] in pairs do\n  print(a)\nend\n");
    assert!(err.contains("Expected an identifier, got '['"), "{err}");
    assert!(err.contains("a `for` binds one name"), "{err}");
    assert!(err.contains("`when [a, b] -> …`"), "{err}");
    let err = parse_err("let p = [1, 2]\nlet [a, b] = p\n");
    assert!(err.contains("a `let` binds one name"), "{err}");
    assert!(err.contains("`let a = p[0]`"), "{err}");
    let err = parse_err("let r = {a: 1}\nlet {a} = r\n");
    assert!(err.contains("a `let` binds one name"), "{err}");
}

#[test]
fn an_indented_end_after_else_if_is_called_the_old_form() {
    for src in [
        "let a = false\nlet b = true\nif a then\n  print(1)\nelse if b then\n  print(2)\n  end\nend\n",
        "fn f(a, b)\n  if a then\n    1\n  else if b then\n    2\n    end\n  end\nend\n",
    ] {
        let err = parse_err(src);
        assert!(err.contains("does not line up"), "{err}");
        assert!(err.contains("the old `else if … end end` form"), "{src:?}: {err}");
        assert!(err.contains("[else-if-nesting]"), "{err}");
    }
    // An `end` too many at the chain's own column says the same.
    let err = parse_err("let a = false\nlet b = true\nif a then\n  print(1)\nelse if b then\n  print(2)\nend\nend\n");
    assert!(err.contains("`else if … end end`, the old form"), "{err}");
    // A misaligned `end` after a plain `else` gets no such note.
    let err = parse_err("let a = false\nif a then\n  print(1)\nelse\n  print(2)\n  end\n");
    assert!(!err.contains("old"), "{err}");
}

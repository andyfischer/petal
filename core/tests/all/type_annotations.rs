//! The *grammar* of optional type declarations: which constructs carry a `:`
//! annotation, which carries `->`, and what a type name may be.
//!
//! The checker's behaviour lives in `src/typecheck` unit tests and the AST/CST
//! differential in `src/cst_project/tests.rs`; this pins the surface syntax, which is
//! what users actually type. See docs/internals/type-checker.md and
//! docs/standard-docs/language-guide/types.md#type-annotations.

use petal::ast::{Stmt, StmtKind, TypeAnn};
use petal::lexer::Lexer;
use petal::parse::Parser;
use petal::types::Type;

fn try_parse(src: &str) -> Result<Vec<Stmt>, String> {
    let mut lexer = Lexer::new(src);
    lexer.tokenize()?;
    let mut parser = Parser::new(lexer.tokens, lexer.token_spans);
    parser.parse_program()
}

fn parse(src: &str) -> Vec<Stmt> {
    try_parse(src).unwrap_or_else(|e| panic!("parse failed for {src:?}: {e}"))
}

fn parse_err(src: &str) -> String {
    match try_parse(src) {
        Ok(_) => panic!("expected a parse error for {src:?}, but it parsed"),
        Err(e) => e,
    }
}

/// The declared type of the first `let`/`var` in a program.
fn let_ty(src: &str) -> Option<TypeAnn> {
    for stmt in parse(src) {
        if let StmtKind::Let { ty, .. } = stmt.kind {
            return ty;
        }
    }
    panic!("no let statement in {src:?}");
}

/// The declared type of the first `state` in a program.
fn state_ty(src: &str) -> Option<TypeAnn> {
    for stmt in parse(src) {
        if let StmtKind::State { ty, .. } = stmt.kind {
            return ty;
        }
    }
    panic!("no state statement in {src:?}");
}

fn resolved(ann: Option<TypeAnn>) -> (String, Option<Type>) {
    let a = ann.expect("expected an annotation");
    (a.name, a.resolved)
}

// ── Every binding form takes the same `: type` slot ─────────────────────────

#[test]
fn let_and_var_take_annotations() {
    assert_eq!(
        resolved(let_ty("let x: int = 1")),
        ("int".into(), Some(Type::Int))
    );
    assert_eq!(
        resolved(let_ty("var x: float = 1.0")),
        ("float".into(), Some(Type::Float))
    );
    assert_eq!(let_ty("let x = 1"), None);
}

#[test]
fn state_takes_an_annotation_in_all_three_spellings() {
    assert_eq!(
        resolved(state_ty("state n: int = 0")),
        ("int".into(), Some(Type::Int))
    );
    assert_eq!(
        resolved(state_ty("state var n: float = 0.0")),
        ("float".into(), Some(Type::Float))
    );
    assert_eq!(
        resolved(state_ty("pub state var n: bool = true")),
        ("bool".into(), Some(Type::Bool))
    );
    assert_eq!(state_ty("state n = 0"), None);
}

#[test]
fn params_and_return_types_parse() {
    let stmts = parse("fn f(a: int, b, c: str) -> float\n  1.0\nend");
    let StmtKind::FnDecl { params, ret, .. } = &stmts[0].kind else {
        panic!("expected a fn decl");
    };
    let names: Vec<Option<&str>> = params
        .iter()
        .map(|p| p.ty.as_ref().map(|t| t.name.as_str()))
        .collect();
    assert_eq!(names, vec![Some("int"), None, Some("str")]);
    assert_eq!(ret.as_ref().unwrap().resolved, Some(Type::Float));
}

#[test]
fn lambdas_take_param_annotations_but_no_return_type() {
    parse("let d = fn(n: int) -> n * 2");
    // A lambda's `->` introduces its body, so a return annotation would need two
    // arrows. Deliberately unsupported (type-checker.md §2).
    parse_err("let f = fn(x: int) -> int -> x + 1");
}

// ── Type names ──────────────────────────────────────────────────────────────

#[test]
fn nil_and_enum_are_usable_as_type_names_despite_lexing_as_keywords() {
    assert_eq!(
        resolved(let_ty("let x: nil = nil")),
        ("nil".into(), Some(Type::Nil))
    );
    assert_eq!(
        resolved(let_ty("let x: enum = 1")),
        ("enum".into(), Some(Type::Enum))
    );
}

/// `num` is writable in a type position like any other name, and is *only* a
/// type name — `num` stays available as an ordinary identifier elsewhere, the
/// same contextual rule that keeps the `int`/`float`/`str` casts callable.
#[test]
fn num_is_a_writable_type_name_and_stays_a_usable_identifier() {
    assert_eq!(
        resolved(let_ty("let x: num = 1")),
        ("num".into(), Some(Type::Num))
    );
    assert_eq!(
        resolved(let_ty("let x: num = 1.5")),
        ("num".into(), Some(Type::Num))
    );
    parse("let num = 3");
    parse("fn f(num) num end");
}

#[test]
fn an_unknown_type_name_is_preserved_not_rejected() {
    // Kept verbatim with `resolved: None`; the *checker* warns about it, so a
    // typo never blocks compilation.
    assert_eq!(
        resolved(let_ty("let x: banana = 5")),
        ("banana".into(), None)
    );
    assert_eq!(
        resolved(state_ty("state n: banana = 5")),
        ("banana".into(), None)
    );
}

#[test]
fn parameterized_types_get_a_targeted_error_in_every_position() {
    // `list<int>` is not a type. Without a dedicated error the mistake surfaces
    // as whatever the *next* construct complains about, which differs by
    // position — including "Unclosed JSX element", since `<int>` lexes as a tag.
    for src in [
        "let xs: list<int> = [1]",
        "var xs: list<int> = [1]",
        "state xs: list<int> = []",
        "fn f(a: list<int>)\n  a\nend",
        "fn f() -> list<int>\n  []\nend",
        "let f = fn(a: list<int>) -> a",
    ] {
        let e = parse_err(src);
        assert!(
            e.contains("parameterized types are not supported") && e.contains("`list`"),
            "{src:?} produced {e:?}"
        );
    }
}

/// `fn f(x) -> x * 2`: a lambda's arrow on a named function. The error says
/// what the arrow means there and shows the body without it.
#[test]
fn a_body_after_a_named_functions_arrow_is_named() {
    let note = "after a named function's `->` comes its return type. Write the body without the \
                arrow: `fn f(x) x * 2`, or on the next line";
    for (src, before) in [
        // What follows cannot start a type.
        ("fn f(x) -> (x * 2)", "Expected a type name, got '('"),
        ("fn f(x) -> 2 * x", "Expected a type name, got `2`"),
        ("fn f(x) -> [x]", "Expected a type name, got '['"),
        ("fn f(x) -> {a: x}", "Expected a type name, got '{'"),
        ("fn f(x) -> -x", "Expected a type name, got '-'"),
        ("fn f(x) -> \"v{x}\"", "Expected a type name, got a string interpolation"),
        ("fn f(x) -> if x then 1 else 2", "Expected a type name, got `if`"),
        ("fn f(x) ->\n  x * 2\nend", "Expected a type name, got a line break"),
        // It is a parameter's name.
        ("fn f(x) -> x * 2", "Unexpected token: '*'"),
        ("fn f(x) -> x == 2", "Unexpected token: '=='"),
        ("fn f(x) -> x\nprint(f(2))", "expected an indented block after the `fn` header"),
        ("fn f(x) -> x.y\nprint(1)", "expected an indented block after the `fn` header"),
        ("fn f(x) -> x < 2", "parameterized types are not supported"),
        ("fn f(x) -> x ?? 2", "a type takes at most one `?`"),
        ("fn f(x) -> x - 1", "Expected a type name, got the parameter `x`"),
        ("fn f(x) -> x[0]", "Expected a type name, got the parameter `x`"),
        ("fn f(x) -> x end", "Expected a type name, got the parameter `x`"),
        ("fn f(list) -> list |> sum", "Expected a type name, got the parameter `list`"),
    ] {
        let e = parse_err(src);
        assert!(e.contains(before) && e.contains(note), "{src:?} produced {e:?}");
        assert!(e.ends_with(']'), "the position stays last: {e:?}");
    }
    // `max` could be a type, and a `native fn` has no body to write.
    for src in ["fn f(x) -> max(x, 2)", "native fn f(x) -> 2"] {
        let e = parse_err(src);
        assert!(!e.contains("Write the body"), "{src:?} produced {e:?}");
    }
    // A mistake inside a body that did begin is about that mistake.
    let e = parse_err("fn f(int) -> int\n  int *\nend");
    assert!(!e.contains("Write the body"), "{e:?}");
}

#[test]
fn a_return_type_named_like_a_parameter_still_parses_when_a_body_follows() {
    for src in [
        "fn f(x) -> int\n  x\nend",
        "fn f(int) -> int\n  int\nend",
        "fn f(int) -> int int * 2",
        "fn f(int) -> int -5",
        "fn f(int) -> int\nend",
        "fn f(x) -> x\n  x\nend",
    ] {
        parse(src);
    }
}

#[test]
fn a_comparison_after_a_binding_is_still_a_comparison() {
    // The `<` guard fires only in type position, immediately after a type name.
    parse("let a = 1\nlet b = a < 2");
    parse("let a: int = 1\nlet b: bool = a < 2");
}

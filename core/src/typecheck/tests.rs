use super::{CheckContext, check_module};
use std::collections::{HashMap, HashSet};

fn warns(src: &str) -> Vec<String> {
    warns_with_namespaces(src, &HashMap::new())
}

/// [`warns`] for a file that imports: `namespaces` stands in for what
/// `Compiler::visible_namespaces` would build, mapping a local alias to the
/// names its module exports. Everything the source declares is in scope
/// here whatever the map says, so a test writes the alias and the export
/// names and calls the function it declared above.
fn warns_with_namespaces(
    src: &str,
    namespaces: &HashMap<String, HashSet<String>>,
) -> Vec<String> {
    let (_, mut stmts) = crate::rewrite::parse_ast(src).expect("parse");
    crate::desugar::desugar(&mut stmts);
    let mut classes = crate::classes::ClassTable::new();
    crate::compiler::collect_type_decls(&mut classes, &stmts, None);
    let sigs = crate::compiler::collect_fn_signatures(&stmts, &classes);
    let names = crate::compiler::collect_fn_param_names(&stmts);
    check_module(
        &stmts,
        &CheckContext::new(&sigs, &names, &classes, namespaces),
    )
    .0
        .into_iter()
        .map(|d| d.message)
        .collect()
}

/// Arithmetic proven to raise is reported with the runtime's message.
#[test]
fn adding_two_lists_or_two_strings_is_reported() {
    let w = warns("let a = [1]\nlet b = a + [2]\nlet s = \"x\" + \"y\"\nlet d = [1] - [2]");
    assert_eq!(w.len(), 3, "{w:?}");
    assert!(w[0].contains("use ++ to concatenate lists"), "{w:?}");
    assert!(w[1].contains("use ++ to concatenate strings"), "{w:?}");
    assert!(w[2].contains("Cannot subtract list and list"), "{w:?}");
    // A list and a number broadcast; a list and an unknown may.
    assert!(warns("let a = [1]\nlet b = a + 1\nfn f(x) x end\nlet c = a + f(1)").is_empty());
}

/// A class field that is not declared warns on a plain read — but not when
/// the read is the left side of `??`, which explicitly asks to tolerate the
/// field being absent (and compiles to the tolerant `GetFieldOpt`).
#[test]
fn coalesced_missing_class_field_does_not_warn() {
    let cls = "class B\n  x: int\nend\n";
    let w = warns(&format!("{cls}let b = B(1)\nlet y = b.nosuch"));
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("has no field"), "{w:?}");

    assert!(warns(&format!("{cls}let b = B(1)\nlet y = b.nosuch ?? 0")).is_empty());
    assert!(warns(&format!("{cls}let b = B(1)\nlet y = b.nosuch.deeper ?? 0")).is_empty());
    // Only the left side is tolerant.
    let w = warns(&format!("{cls}let b = B(1)\nlet y = 0 ?? b.nosuch"));
    assert_eq!(w.len(), 1, "{w:?}");
}

#[test]
fn let_matching_type_no_warning() {
    assert!(warns("let x: int = 5").is_empty());
}

#[test]
fn let_type_mismatch_warns() {
    let w = warns("let x: int = \"hi\"");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains('x') && w[0].contains("int") && w[0].contains("string"));
}

#[test]
fn int_promotes_to_float() {
    assert!(warns("let x: float = 3").is_empty());
}

#[test]
fn float_not_assignable_to_int() {
    let w = warns("let x: int = 3.5");
    assert_eq!(w.len(), 1, "{w:?}");
}

#[test]
fn cast_builtin_fixes_mismatch() {
    assert!(warns("let x: int = int(\"5\")").is_empty());
}

#[test]
fn any_suppresses() {
    assert!(warns("let x: any = \"hi\"").is_empty());
}

#[test]
fn unknown_rhs_infers_any() {
    assert!(warns("let x: int = y").is_empty());
}

#[test]
fn unknown_type_name_warns() {
    let w = warns("let x: banana = 5");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("banana"));
}

#[test]
fn enum_name_is_accepted_as_a_type() {
    let e = "enum Shape\n  Circle(r),\n  Dot,\nend\n";
    assert!(warns(&format!("{e}fn f() -> Shape\n  Shape.Circle(1)\nend")).is_empty());
    assert!(warns(&format!("{e}fn g(s: Shape)\n  s\nend\nlet d: Shape = Shape.Dot\ng(d)")).is_empty());
    // Declared below its first use, like a class.
    assert!(warns(&format!("fn f() -> Shape\n  Shape.Dot\nend\n{e}")).is_empty());
    // A variant is a value, not a type.
    let w = warns(&format!("{e}fn f() -> Dot\n  Shape.Dot\nend"));
    assert!(w.iter().any(|m| m.contains("unknown type name `Dot`")), "{w:?}");
}

#[test]
fn fn_return_mismatch_warns() {
    let w = warns("fn f() -> int\n  \"no\"\nend");
    assert_eq!(w.len(), 1, "{w:?}");
}

#[test]
fn fn_return_match_no_warning() {
    assert!(warns("fn f() -> int\n  5\nend").is_empty());
}

#[test]
fn fn_return_int_promotes_to_float() {
    assert!(warns("fn f() -> float\n  5\nend").is_empty());
}

#[test]
fn call_arg_mismatch_warns() {
    let w = warns("fn area(r: float) -> float\n  r\nend\narea(\"x\")");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("argument 1"));
}

#[test]
fn call_arg_int_promotes() {
    assert!(warns("fn area(r: float) -> float\n  r\nend\narea(2)").is_empty());
}

#[test]
fn call_arg_float_ok() {
    assert!(warns("fn area(r: float) -> float\n  r\nend\narea(2.0)").is_empty());
}

#[test]
fn param_unknown_type_warns() {
    let w = warns("fn f(a: banana)\n  a\nend");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("banana"));
}

#[test]
fn reassignment_conflict_warns() {
    let w = warns("let x: int = 1\nx = \"s\"");
    assert_eq!(w.len(), 1, "{w:?}");
}

#[test]
fn reassignment_ok_no_warning() {
    assert!(warns("let x: int = 1\nx = 2").is_empty());
}

#[test]
fn unannotated_program_is_silent() {
    assert!(warns("let a = 1\nlet b = a + 2\nprint(b)").is_empty());
}

// ── Fix #1: `&&`/`||` are value-returning, not strictly boolean ──────────
#[test]
fn logical_or_default_does_not_warn() {
    // `arg || "default"` yields the operand at runtime, not a bool.
    assert!(warns("let name: string = \"\" || \"default\"").is_empty());
}

#[test]
fn logical_and_guard_does_not_warn() {
    assert!(warns("let x: int = 5 && 10").is_empty());
}

// ── Fix #2: explicit `return` is checked against the declared return ─────
#[test]
fn early_return_mismatch_warns() {
    let w = warns("fn f() -> int\n  return \"nope\"\n  0\nend");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("return type mismatch"), "{w:?}");
}

#[test]
fn early_return_match_no_warning() {
    assert!(warns("fn f() -> int\n  return 5\nend").is_empty());
}

#[test]
fn early_return_int_promotes_to_float() {
    assert!(warns("fn f() -> float\n  return 5\nend").is_empty());
}

#[test]
fn return_inside_lambda_not_checked_against_outer_fn() {
    // `return` is lambda-local; it must not be checked against `f`'s `-> int`.
    assert!(
        warns("fn f() -> int\n  let g = fn(x)\n    return \"s\"\n  end\n  0\nend").is_empty()
    );
}

#[test]
fn nested_fn_return_checked_against_own_signature() {
    let w = warns("fn a() -> int\n  fn b() -> string\n    return 7\n  end\n  0\nend");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("`b`"), "{w:?}");
}

// ── `var` cells: writes are checked, reads are not trusted ──────────────
// docs/standard-docs/syntax/var.md (Cells).
#[test]
fn set_conflicting_with_declared_var_type_warns() {
    let w = warns("var n: int = 0\nset n = \"hello\"");
    assert_eq!(w.len(), 1, "{w:?}");
    assert_eq!(
        w[0],
        "type mismatch: `n` declared `int` but assigned `string`"
    );
}

#[test]
fn set_matching_declared_var_type_no_warning() {
    assert!(warns("var n: int = 0\nset n = 5").is_empty());
}

#[test]
fn set_int_promotes_to_float_var() {
    assert!(warns("var n: float = 0.0\nset n = 5").is_empty());
}

#[test]
fn var_initializer_conflict_warns() {
    let w = warns("var n: int = \"hi\"");
    assert_eq!(w.len(), 1, "{w:?}");
}

#[test]
fn set_from_inside_a_function_is_checked() {
    // The point of a cell: the write is nowhere near the declaration.
    let w = warns("var n: int = 0\nfn f()\n  set n = \"s\"\nend\nf()");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("declared `int`"), "{w:?}");
}

#[test]
fn set_from_inside_a_closure_under_control_flow_is_checked() {
    let w = warns("var n: int = 0\nlet g = fn(b)\n  if b then set n = \"s\" end\nend\ng(true)");
    assert_eq!(w.len(), 1, "{w:?}");
}

#[test]
fn unannotated_var_read_is_not_typed_by_its_initializer() {
    // `set` may retype the cell from anywhere, so trusting the initializer
    // would warn on a correct program.
    assert!(warns("var n = 0\nset n = \"hi\"\nlet s: string = n").is_empty());
    assert!(warns("fn g(s: string)\n  s\nend\nvar n = 0\nset n = \"hi\"\ng(n)").is_empty());
    assert!(warns("var n = 0\nset n = \"hi\"\nfn f() -> string\n  n\nend").is_empty());
}

#[test]
fn annotated_var_read_uses_its_declared_type() {
    let w = warns("var n: int = 0\nlet s: string = n");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("`s` declared `string`"), "{w:?}");
}

#[test]
fn unannotated_state_var_is_unconstrained_in_both_directions() {
    // Without an annotation there is nothing to conflict with: a reactive
    // binding infers nothing, exactly like an un-annotated `var` cell.
    assert!(warns("state var n = 0\nset n = \"hi\"").is_empty());
    assert!(warns("state var n = 0\nset n = \"hi\"\nlet s: string = n").is_empty());
    assert!(warns("state n = 0\nn = \"hi\"").is_empty());
}

// ── `state` annotations: `state n: int = 0` behaves like `var n: int = 0` ─
#[test]
fn state_annotation_matching_type_no_warning() {
    assert!(warns("state n: int = 0").is_empty());
    assert!(warns("state var n: float = 0.0").is_empty());
    // int still promotes into a float slot.
    assert!(warns("state n: float = 0").is_empty());
}

#[test]
fn state_initializer_conflict_warns() {
    let w = warns("state n: int = \"hi\"");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].contains("`n` declared `int`") && w[0].contains("string"),
        "{w:?}"
    );
}

#[test]
fn state_unknown_type_name_warns() {
    let w = warns("state n: banana = 0");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("banana"), "{w:?}");
}

#[test]
fn annotated_state_read_uses_its_declared_type() {
    let w = warns("state n: int = 0\nlet s: string = n");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("`s` declared `string`"), "{w:?}");
}

#[test]
fn annotated_state_var_constrains_every_set() {
    // The point of a cell: the write is far from the declaration. An
    // annotated `state var` earns its typed reads by checking every `set`.
    let w = warns("state var n: int = 0\nset n = \"hi\"");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("`n` declared `int`"), "{w:?}");
    assert!(warns("state var n: int = 0\nset n = 5").is_empty());
    let inner = warns(
        "state var n: int = 0\nlet g = fn(b)\n  if b then set n = \"s\" end\nend\ng(true)",
    );
    assert_eq!(inner.len(), 1, "{inner:?}");
}

#[test]
fn annotated_state_reassignment_is_checked() {
    let w = warns("state n: int = 0\nn = \"hi\"");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("`n` declared `int`"), "{w:?}");
}

#[test]
fn set_through_a_field_target_is_unchecked_but_walks_its_parts() {
    // No field types exist to check the value against; the subexpressions
    // are still visited, so a nested mismatch is still reported.
    assert!(warns("var r: record = {a: 1}\nset r.a = \"s\"").is_empty());
    let w = warns("fn g(s: string)\n  s\nend\nvar r: record = {a: 1}\nset r.a = g(1)");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("argument 1"), "{w:?}");
}

// ── Fix #3: `nil`/`enum` type names parse (checked via full pipeline) ────
#[test]
fn nil_type_annotation_parses_and_checks() {
    assert!(warns("let x: nil = nil").is_empty());
    let w = warns("let x: nil = 5");
    assert_eq!(w.len(), 1, "{w:?}");
}

// ── Field reads on a class-typed value are checked ──────────────────────
const B: &str = "class B\n  b: int\nend\n";

#[test]
fn field_not_on_the_declared_class_warns() {
    let w = warns(&format!("{B}fn f(x: B)\n  x.nosuch\nend"));
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("nosuch") && w[0].contains('B'), "{w:?}");
}

#[test]
fn a_declared_field_does_not_warn() {
    assert!(warns(&format!("{B}fn f(x: B)\n  x.b\nend")).is_empty());
    // Also through a locally inferred instance, and on a built-in class.
    assert!(warns(&format!("{B}let v = B(1)\nprint(v.b)")).is_empty());
    assert!(warns("let r = Rect(0, 0, 1, 1)\nprint(r.w)").is_empty());
}

#[test]
fn field_check_does_not_fire_on_records_or_any() {
    // A plain record has no declared fields to check against, and an
    // un-annotated parameter is `any`.
    assert!(warns("let r = {a: 1}\nprint(r.nosuch)").is_empty());
    assert!(warns("fn f(x)\n  x.nosuch\nend").is_empty());
    assert!(warns("fn f(x: record)\n  x.nosuch\nend").is_empty());
}

#[test]
fn a_method_name_is_not_read_as_a_field() {
    // `x.go()` is method syntax, and dispatch reaches user methods,
    // built-in class methods and globals — none of which are fields.
    assert!(warns(&format!("{B}fn B.go(x: B)\n  x.b\nend\nprint(B(1).go())")).is_empty());
    assert!(warns("let r = Rect(0, 0, 4, 4)\nprint(r.center_x())").is_empty());
    assert!(warns(&format!("{B}print(B(1).str())")).is_empty());
}

// ── Lambda / bound-function parameter types are checked at call sites ───
#[test]
fn calling_a_lambda_binding_checks_its_parameter_types() {
    let w = warns("let f = fn(n: int) -> n\nprint(f(\"hi\"))");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("argument 1"), "{w:?}");
    assert!(warns("let f = fn(n: int) -> n\nprint(f(5))").is_empty());
}

#[test]
fn calling_a_function_through_a_binding_checks_it() {
    let w = warns("fn g(s: string)\n  s\nend\nlet h = g\nprint(h(1))");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("argument 1"), "{w:?}");
    // The alias chains, and a matching call stays silent.
    let c = warns("fn g(s: string)\n  s\nend\nlet h = g\nlet i = h\nprint(i(1))");
    assert_eq!(c.len(), 1, "{c:?}");
    assert!(warns("fn g(s: string)\n  s\nend\nlet h = g\nprint(h(\"x\"))").is_empty());
}

#[test]
fn a_bound_functions_declared_return_type_flows_out() {
    let w = warns("fn g(n: int) -> string\n  str(n)\nend\nlet h = g\nlet x: int = h(1)");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("`x` declared `int`"), "{w:?}");
}

#[test]
fn a_lambda_immediately_invoked_is_checked() {
    let w = warns("print((fn(n: int) -> n)(\"hi\"))");
    assert_eq!(w.len(), 1, "{w:?}");
}

#[test]
fn rebinding_a_function_name_drops_its_old_signature() {
    // The binding now holds a different function, so the old parameter
    // types say nothing about the new one.
    assert!(warns("let f = fn(n: int) -> n\nf = fn(s) -> s\nprint(f(\"hi\"))").is_empty());
    // A `var` cell is never trusted in the first place.
    assert!(warns("var f = fn(n: int) -> n\nprint(f(\"hi\"))").is_empty());
}

#[test]
fn a_nested_function_shadows_a_top_level_one() {
    // The inner `f` is the one being called, so the outer signature must
    // not be used against it.
    assert!(
        warns("fn f(n: int)\n  n\nend\nfn outer()\n  fn f(s: string)\n    s\n  end\n  f(\"x\")\nend")
            .is_empty()
    );
    // …and the inner signature *is* used.
    let w = warns("fn outer()\n  fn f(s: string)\n    s\n  end\n  f(1)\nend");
    assert_eq!(w.len(), 1, "{w:?}");
}

// ── Arity: no overload matches (finding B5) ─────────────────────────────
#[test]
fn a_call_with_no_matching_arity_warns() {
    let w = warns("fn f(a, b)\n  a\nend\nprint(f(1))");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("`f`") && w[0].contains('2'), "{w:?}");
}

#[test]
fn arity_overloads_are_all_candidates() {
    assert!(warns("fn f(a)\n  a\nend\nfn f(a, b)\n  a\nend\nf(1)\nf(1, 2)").is_empty());
    let w = warns("fn f(a)\n  a\nend\nfn f(a, b)\n  a\nend\nf(1, 2, 3)");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("1 or 2"), "{w:?}");
}

#[test]
fn constructor_arity_is_checked() {
    let w = warns("class P\n  x: int,\n  y: int,\nend\nprint(P(1))");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("`P`"), "{w:?}");
    assert!(warns("class P\n  x: int,\n  y: int,\nend\nprint(P(1, 2))").is_empty());
    assert!(warns("print(Rect(0, 0, 1, 1))").is_empty());
}

/// The motivating case for `num` (plan §12 Q5): `Rect`'s edges take either
/// numeric width, so before `num` they were un-annotated and this was
/// caught only at runtime.
#[test]
fn a_non_numeric_rect_field_warns() {
    let w = warns(r#"let r = Rect("a", 1, 2, 3)"#);
    assert_eq!(w.len(), 1, "expected exactly one warning, got {w:?}");
    assert!(w[0].contains("num"), "{}", w[0]);
    assert!(w[0].contains("string"), "{}", w[0]);
}

/// Both numeric widths are accepted, mixed and matched, with no warning —
/// that is the entire point of the type.
#[test]
fn either_numeric_width_fills_a_num_slot() {
    assert!(warns("let r = Rect(1, 2, 3, 4)").is_empty());
    assert!(warns("let r = Rect(1.5, 2.5, 3.5, 4.5)").is_empty());
    assert!(warns("let r = Rect(1, 2.5, 3, 4.5)").is_empty());
}

#[test]
fn a_num_annotation_checks_bindings_params_and_returns() {
    assert!(warns("let x: num = 1").is_empty());
    assert!(warns("let x: num = 1.5").is_empty());
    assert_eq!(warns(r#"let x: num = "hi""#).len(), 1);

    assert!(warns("fn f(a: num) a end\nf(1)\nf(2.5)").is_empty());
    assert_eq!(warns("fn f(a: num) a end\nf(\"hi\")").len(), 1);

    assert!(warns("fn f() -> num\n  1\nend").is_empty());
    assert_eq!(warns("fn f() -> num\n  \"hi\"\nend").len(), 1);
}

/// `num` widens; it never narrows. Passing one to an `int` slot needs the
/// explicit cast, or the checker would be sanctioning an implicit one.
#[test]
fn a_num_does_not_fill_an_int_slot_without_a_cast() {
    let src = "fn takes_int(a: int) a end\nfn f(n: num)\n  takes_int(n)\nend";
    assert_eq!(warns(src).len(), 1, "{:?}", warns(src));
    let cast = "fn takes_int(a: int) a end\nfn f(n: num)\n  takes_int(int(n))\nend";
    assert!(warns(cast).is_empty(), "{:?}", warns(cast));
}

#[test]
fn method_arity_is_checked() {
    let src =
        "class P\n  x: int,\n  y: int,\nend\nfn P.shift(p: P, dx: int)\n  p.x + dx\nend\n";
    let w = warns(&format!("{src}print(P(1, 2).shift())"));
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("shift"), "{w:?}");
    assert!(warns(&format!("{src}print(P(1, 2).shift(3))")).is_empty());
    // A method overloaded by arity accepts either.
    let two =
        "class Q\n  x: int,\nend\nfn Q.f(q: Q)\n  1\nend\nfn Q.f(q: Q, n: int)\n  n\nend\n";
    assert!(warns(&format!("{two}print(Q(1).f())\nprint(Q(1).f(2))")).is_empty());
}

// ── Method return types (chunk T) ───────────────────────────────────────

const P: &str = "class P\n  x: int,\nend\n";

#[test]
fn a_methods_declared_return_type_is_inferred() {
    let src = format!("{P}fn P.n(p: P) -> int\n  p.x\nend\n");
    let w = warns(&format!("{src}let s: string = P(1).n()"));
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("int"), "{w:?}");
    assert!(warns(&format!("{src}let i: int = P(1).n()")).is_empty());
}

#[test]
fn a_method_with_no_return_annotation_still_infers_any() {
    let src = format!("{P}fn P.n(p: P)\n  p.x\nend\n");
    assert!(warns(&format!("{src}let s: string = P(1).n()")).is_empty());
}

#[test]
fn a_methods_declared_parameters_check_its_arguments() {
    let src = format!("{P}fn P.shift(p: P, dx: int)\n  p.x + dx\nend\n");
    let w = warns(&format!(r#"{src}print(P(1).shift("a"))"#));
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("int"), "{w:?}");
    assert!(warns(&format!("{src}print(P(1).shift(2))")).is_empty());
}

/// Every guard that leaves a call *dispatched* must also leave its type
/// unknown — inferring from a declaration the call may not reach would be
/// worse than inferring nothing.
#[test]
fn the_dispatch_guards_also_block_return_type_inference() {
    // A field of that name outranks the method: data beats declarations.
    let shadow = "class F\n  n: function,\nend\nfn F.n(f: F) -> int\n  1\nend\n";
    assert!(warns(&format!("{shadow}let s: string = F(fn() -> 1).n()")).is_empty());
    // A method the class does not declare can still reach a global native.
    assert!(warns(&format!("{P}let s: string = P(1).keys()")).is_empty());
    // An arity no overload accepts resolves to nothing at runtime, so the
    // arity warning is the only one — no type claim rides along with it.
    let src = format!("{P}fn P.n(p: P) -> int\n  p.x\nend\n");
    let w = warns(&format!("{src}let s: string = P(1).n(1, 2)"));
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("argument"), "{w:?}");
    // An un-annotated receiver is `any`, so there is no class to consult.
    let any = format!("{P}fn P.n(p: P) -> int\n  p.x\nend\n");
    assert!(warns(&format!("{any}fn f(v)\n  let s: string = v.n()\nend")).is_empty());
}

/// The built-in `Rect` methods are the ones every UI script calls, and
/// `num` (chunk S) is exactly what the four edge accessors return — they
/// run the same arithmetic the language does, so an int rect stays int.
#[test]
fn the_builtin_rect_methods_are_typed() {
    for m in ["center_x", "center_y", "right", "bottom"] {
        let w = warns(&format!("let s: string = Rect(0, 0, 4, 4).{m}()"));
        assert_eq!(w.len(), 1, "{m}: {w:?}");
        assert!(w[0].contains("num"), "{m}: {w:?}");
        assert!(warns(&format!("let n: num = Rect(0, 0, 4, 4).{m}()")).is_empty());
    }
    // `inset` and `offset` return another Rect, so they chain.
    let w = warns("let s: string = Rect(0, 0, 4, 4).inset(1)");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("Rect"), "{w:?}");
    assert!(warns("let r: Rect = Rect(0, 0, 8, 8).inset(1).offset(2, 3)").is_empty());
    // And their margin arguments are numbers.
    let bad = warns(r#"print(Rect(0, 0, 4, 4).inset("a"))"#);
    assert_eq!(bad.len(), 1, "{bad:?}");
    assert!(bad[0].contains("num"), "{bad:?}");
}

#[test]
fn a_lambda_binding_called_with_the_wrong_count_warns() {
    let w = warns("let f = fn(a) -> a\nprint(f(1, 2))");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("`f`"), "{w:?}");
}

#[test]
fn arity_checks_stay_off_unknown_callables() {
    // Builtins take flexible argument counts and declare no signature.
    assert!(warns("print(1, 2, 3)\nprint()").is_empty());
    // A name the module never declares says nothing.
    assert!(warns("mystery(1, 2)").is_empty());
    // Nor does a method the class does not declare — dispatch can still
    // reach a global native with the receiver prepended.
    assert!(warns("class P\n  x: int\nend\nprint(P(1).keys())").is_empty());
    // A field holding a function is called through the field, not a method.
    assert!(warns("class P\n  f: function\nend\nprint(P(fn(a) -> a).f(1))").is_empty());
}

#[test]
fn a_variant_named_like_a_class_is_not_its_constructor() {
    // A variant is a member of its enum, so `Shape.Rect(3, 4)` says
    // nothing about the built-in `Rect` and its four fields…
    let src = "enum Shape\n  Circle(radius),\n  Rect(w, h),\nend\n";
    assert!(warns(&format!("{src}print(Shape.Rect(3, 4))")).is_empty());
    assert!(warns(&format!("{src}print(Shape.Circle(1))")).is_empty());
    // …and no longer takes the bare name away from the class.
    let w = warns(&format!("{src}print(Rect(3, 4))"));
    assert_eq!(w.len(), 1, "{w:?}");
    // An enum *named* `Rect` does: the name is the enum's.
    assert!(warns("enum Rect\n  unit(w, h),\nend\nprint(Rect.unit(3, 4))").is_empty());
}

#[test]
fn a_fn_shadowing_a_class_name_is_checked_as_the_fn() {
    // `fn Rect(a, b)` wins over the built-in constructor at runtime, so the
    // class's four fields say nothing about this call.
    assert!(warns("fn Rect(a, b)\n  a + b\nend\nprint(Rect(1, 2))").is_empty());
    let w = warns("fn Rect(a, b)\n  a + b\nend\nprint(Rect(1))");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("expects 2 arguments"), "{w:?}");
}

// ── named arguments ─────────────────────────────────────────────────

#[test]
fn a_named_argument_matching_a_parameter_is_silent() {
    let f = "fn sub(a, b)\n  a - b\nend\n";
    assert!(warns(&format!("{f}print(sub(b: 1, a: 2))")).is_empty());
    assert!(warns(&format!("{f}print(sub(1, b: 2))")).is_empty());
    assert!(warns(&format!("{f}print(sub(1, 2))")).is_empty());
}

#[test]
fn an_unknown_parameter_name_warns() {
    let w = warns("fn sub(a, b)\n  a - b\nend\nprint(sub(a: 1, c: 2))");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].contains("sub() has no parameter named 'c' (parameters: 'a', 'b')"),
        "{w:?}"
    );
}

#[test]
fn a_slot_filled_twice_warns() {
    // Positionally and then by name…
    let w = warns("fn sub(a, b)\n  a - b\nend\nprint(sub(1, a: 2))");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].contains(
            "sub() got multiple values for parameter 'a' (argument 1 already fills it)"
        ),
        "{w:?}"
    );
    // …and twice by name.
    let w = warns("fn sub(a, b)\n  a - b\nend\nprint(sub(b: 1, b: 2))");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].contains(
            "sub() got multiple values for parameter 'b' (argument 1 already fills it)"
        ),
        "{w:?}"
    );
}

#[test]
fn the_overload_the_count_selects_is_the_one_checked() {
    let src = "fn g(x)\n  x\nend\nfn g(x, limit)\n  x + limit\nend\n";
    assert!(warns(&format!("{src}print(g(x: 1))")).is_empty());
    assert!(warns(&format!("{src}print(g(1, limit: 2))")).is_empty());
    // `limit` belongs to the two-argument overload, not the one-argument
    // one the count selects here.
    let w = warns(&format!("{src}print(g(limit: 1))"));
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].contains("g() has no parameter named 'limit' (parameters: 'x')"),
        "{w:?}"
    );
}

#[test]
fn a_constructors_parameters_are_its_fields() {
    let cls = "class P\n  x: int, y: int\nend\n";
    assert!(warns(&format!("{cls}print(P(y: 2, x: 1))")).is_empty());
    let w = warns(&format!("{cls}print(P(x: 1, z: 2))"));
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].contains("P() has no parameter named 'z' (parameters: 'x', 'y')"),
        "{w:?}"
    );
    let w = warns(&format!("{cls}print(P(1, x: 2))"));
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].contains(
            "P() got multiple values for parameter 'x' (argument 1 already fills it)"
        ),
        "{w:?}"
    );
}

#[test]
fn lambdas_and_nested_fns_are_checked_too() {
    let w = warns("let f = fn(a, b) -> a + b\nprint(f(a: 1, c: 2))");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].contains("f() has no parameter named 'c' (parameters: 'a', 'b')"),
        "{w:?}"
    );
    assert!(warns("let f = fn(a, b) -> a + b\nprint(f(b: 1, a: 2))").is_empty());

    // A lambda invoked in place has no name to blame.
    let w = warns("print((fn(a) -> a)(nope: 1))");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("this lambda has no parameter named"), "{w:?}");

    // A nested declaration shadows the module function, names and all.
    let src = "fn outer()\n  fn inner(q)\n    q\n  end\n  inner(q: 1)\nend\nprint(outer())";
    assert!(warns(src).is_empty());
    let bad = "fn outer()\n  fn inner(q)\n    q\n  end\n  inner(r: 1)\nend\nprint(outer())";
    let w = warns(bad);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].contains("inner() has no parameter named 'r' (parameters: 'q')"),
        "{w:?}"
    );
}

#[test]
fn a_rebound_name_is_checked_against_the_function_it_now_holds() {
    let src = "fn a_fn(alpha)\n  alpha\nend\nfn b_fn(beta)\n  beta\nend\n";
    // The binding carries the names forward through an alias…
    assert!(warns(&format!("{src}let f = a_fn\nprint(f(alpha: 1))")).is_empty());
    let w = warns(&format!("{src}let f = a_fn\nprint(f(beta: 1))"));
    assert_eq!(w.len(), 1, "{w:?}");
    // …and a re-assignment replaces them.
    let w = warns(&format!(
        "{src}var f = a_fn\nset f = b_fn\nprint(f(alpha: 1))"
    ));
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].contains("f() has no parameter named 'alpha' (parameters: 'beta')"),
        "{w:?}"
    );
}

#[test]
fn unknown_callees_keep_the_runtime_check_as_their_only_one() {
    // A builtin declares no parameter names; the VM refuses the call.
    assert!(warns("print(append(a: 1, b: 2))").is_empty());
    // Nor does a name this module never declares.
    assert!(warns("mystery(whatever: 1)").is_empty());
    // A method's parameter names are not in the class table, so a named
    // argument to one is left to the VM as well.
    let cls = "class P\n  x: int\nend\nfn P.shift(p, dx)\n  p.x + dx\nend\n";
    assert!(warns(&format!("{cls}print(P(1).shift(dx: 2))")).is_empty());
    // A parameter holding a function says nothing about its parameters.
    assert!(
        warns("fn call_it(g)\n  g(anything: 1)\nend\nprint(call_it(fn(a) -> a))").is_empty()
    );
}

/// A qualified call through a module namespace is checked against that
/// module's declared signature, exactly as the bare-name call is. Most
/// callers of a library reach it this way (`bloom.button(r, label)`), so
/// without this an annotation on a library buys nothing where it is used.
#[test]
fn a_qualified_call_is_checked_like_a_bare_one() {
    let src = "fn scaled(r: Rect, s: num) -> Rect\n  r\nend\n";
    let ns = |alias: &str, names: &[&str]| {
        HashMap::from([(
            alias.to_string(),
            names.iter().map(|n| n.to_string()).collect::<HashSet<_>>(),
        )])
    };
    let m = ns("m", &["scaled"]);

    assert!(warns_with_namespaces(&format!("{src}m.scaled(Rect(0,0,1,1), 2)"), &m).is_empty());

    let w = warns_with_namespaces(&format!("{src}m.scaled(\"no\", 2)"), &m);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("expected `Rect`, found `string`"), "{w:?}");

    // Arity, too.
    let w = warns_with_namespaces(&format!("{src}m.scaled(Rect(0,0,1,1))"), &m);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("expects 2 arguments, got 1"), "{w:?}");

    // And the declared return type flows out of the call.
    let w = warns_with_namespaces(
        &format!("{src}let n: int = m.scaled(Rect(0,0,1,1), 2)"),
        &m,
    );
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("declared `int` but assigned `Rect`"), "{w:?}");
}

/// The three guards that keep the namespace rule off an ordinary field
/// access. Each one, alone, must send the call back down the method path.
#[test]
fn a_namespace_call_needs_an_unshadowed_alias_that_exports_the_name() {
    let src = "fn scaled(r: Rect, s: num) -> Rect\n  r\nend\n";
    let ns = |alias: &str, names: &[&str]| {
        HashMap::from([(
            alias.to_string(),
            names.iter().map(|n| n.to_string()).collect::<HashSet<_>>(),
        )])
    };

    // The module does not export that name: some *other* module's `scaled`
    // must not answer for it.
    let w = warns_with_namespaces(
        &format!("{src}m.scaled(\"no\", 2)"),
        &ns("m", &["something_else"]),
    );
    assert!(w.is_empty(), "{w:?}");

    // A local binding shadows the alias, as it does at runtime.
    let w = warns_with_namespaces(
        &format!("{src}let m = {{scaled: fn(a, b) -> a}}\nm.scaled(\"no\", 2)"),
        &ns("m", &["scaled"]),
    );
    assert!(w.is_empty(), "{w:?}");

    // The object is an expression, not a bare name.
    let w = warns_with_namespaces(
        &format!("{src}f().scaled(\"no\", 2)"),
        &ns("m", &["scaled"]),
    );
    assert!(w.is_empty(), "{w:?}");

    // A file with no imports at all is unaffected.
    let w = warns(&format!("{src}m.scaled(\"no\", 2)"));
    assert!(w.is_empty(), "{w:?}");
}

/// Natives declare argument slots (`builtin_types::builtin_param_slots`):
/// a statically known type the native is certain to refuse warns, in the
/// same shape as a declared parameter.
#[test]
fn native_arguments_are_checked_against_their_slots() {
    let w = warns("print(sqrt(\"x\"))");
    assert_eq!(w, ["argument 1 to `sqrt`: expected a number or a vector, found `string`"]);
    let w = warns("print(range({r: 1}))");
    assert_eq!(w, ["argument 1 to `range`: expected a number, found `record`"]);
    let w = warns("print(join(\",\", [1]))");
    assert_eq!(
        w,
        [
            "argument 1 to `join`: expected a list, found `string`",
            "argument 2 to `join`: expected a string, found `list`",
        ]
    );
    // A host's natives are held to the declarations of its interface
    // module, the same way.
    let iface = "native fn key_down(key: string) -> bool\n\
                     native fn text_width(text: string, style) -> int\n\
                     native fn text_width(text: string, size, font?) -> int\n";
    let w = warns(&format!("{iface}print(key_down(1), len(3))"));
    assert_eq!(w.len(), 2, "{w:?}");
    let w = warns(&format!("{iface}print(text_width(12, {{size: 13}}))"));
    assert_eq!(w, ["argument 1 to `text_width`: expected a string, found `int`"]);
    // An undeclared name is not a native at all: nothing is assumed.
    assert!(warns("print(key_down(1))").is_empty());
}

/// A key name written as a literal is checked against `crate::keys`:
/// `key_pressed("enter")` is always false, the key being `"return"`.
#[test]
fn literal_key_names_are_checked() {
    let iface = "native fn key_down(key: string) -> bool\n\
                     native fn key_pressed(key: string) -> bool\n\
                     native fn key_released(key: string) -> bool\n";
    let w = warns(&format!("{iface}print(key_pressed(\"enter\"))"));
    assert_eq!(
        w,
        ["argument 1 to `key_pressed`: `\"enter\"` is not a key name; did you mean `\"return\"`?"]
    );
    let w = warns(&format!("{iface}print(key_down(\"Escape\"), key_released(\"xyzzy\"))"));
    assert_eq!(w.len(), 2, "{w:?}");
    assert!(w[0].contains("did you mean `\"escape\"`"), "{w:?}");
    assert!(w[1].contains("always false"), "{w:?}");
    // Canonical names, and keys that are not literals, are fine.
    let w = warns(&format!(
        "{iface}let k = \"enter\"\nprint(key_pressed(\"return\"), key_down(\"a\"), key_down(k))"
    ));
    assert!(w.is_empty(), "{w:?}");
    // A user `fn` of the name is not the native.
    let w = warns("fn key_pressed(k) k == \"enter\" end\nprint(key_pressed(\"enter\"))");
    assert!(w.is_empty(), "{w:?}");
}

/// A named call is checked the same way: the names are bound to the
/// native's declared parameters first, so each argument is held to the
/// slot it actually fills — and blamed at the position it was written.
#[test]
fn named_native_arguments_are_checked_against_the_slot_they_fill() {
    let w = warns("print(sqrt(x: \"s\"))");
    assert_eq!(w, ["argument 1 to `sqrt`: expected a number or a vector, found `string`"]);
    let w = warns("print(join(separator: 3, list: [1]))");
    assert_eq!(w, ["argument 1 to `join`: expected a string, found `int`"]);
    let w = warns("print(join(separator: \",\", list: [1]), clamp(hi: 3, value: 5, lo: 0))");
    assert!(w.is_empty(), "{w:?}");
    // The result type follows the slots too.
    let w = warns("let n: string = pow(exp: 2, base: 3)\nprint(n)");
    assert_eq!(w.len(), 1, "{w:?}");
    // Names that do not bind are `globals::unresolved_globals`'s to
    // report; nothing is guessed here.
    let w = warns("print(sqrt(y: \"s\"))");
    assert!(w.is_empty(), "{w:?}");
}

/// Only a definite mismatch warns: numbers of either width, class
/// instances as records, unknown types, and every unlisted native pass.
#[test]
fn native_argument_slots_are_conservative() {
    for src in [
        "print(sqrt(2), sqrt(2.5), range(1, 4), range(0, 10, 2))",
        "fn f(x) sqrt(x) end\nprint(f(1))",
        "class P\n  x: int\nend\nprint(keys(P(1)), values({a: 1}))",
        "print(len([1]), len(\"ab\"), upper(\"a\"), split(\"a,b\", \",\"))",
        "native fn text_width(text: string, style) -> int\n\
             native fn text_width(text: string, size, font?) -> int\n\
             print(text_width(\"a\", 13), text_width(\"a\", {size: 13}), text_width(\"a\", 13, \"ui\"))",
        // Coercing or type-dispatching natives are unlisted.
        "print(fixed(true), min(\"a\", \"b\"), mag(vec2(1, 2)), str([1]))",
        // A user function of the same name shadows the native.
        "fn sqrt(s) s end\nprint(sqrt(\"x\"))",
    ] {
        let w = warns(src);
        assert!(w.is_empty(), "{src}: {w:?}");
    }
    // A local binding shadows the native too.
    assert!(warns("let range = fn(r) -> r\nprint(range({r: 1}))").is_empty());
}

/// [`warns`] with the body-derived parameter requirements the compiler
/// supplies ([`super::param_reqs`]).
fn warns_with_reqs(src: &str) -> Vec<String> {
    let (_, mut stmts) = crate::rewrite::parse_ast(src).expect("parse");
    crate::desugar::desugar(&mut stmts);
    let mut classes = crate::classes::ClassTable::new();
    crate::compiler::collect_type_decls(&mut classes, &stmts, None);
    let sigs = crate::compiler::collect_fn_signatures(&stmts, &classes);
    let names = crate::compiler::collect_fn_param_names(&stmts);
    let reqs = super::param_reqs::collect(
        &stmts,
        &|_| false,
        &crate::native_decl::NativeDecls::new(),
    );
    let namespaces = HashMap::new();
    let mut ctx = CheckContext::new(&sigs, &names, &classes, &namespaces);
    ctx.param_reqs = Some(&reqs);
    check_module(&stmts, &ctx)
        .0
        .into_iter()
        .map(|d| d.message)
        .collect()
}

/// An overload with defaults is named by the range of counts it takes,
/// and held to its body for the arguments a call does pass.
#[test]
fn overload_with_defaults_is_held_to_its_body() {
    let src = "native fn _native_rect(x: num, y: num, w: num, h: num, r: num, g: num, b: num, a?: num) = \"draw_rect\"\n\
                   fn box(r, c, a = 255)\n  \
                   _native_rect(r.x, r.y, r.w, r.h, c.r, c.g, c.b, a)\nend\n\
                   fn box(x, y, w, h, c, a = 255)\n  \
                   _native_rect(x, y, w, h, c.r, c.g, c.b, a)\nend\n";
    let w = warns_with_reqs(&format!("{src}box(0, 0, 4, 4, 9)"));
    assert_eq!(
        w,
        ["argument 5 to `box`: the 5-6-argument `box` reads field `r` from it, found `int` \
              (`box` overloads by argument count alone: 2-3, 5-6)"]
    );
    let w = warns_with_reqs(&format!("{src}box({{x: 0}}, {{r: 1}}, {{r: 1}})"));
    assert_eq!(
        w,
        ["argument 3 to `box`: the 2-3-argument `box` uses it as a number, found `record` \
              (`box` overloads by argument count alone: 2-3, 5-6)"]
    );
    assert!(warns_with_reqs(&format!("{src}box({{x: 0}}, {{r: 1}})")).is_empty());
}

/// A call whose arity selects an overload that certainly cannot take its
/// arguments warns at the argument, naming what the overload does with it.
#[test]
fn overload_selected_by_arity_is_held_to_its_body() {
    let src = "native fn _native_rect(x: num, y: num, w: num, h: num, r: num, g: num, b: num, a?: num) = \"draw_rect\"\n\
                   fn box(r, c)\n  _native_rect(r.x, r.y, r.w, r.h, c.r, c.g, c.b)\nend\n\
                   fn box(x, y, w, h, c)\n  _native_rect(x, y, w, h, c.r, c.g, c.b)\nend\n";
    let w = warns_with_reqs(&format!("{src}box(0, 0, 4, 4, 9)"));
    assert_eq!(
        w,
        ["argument 5 to `box`: the 5-argument `box` reads field `r` from it, found `int` \
              (`box` overloads by argument count alone: 2, 5)"]
    );
    let w = warns_with_reqs(&format!("{src}box(0, {{r: 1}}, 4, 4, {{r: 1, g: 2, b: 3}})"));
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("argument 2 to `box`: the 5-argument `box` uses it as a number, found `record`"), "{w:?}");
    // Well-shaped calls, and calls of unknown types, pass.
    for call in [
        "box(0, 0, 4, 4, {r: 1, g: 2, b: 3})",
        "box({x: 0, y: 0, w: 4, h: 4}, {r: 1, g: 2, b: 3})",
        "fn go(a, b) box(a, b) end",
    ] {
        let w = warns_with_reqs(&format!("{src}{call}"));
        assert!(w.is_empty(), "{call}: {w:?}");
    }
}

/// A declared parameter type is checked by the ordinary rule and not
/// reported twice; a local of the same name is some other callable.
#[test]
fn param_requirements_defer_to_declarations_and_locals() {
    let w = warns_with_reqs("fn f(p: int)\n  p.x\nend\nprint(f(\"s\"))");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("expected `int`"), "{w:?}");
    let w = warns_with_reqs("fn f(p)\n  p.x\nend\nfn g(f)\n  f(3)\nend");
    assert!(w.is_empty(), "{w:?}");
}

// ── `sort_by`'s key function must return a number or a string ───────────

#[test]
fn sort_by_warns_on_a_lambda_key_it_cannot_order() {
    let w = warns("let xs = [[1, 2]]\nprint(sort_by(xs, fn(x) -> [x[0], x[1]]))");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("argument 2 to `sort_by`"), "{w:?}");
    assert!(w[0].contains("found `list`"), "{w:?}");
    let w = warns("print(sort_by([1], fn(x) -> {k: x}))");
    assert!(w[0].contains("found `record`"), "{w:?}");
    let w = warns("print(sort_by([1], fn(x) -> x > 0))");
    assert!(w[0].contains("found `bool`"), "{w:?}");
}

#[test]
fn sort_by_accepts_number_string_and_unknown_keys() {
    for key in ["x", "x * 2", "1.5", "\"s\"", "str(x)", "x.name"] {
        let w = warns(&format!("print(sort_by([1], fn(x) -> {key}))"));
        assert!(w.is_empty(), "{key}: {w:?}");
    }
}

#[test]
fn sort_by_checks_every_return_of_a_lambda_key() {
    let w = warns(
        "print(sort_by([1], fn(x)\n  if x > 1 then return [x] end\n  x\nend))",
    );
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("found `list`"), "{w:?}");
    // A `return` in a lambda nested inside the key function is not the
    // key function's.
    let w = warns(
        "print(sort_by([1], fn(x)\n  let g = fn(y)\n    return [y]\n  end\n  x\nend))",
    );
    assert!(w.is_empty(), "{w:?}");
}

#[test]
fn sort_by_checks_a_named_key_functions_declared_return_type() {
    let w = warns("fn pair(x) -> list\n  [x, x]\nend\nprint(sort_by([1], pair))");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("found `list`"), "{w:?}");
    assert!(warns("fn k(x) -> num\n  x\nend\nprint(sort_by([1], k))").is_empty());
    // Undeclared: nothing is known, so nothing is said.
    assert!(warns("fn k(x)\n  [x]\nend\nprint(sort_by([1], k))").is_empty());
}

#[test]
fn sort_by_checks_a_named_key_argument() {
    let w = warns("print(sort_by(descending: true, key: fn(x) -> [x], list: [1]))");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("found `list`"), "{w:?}");
}

#[test]
fn sort_by_wants_a_list_and_a_function() {
    let w = warns("print(sort_by([1], 3))");
    assert!(w[0].contains("expected a function"), "{w:?}");
    let w = warns("print(sort_by(\"abc\", fn(c) -> c))");
    assert!(w[0].contains("expected a list"), "{w:?}");
}

/// `+` with an operand proven a string raises whatever the other side is:
/// an error when the other side's type is known, a warning when it is not.
/// Numeric `+`, and `+` on two unknowns, say nothing.
#[test]
fn string_plus_is_reported_at_check_time() {
    let w = warns("let n = 3\nlet s = \"total: \" + n");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].starts_with("Cannot add string and int — use ++"), "{w:?}");
    let w = warns("let x = 4\nlet s = \"v {x}\" + 1.5");
    assert!(w[0].starts_with("Cannot add string and float"), "{w:?}");
    let w = warns("let s = str(1) + 2");
    assert!(w[0].starts_with("Cannot add string and int"), "{w:?}");
    let w = warns("fn g() -> int\n  3\nend\nlet s = \"b: \" + g()");
    assert!(w[0].starts_with("Cannot add string and int"), "{w:?}");
    let w = warns("let s = 2 + \"x\"");
    assert!(w[0].starts_with("Cannot add int and string"), "{w:?}");
    // The other side unknown: a warning naming ++.
    let w = warns("fn h(q)\n  \"c: \" + q\nend");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("`+` with a string operand fails when it runs"), "{w:?}");
    assert!(w[0].contains("use ++ to concatenate"), "{w:?}");
    // No string in sight: nothing.
    assert!(warns("fn h(a, b)\n  a + b\nend\nlet n = h(1, 2) + 3").is_empty());
    assert!(warns("let s = \"a\" ++ 3").is_empty());
}

/// `??` answers nil, and a list index past the end is an error.
#[test]
fn a_fallback_for_a_list_index_warns_and_one_for_a_key_does_not() {
    let w = warns("fn f(xs: list) -> any\n  xs[0] ?? 1\nend");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("first(xs)"), "{w:?}");
    assert!(warns("let i = 2\nlet y = [1, 2][i] ?? 0")[0].contains("len(xs)"));
    for ok in [
        "fn f(m: map) -> any\n  m[0] ?? 1\nend",
        "fn f(r: record, k: string) -> any\n  r[k] ?? 1\nend",
        // Not known to be a list.
        "fn f(x) -> any\n  x[0] ?? 1\nend",
        // The field is what may be absent, not the element.
        "fn f(xs: list) -> any\n  xs[0].name ?? 1\nend",
        "fn f(xs: list) -> any\n  first(xs) ?? 1\nend",
    ] {
        assert!(warns(ok).is_empty(), "{ok}: {:?}", warns(ok));
    }
}

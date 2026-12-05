use super::*;
use crate::cst::parse_cst;
use crate::lexer::Lexer;
use crate::parse::Parser;
use crate::types::Type;

/// Parse `src` the ordinary way (the authoritative AST).
fn direct_ast(src: &str) -> Result<Vec<Stmt>, String> {
    let mut lexer = Lexer::new(src);
    lexer.tokenize()?;
    let mut parser = Parser::new(lexer.tokens.clone(), lexer.token_spans.clone());
    parser.parse_program()
}

/// Parse `src` through the CST and project the AST back out.
fn projected_ast(src: &str) -> Result<Vec<Stmt>, String> {
    let green = parse_cst(src)?;
    project(&SyntaxNode::new_root(green))
}

/// The 3c invariant: the projection reproduces the parser's AST exactly —
/// kinds, values, and spans. Compared via Debug formatting, which covers
/// every field including SourceSpan line/column/offset.
fn assert_projects(src: &str) {
    let direct = direct_ast(src).expect("direct parse");
    let projected = projected_ast(src).expect("projected parse");
    assert_eq!(
        format!("{direct:#?}"),
        format!("{projected:#?}"),
        "projected AST differs from parser AST for {src:?}"
    );
}

/// A `?.` lives only in the CST's tokens — the projection has to recover it
/// from the `QuestionDot` child, or a program modified through the CST
/// would silently come back with every optional read turned hard.
#[test]
fn projects_optional_access() {
    assert_projects("a?.b\n");
    assert_projects("a?.b.c\n");
    assert_projects("a.b?.c\n");
    assert_projects("a?.[0]\n");
    assert_projects("a?.b ?? \"d\"\n");
    assert_projects("f(a?.b, a.b)\n");
}

/// A `name:` argument label lives in a NamedArg wrapper node; the
/// projection has to lift it back into the parallel `arg_names`, or a call
/// edited through the CST would come back with its arguments positional.
#[test]
fn projects_named_arguments() {
    assert_projects("f(1, b: 2)\n");
    assert_projects("f(a: 1, b: 2)\n");
    assert_projects("f(end: 1)\n");
    assert_projects("x |> f(b: 2)\n");
    assert_projects("f(a: {b: 1})\n");
}

#[test]
fn projects_computed_record_keys() {
    assert_projects("let r = {[k]: 1}\n");
    assert_projects("let r = {a: 1, [k ++ \"x\"]: f(2), ...rest, b: 3}\n");
    assert_projects("let r = {\n  [keys[0]]: {[k]: 1},\n}\n");
}

#[test]
fn projects_spread_arguments() {
    assert_projects("f(...args)\n");
    assert_projects("f(1, 2, ...rest)\n");
    assert_projects("x |> f(...{b: 2})\n");
    assert_projects("m.f(...[1, 2])\n");
}

#[test]
fn projects_default_parameter_values() {
    assert_projects("fn f(a, b = 1)\n  a\nend\n");
    assert_projects("fn f(a, b: num = a * 2, c = [])\n  a\nend\n");
    assert_projects("let g = fn(a, b = {x: 1}) -> a\n");
    assert_projects("let g = fn(cb = fn(x) -> x, n = f(1, 2))\n  cb(n)\nend\n");
    assert_projects("fn Rect.grow(r, by = 1)\n  r\nend\n");
    // The default is on the AST, as an expression of its own.
    let ast = projected_ast("fn f(a, b: int = 2)\n  a\nend\n").expect("parse");
    let StmtKind::FnDecl { params, .. } = &ast[0].kind else {
        panic!("expected a fn declaration");
    };
    assert!(params[0].default.is_none());
    assert!(matches!(
        params[1].default.as_ref().map(|d| &d.kind),
        Some(ExprKind::Literal(Literal::Int(2)))
    ));
    assert_eq!(params[1].ty.as_ref().map(|t| t.name.as_str()), Some("int"));
}

#[test]
fn projects_core_statements() {
    assert_projects("let x = 1\n");
    assert_projects("x = 2\n");
    assert_projects("x += 1\ny *= 2 + 3\n");
    assert_projects("a.b = 1\na[0] = 2\na.b.c += 3\n");
    assert_projects("fn add(a, b)\n  a + b\nend\n");
    assert_projects("fn none()\nend\n");
    assert_projects("for i in [1, 2] do\n  print(i)\nend\n");
    // The value-position `for` (an expression that projects to ExprKind::For).
    assert_projects("x = for i in [1, 2] do\n  i * 2\nend\n");
    assert_projects("print(for i in range(3) do\n  i\nend)\n");
    // Multi-generator `for`: both front ends desugar it the same way.
    assert_projects("for a in xs, b in ys do\n  print(a + b)\nend\n");
    assert_projects("x = for a in xs key a.id, b in ys key b, c in zs do\n  [a, b, c]\nend\n");
    assert_projects("x = for a in xs,\n    b in f(a, 1) do a end\n");
    assert_projects("while x < 10 do\n  x += 1\nend\n");
    assert_projects("fn f()\n  return\nend\nfn g()\n  return 1\nend\n");
    assert_projects(
        "for i in xs do\n  if i then\n    break\n  else\n    continue\n  end\nend\n",
    );
    assert_projects("state count = 0\nstate slot = init()\n");
    // `var` / `set` — the mutable-cell forms. `var`-ness rides on a token
    // child of the LetStmt/StateStmt node, so the projection has to read it
    // back the same way it reads `pub`.
    assert_projects("var x = 0\nset x = 1\n");
    assert_projects("var x: int = 0\nset x += 1\n");
    assert_projects("pub var x = 0\n");
    // `config` is an ordinary name.
    assert_projects("let config = 1\nprint(config)\n");
    assert_projects("pub let margin = tunable(4)\nfn config() 1 end\n");
    assert_projects("state var hits = 0\npub state var slot = 0\n");
    assert_projects("var r = {}\nset r.a = 1\nset r.a.b[0] += 2\n");
    assert_projects("enum Shape\n  Circle(r),\n  Point,\n  Rect(w, h),\nend\n");
}

/// Enum variants with constant data, and qualified variant patterns.
/// Payload fields and `key: expr` data share one parenthesized list, so
/// the projection has to tell a bare name from a data entry; a variant
/// pattern is a dotted path whose identifiers are direct tokens while a
/// field pattern's sit in child nodes.
#[test]
fn projects_enum_data_and_qualified_variant_patterns() {
    assert_projects("enum Color\n  red,\n  green,\n  custom(r, g, b),\nend\n");
    assert_projects(
        "enum Kind\n  parkway(shape: \"route\", use: Use.road),\n  park(shape: \"area\", use: Use.green),\nend\n",
    );
    assert_projects(
        "enum Op\n  fight(place, won, tone: \"bad\"),\n  gift(amount, tone: \"good\"),\nend\n",
    );
    // Data before payload, a multi-line list, an empty list, `pub`.
    assert_projects("pub enum E\n  a(k: [1,\n    2], p),\n  b(),\n  c(\n    k: f(1, 2),\n  ),\nend\n");
    assert_projects(
        "match k\n  when Kind.park -> 1\n  when Op.fight(place, won) -> 2\n  when mod.Kind.park -> 3\n  when mod.Op.gift(Kind.park) -> 4\n  when [Kind.park, x] -> 5\n  when {k: Kind.park} -> 6\n  when park -> 7\nend\n",
    );
}

/// `class` declarations and the method form of `fn`. Both introduce new
/// node kinds (`ClassDecl`/`ClassField`) and, for a method, a *second*
/// identifier token under `FnDecl` — the projection has to reassemble the
/// qualified name from it, not just take the first ident it finds.
#[test]
fn projects_class_and_method_declarations() {
    assert_projects("class Point\n  x: int,\n  y: int,\nend\n");
    assert_projects("class Bag\n  a,\n  b: int,\nend\n"); // un-annotated field
    assert_projects("class P\n  x: int, y: int\nend\n"); // comma-separated
    assert_projects("class Unit\nend\n"); // no fields
    assert_projects("fn Rect.center_x(r: Rect)\n  r.x\nend\n");
    assert_projects("fn Rect.inset(r: Rect, n: int) -> Rect\n  r\nend\n");
    // `class` as an ordinary identifier still projects as an expression.
    assert_projects("let class = 5\n");
}

#[test]
fn projects_type_annotations() {
    // The differential (direct parser AST vs CST projection) must agree on
    // annotated code, not just the un-annotated corpus.
    assert_projects("let x: int = 5\n");
    assert_projects("let y = 5\n");
    assert_projects("let s: str = \"hi\"\n");
    assert_projects("fn f(a: int, b, c: string)\n  a\nend\n");
    assert_projects("let d = fn(n: int) -> n * 2\n");
    assert_projects("let z: banana = 3\n"); // unknown type name
    assert_projects("enum Shape\n  Circle(radius: float)\nend\n");
    // Return types (named fn only).
    assert_projects("fn area(r: float) -> float\n  r\nend\n");
    assert_projects("fn greet(n)\n  n\nend\n"); // no return type
    assert_projects("fn f() -> bool\n  true\nend\n");
    // `state` bindings take the same `: type` slot as `let`/`var`, in
    // both spellings (plain, `var` cell), and so does a `memo`.
    assert_projects("state n: int = 0\n");
    assert_projects("state var n: float = 0.0\n");
    assert_projects("memo(1) n: string = \"a\"\n");
    assert_projects("state n = 0\n"); // un-annotated
    assert_projects("state s: banana = 0\n"); // unknown type name
    assert_projects("pub state n: int = 0\n");
    // Qualified type names (docs/proposals/module-name-collisions.md, A).
    assert_projects("fn f(c: sh.Circle, k: sh.Kind?) -> sh.Kind\n  k\nend\n");
    assert_projects("let c: sh.Circle = sh.Circle(1)\n");
    assert_projects("state k: ui.Align? = nil\n");
}

#[test]
fn projects_state_type_annotations_onto_the_ast() {
    let ast =
        projected_ast("state a: int = 0\nstate var b: float = 1.0\nstate c = 2\n").unwrap();
    let tys: Vec<Option<(String, Option<Type>)>> = ast
        .iter()
        .map(|s| {
            let StmtKind::State { ref ty, .. } = s.kind else {
                panic!("expected state stmt");
            };
            ty.as_ref().map(|t| (t.name.clone(), t.resolved))
        })
        .collect();
    assert_eq!(
        tys,
        vec![
            Some(("int".to_string(), Some(Type::Int))),
            Some(("float".to_string(), Some(Type::Float))),
            None,
        ]
    );
}

#[test]
fn parses_declared_types_onto_the_ast() {
    let ast =
        projected_ast("let x: int = 5\nfn f(a: int, b, c: str)\n  a\nend\n").expect("parse");
    let StmtKind::Let { ty, .. } = &ast[0].kind else {
        panic!("expected let");
    };
    assert_eq!(*ty, Some(TypeAnn::new("int".into())));

    let StmtKind::FnDecl { params, .. } = &ast[1].kind else {
        panic!("expected fn");
    };
    assert_eq!(params[0].ty, Some(TypeAnn::new("int".into())));
    assert_eq!(params[1].ty, None); // bare param
    assert_eq!(params[2].ty, Some(TypeAnn::new("str".into()))); // `str` alias
}

#[test]
fn parses_return_types_onto_the_ast() {
    let ast = projected_ast("fn area(r: float) -> float\n  r\nend\nfn greet(n)\n  n\nend\n")
        .expect("parse");
    let StmtKind::FnDecl { ret, .. } = &ast[0].kind else {
        panic!("expected fn");
    };
    assert_eq!(*ret, Some(TypeAnn::new("float".into())));
    let StmtKind::FnDecl { ret: bare_ret, .. } = &ast[1].kind else {
        panic!("expected fn");
    };
    assert_eq!(*bare_ret, None);

    // Un-annotated stays None; an unknown name is now PRESERVED (raw name
    // kept, `resolved: None`) so the checker can warn on it.
    let untyped = projected_ast("let y = 5\nlet z: banana = 3\n").expect("parse");
    let StmtKind::Let { ty: y_ty, .. } = &untyped[0].kind else {
        panic!();
    };
    let StmtKind::Let { ty: z_ty, .. } = &untyped[1].kind else {
        panic!();
    };
    assert_eq!(*y_ty, None);
    assert_eq!(*z_ty, Some(TypeAnn::new("banana".into())));
}

#[test]
fn projects_import_forms() {
    assert_projects("import ui\n");
    assert_projects("import ui as u\n");
    assert_projects("import ui: button, clicked\n");
    // Wrapped selective lists: after the `:`, after each `,`, and with a
    // trailing comma. The projection must see the same names the parser did.
    assert_projects("import ui: button,\n           clicked, pad\n");
    assert_projects("import ui:\n  button,\n  clicked,\n");
    assert_projects("import ui: button, clicked,\n");
    // A plain `import m` is not continued by the next line.
    assert_projects("import ui\nprint(1)\n");
}

#[test]
fn projects_quoted_import_paths() {
    assert_projects("import \"./my-lib\" as lib\n");
    assert_projects("import \"ui-kit/menu\"\n");
    assert_projects("import \"../shared-utils/rng\": seed, roll\n");
    assert_projects("pub import \"my-kit\": a,\n  b\n");
    let ast = projected_ast("import \"ui-kit/menu-bar\" as bar\n").expect("parse");
    let StmtKind::Import(decl) = &ast[0].kind else {
        panic!("expected import");
    };
    assert_eq!(decl.module, "ui-kit/menu-bar");
    assert_eq!(decl.alias.as_deref(), Some("bar"));
    // A quoted path whose segments are all names is the bare path.
    let ast = projected_ast("import \"./ui/hud\"\n").expect("parse");
    let StmtKind::Import(decl) = &ast[0].kind else {
        panic!("expected import");
    };
    assert_eq!(decl.module, "./ui/hud");
    assert_eq!(decl.alias.as_deref(), Some("hud"));
}

#[test]
fn projects_wrapped_import_names() {
    let ast =
        projected_ast("import ui: mix, over,\n           pad, draw_text,\n").expect("parse");
    let StmtKind::Import(decl) = &ast[0].kind else {
        panic!("expected import");
    };
    assert_eq!(decl.module, "ui");
    assert_eq!(decl.alias, None);
    assert_eq!(
        decl.names.as_deref(),
        Some(
            ["mix", "over", "pad", "draw_text"]
                .map(String::from)
                .as_slice()
        )
    );

    // A wrapped import is still one statement, and the CST round-trips it
    // byte-for-byte (the newlines it swallowed live inside the node).
    let src = "import ui: mix, over,\n           pad, draw_text,\n";
    assert_eq!(parse_cst(src).expect("parse_cst").text(), src);
    assert_eq!(ast.len(), 1);

    // `import m` with no `:` still ends at its newline: the next line is a
    // statement of its own, not a continuation.
    let plain = projected_ast("import ui\nprint(1)\n").expect("parse");
    assert_eq!(plain.len(), 2);
    let StmtKind::Import(decl) = &plain[0].kind else {
        panic!("expected import");
    };
    assert_eq!(decl.names, None);
    assert!(matches!(plain[1].kind, StmtKind::Expr(_)));
}

#[test]
fn projects_nested_module_paths() {
    assert_projects("import bloom/menu\n");
    assert_projects("import a/b/c as abc\n");
    assert_projects("import bloom/menu: open,\n  close,\n");

    let ast = projected_ast("import bloom/menu\n").expect("parse");
    let StmtKind::Import(decl) = &ast[0].kind else {
        panic!("expected import");
    };
    // The path is the identity; the last segment is the local binding.
    assert_eq!(decl.module, "bloom/menu");
    assert_eq!(decl.alias.as_deref(), Some("menu"));

    let ast = projected_ast("import a/b/c as abc\n").expect("parse");
    let StmtKind::Import(decl) = &ast[0].kind else {
        panic!("expected import");
    };
    assert_eq!(decl.module, "a/b/c");
    assert_eq!(decl.alias.as_deref(), Some("abc"));

    // Round-trips byte-for-byte, slashes included.
    let src = "import bloom/menu: open,\n  close,\n";
    assert_eq!(parse_cst(src).expect("parse_cst").text(), src);
}

#[test]
fn projects_re_export_forms() {
    assert_projects("pub import bloom/button: *\n");
    assert_projects("pub import impl: a, b\n");
    assert_projects("pub import bloom/menu\n");
    assert_projects("import impl: *\n");

    let ast = projected_ast("pub import bloom/button: *\n").expect("parse");
    let StmtKind::Import(decl) = &ast[0].kind else {
        panic!("expected import");
    };
    assert_eq!(decl.module, "bloom/button");
    assert_eq!(decl.alias.as_deref(), Some("button"));
    assert_eq!(decl.names, None);
    assert!(decl.star);
    assert!(decl.exported);
    assert!(ast[0].exported);

    let ast = projected_ast("pub import impl: a, b\n").expect("parse");
    let StmtKind::Import(decl) = &ast[0].kind else {
        panic!("expected import");
    };
    assert!(!decl.star);
    assert!(decl.exported);
    assert_eq!(
        decl.names.as_deref(),
        Some(["a", "b"].map(String::from).as_slice())
    );

    // The `pub` and the `*` live inside the ImportStmt node, so the
    // tree still round-trips byte-for-byte.
    let src = "pub import bloom/button: *\n";
    assert_eq!(parse_cst(src).expect("parse_cst").text(), src);
}

#[test]
fn projects_expressions() {
    assert_projects("1 + 2 * 3 - 4 / 5 % 6\n");
    assert_projects("a ++ b ++ \"s\"\n");
    assert_projects("a == b != c\na < b <= c > d >= e\n");
    assert_projects("a && b || !c\n");
    assert_projects("-x - -y\n");
    assert_projects("(a + b) * c\n");
    assert_projects("f(a, b)(c)\n");
    assert_projects("f()\n");
    assert_projects("obj.field.nested[i + 1](arg)\n");
    assert_projects("[1, 2, 3]\n[1, -2, 3]\n[]\n");
    assert_projects("{ a: 1, b: f(2), ...rest }\n");
    assert_projects("nil\ntrue\nfalse\n1.5\n\"plain\"\n");
    assert_projects("let c = :ff8800\nlet d = :f80\nlet e = :f808\nlet g = :ff880080\n");
}

#[test]
fn projects_pipes() {
    assert_projects("xs |> sum\n");
    assert_projects("xs |> map(fn(x) -> x * 2) |> sum\n");
    assert_projects("a |> f |> g |> h\n");
    assert_projects("xs |>\n  sum\n");
}

#[test]
fn projects_if_and_match() {
    assert_projects("if x then\n  1\nend\n");
    assert_projects("if x then\n  1\nelse\n  2\nend\n");
    assert_projects("if a then\n  1\nelsif b then\n  2\nelsif c then\n  3\nelse\n  4\nend\n");
    assert_projects("if a then\n  1\nelsif b then\n  2\nend\n");
    assert_projects("let x = if c then\n  1\nelse\n  2\nend\n");
    assert_projects("match v\nwhen Opt.Some(x) -> x\nwhen _ -> 0\nend\n");
    assert_projects("match v\nwhen x if x > 1 -> x\nwhen _ do\n  print(1)\n  2\nend\nend\n");
    assert_projects(
        "match v\nwhen [a, b, ...rest] -> a\nwhen { x: 1, y: p } -> p\nwhen -1 -> 0\nwhen -1.5 -> 0\nwhen \"s\" -> 1\nwhen true -> 2\nwhen nil -> 3\nend\n",
    );
}

#[test]
fn projects_lambdas() {
    assert_projects("let f = fn(x) -> x * 2\n");
    assert_projects("let f = fn(x, y)\n  let z = x + y\n  z\nend\n");
    assert_projects("let f = fn() -> 1\n");
}

/// Argless lambdas emit no ParamList node, so the projection has to
/// tolerate its absence rather than demand the child.
#[test]
fn projects_argless_lambdas() {
    assert_projects("let f = fn 42 end\n");
    assert_projects("let f = fn -> 1\n");
    assert_projects("let f = fn end\n");
    assert_projects("let f = fn\n  print(\"x\")\n  1\nend\n");
    assert_projects("on_click(fn set_count(count + 1) end)\n");
}

#[test]
fn projects_string_interpolation() {
    assert_projects("print(\"hello, {name}!\")\n");
    assert_projects("print(\"{a}{b}{c}\")\n");
    assert_projects("print(\"sum = {1 + 2}\")\n");
    assert_projects("print(\"{x}\")\n");
    assert_projects("let s = \"\"\"\n  raw {braces} kept\n\"\"\"\n");
    assert_projects("let empty = \"\"\n");
}

#[test]
fn projects_jsx() {
    assert_projects("let e = <div class=\"x\">hello {name} world</div>\n");
    assert_projects("let e = <br/>\n");
    assert_projects("let e = <div a=\"1\" b={x + 1}><span>inner</span><hr/></div>\n");
}

#[test]
fn state_nested_in_an_init_projects() {
    // A state nested inside another state's init (via a lambda body) is a
    // shape both pipelines have to agree on.
    assert_projects("state outer = fn()\n  state inner = 1\n  inner\nend\nstate last = 2\n");
}

/// The definitive 3c proof: for every repo program that parses, the AST
/// projected from the CST is identical — including spans — to the AST the
/// parser builds directly.
#[test]
#[ignore = "expensive corpus sweep: run with `make expensive_lint_tests`"]
fn projected_ast_matches_parser_over_repo_corpus() {
    let files = crate::test_corpus::repo_ptl_files();
    let checked = crate::test_corpus::par_map(&files, |path| {
        let Ok(src) = std::fs::read_to_string(path) else {
            return false;
        };
        let Ok(direct) = direct_ast(&src) else {
            return false;
        };
        let projected = projected_ast(&src)
            .unwrap_or_else(|e| panic!("projection failed for {}: {e}", path.display()));
        // Compared in the compact form, which says the same as the
        // pretty one at a fraction of the cost; the pretty form is only
        // built for the failure message.
        if format!("{direct:?}") != format!("{projected:?}") {
            assert_eq!(
                format!("{direct:#?}"),
                format!("{projected:#?}"),
                "projected AST differs from parser AST for {}",
                path.display()
            );
        }
        true
    });
    let checked = checked.into_iter().filter(|c| *c).count();
    assert!(checked > 50, "expected a real corpus, checked {checked}");
}

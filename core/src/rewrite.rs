//! Source rewriting — programmatic, formatting-preserving edits to Petal source.
//!
//! Petal's AST (see [`crate::ast`]) is *lossy*: it carries source spans but not
//! comments or the original whitespace, so re-emitting a whole parsed program
//! would discard the author's formatting. The tooling here edits the
//! **lossless green tree** instead ([`crate::cst`]): it locates the tree node
//! covering the construct
//! being edited, splices in a subtree parsed from the replacement snippet —
//! keeping the old node's leading/trailing trivia (comments, indentation)
//! around it — and re-emits the tree's text. Everything outside the replaced
//! node (comments, blank lines, unrelated statements) is untouched because it
//! is still the same shared green subtrees.
//!
//! This is what an embedder needs when the program is *also* a live document
//! the user is editing: a tool can rewrite, say, a single `layout(...)` call and
//! write the result back without clobbering the rest of the file.
//!
//! [`splice`] remains as the span-based *string* fallback for replacements
//! that don't parse as a single expression. Spans store **character** offsets
//! (the lexer indexes source as `Vec<char>`), so it slices by character, not
//! byte — safe for multi-byte source.

use crate::cold_sort::ColdSort;
use std::rc::Rc;

use crate::ast::{AssignTarget, Expr, ExprKind, Stmt, StmtKind};
use crate::cst::{
    GreenChild, GreenNode, SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken, parse_cst,
    parse_source,
};
use crate::source_map::{ENTRY_FILE, SourceSpan};

/// Parse `source` into its lossless green tree plus its top-level statements,
/// preserving each node's source span. A thin wrapper over
/// [`crate::cst::parse_source`] for tools that want to inspect or rewrite
/// source rather than run it; the tree carries the comments and layout the AST
/// drops, which is what tree-splice edits operate on.
pub fn parse_ast(source: &str) -> Result<(Rc<GreenNode>, Vec<Stmt>), String> {
    parse_source(source, ENTRY_FILE)
}

/// [`parse_ast`] for a tool that repairs source written before indentation
/// delimited blocks: when the source does not parse, it is read by its
/// `end`s alone ([`crate::cst::parse_source_by_end`]), which is what its
/// author's compiler did. The flag says whether that reading was needed:
/// the source's indentation then disagrees with its `end`s, and the language
/// itself rejects it. The error, when neither reading parses, is the
/// language's own.
pub fn parse_ast_or_by_end(source: &str) -> Result<(Rc<GreenNode>, Vec<Stmt>, bool), String> {
    match parse_source(source, ENTRY_FILE) {
        Ok((tree, stmts)) => Ok((tree, stmts, false)),
        Err(e) => match crate::cst::parse_source_by_end(source) {
            Ok((tree, stmts)) => Ok((tree, stmts, true)),
            Err(_) => Err(e),
        },
    }
}

/// The AST as JSON with every source span dropped: equal for two sources
/// exactly when they are the same program written with different layout
/// (indentation, line breaks, comments, an `end` that indentation makes
/// redundant). What a rewrite that must not change the parse is gated on.
pub fn ast_shape(stmts: &[Stmt]) -> Result<serde_json::Value, String> {
    use serde_json::Value;
    fn strip(v: &mut Value) {
        match v {
            Value::Array(items) => items.iter_mut().for_each(strip),
            Value::Object(map) => {
                map.retain(|k, _| !k.ends_with("span"));
                map.values_mut().for_each(strip);
            }
            _ => {}
        }
    }
    let mut json = serde_json::to_value(stmts).map_err(|e| e.to_string())?;
    strip(&mut json);
    Ok(json)
}

/// Find a top-level call `name(...)` written as its own statement, returning the
/// source span covering the whole call expression — from the function name
/// through the closing parenthesis. Returns the first such call in source order,
/// or `None` if there is none.
///
/// Only statement-position calls are considered (the shape of declarative
/// configuration, e.g. a bare `layout(...)` line); a call nested inside another
/// expression is intentionally ignored.
pub fn find_call(stmts: &[Stmt], name: &str) -> Option<SourceSpan> {
    stmts.iter().find_map(|stmt| match &stmt.kind {
        StmtKind::Expr(expr) => call_span_if_named(expr, name),
        _ => None,
    })
}

/// Find the top-level binding of `name` — `let name = <value>` or a bare
/// `name = <value>` rebinding — returning the source span of the **value
/// expression** on its right-hand side (not the whole statement). Returns the
/// **last** such binding in source order, since that is the one whose value the
/// program ends up with; `None` if the name is never bound at top level.
///
/// Only top-level bindings are considered (the shape of a configuration file);
/// a binding inside a function body or a loop belongs to that body's scope and
/// is intentionally ignored. `state` declarations are also ignored — their value
/// is runtime state, not configuration.
pub fn find_binding(stmts: &[Stmt], name: &str) -> Option<SourceSpan> {
    stmts.iter().rev().find_map(|stmt| match &stmt.kind {
        StmtKind::Let {
            name: bound, value, ..
        } if bound == name => Some(value.span),
        StmtKind::Assign {
            target: AssignTarget::Name(bound),
            value,
        } if bound == name => Some(value.span),
        _ => None,
    })
}

pub use crate::edit_path::{ChildStep, PathSeg, parse_binding_path, parse_edit_path};

/// Find the expression at `path` inside the top-level binding of `name` (the
/// **last** one, as [`find_binding`]): each step enters a record literal by
/// field name, a list literal or a call's arguments by position, or an element
/// by attribute or child step (see [`crate::edit_path`]). Returns
/// that expression's span — the whole right-hand side for an empty path — or
/// `None` when the binding or a step doesn't exist (or the value at a step is
/// not a literal of the right shape: a path cannot see through a name, a
/// spread or a computation).
///
/// This is what lets a tool change one number inside a large config record
/// and leave the rest of the literal, comments included, exactly as written.
pub fn find_binding_path(stmts: &[Stmt], name: &str, path: &[PathSeg]) -> Option<SourceSpan> {
    let mut expr = stmts.iter().rev().find_map(|stmt| match &stmt.kind {
        // `let X = tunable(v, …)`: `X` names `v`, as it does to
        // `crate::literal_edit` and `crate::static_value::static_bindings`.
        StmtKind::Let {
            name: bound,
            value,
            ..
        } if bound == name => Some(crate::static_value::setting_value_expr(value)),
        StmtKind::Assign {
            target: AssignTarget::Name(bound),
            value,
        } if bound == name => Some(value),
        _ => None,
    })?;
    for seg in path {
        // A color literal lowers to a record of its channels, but in the
        // source it is one token: there is nothing inside it to name.
        if crate::static_value::color_literal(expr).is_some() {
            return None;
        }
        expr = match (seg, &expr.kind) {
            (PathSeg::Field(key), ExprKind::Record(fields)) => {
                fields.iter().rev().find_map(|field| {
                    crate::static_value::record_field(field).filter(|(k, _)| k == key).map(|(_, v)| v)
                })?
            }
            (PathSeg::Field(key), ExprKind::Element { props, .. }) => {
                props.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)?
            }
            (PathSeg::Index(i), ExprKind::List(items)) => items.get(*i)?,
            (PathSeg::Index(i), ExprKind::Call { args, .. }) => args.get(*i)?,
            (PathSeg::Child(step), ExprKind::Element { .. }) => {
                let children = crate::edit_path::element_children(expr);
                children[crate::edit_path::select_child(&children, step).ok()?]
            }
            (PathSeg::ChildAt(i), ExprKind::Element { .. }) => {
                *crate::edit_path::element_children(expr).get(*i)?
            }
            _ => return None,
        };
    }
    Some(expr.span)
}

/// The span of `expr` if it is a call whose callee is the bare identifier
/// `name`, else `None`.
fn call_span_if_named(expr: &Expr, name: &str) -> Option<SourceSpan> {
    if let ExprKind::Call { function, .. } = &expr.kind
        && let ExprKind::Ident(ident) = &function.kind
        && ident == name
    {
        return Some(expr.span);
    }
    None
}

/// Replace the character range covered by `span` in `source` with
/// `replacement`, returning the new source. Everything outside the span is
/// copied verbatim, so unrelated code and comments survive unchanged.
///
/// Offsets are clamped to the source length, so a stale span can never panic
/// (it degrades to appending at the end).
pub fn splice(source: &str, span: SourceSpan, replacement: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let start = (span.start.offset as usize).min(chars.len());
    let end = (span.end.offset as usize).clamp(start, chars.len());
    apply_splices(&chars, &[Splice { start, end, text: replacement.to_string() }])
}

/// One replacement, as a char range and the text to put there. An empty range
/// is an insertion.
#[derive(Debug, Clone)]
pub struct Splice {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// Why a set of splices can't be applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpliceError {
    /// A range runs backwards or past the end of the text.
    OutOfRange { start: usize, end: usize, len: usize },
    /// Two ranges overlap (after sorting, `second` starts before `first` ends).
    Overlap { first: (usize, usize), second: (usize, usize) },
}

impl std::fmt::Display for SpliceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SpliceError::OutOfRange { start, end, len } => {
                write!(f, "splice {start}..{end} is out of range for text of {len} chars")
            }
            SpliceError::Overlap { first, second } => write!(
                f,
                "splices {}..{} and {}..{} overlap",
                first.0, first.1, second.0, second.1
            ),
        }
    }
}

/// `chars` with every splice applied, every range a char range into the
/// *original* text. The splices may come in any order: they are sorted by
/// `(start, end)`, stably, so insertions at one offset keep their given order
/// and come before a replacement that starts there. Fails when a range is out
/// of bounds or two ranges overlap. This is the one implementation of "apply
/// char-range replacements"; the other helpers are thin callers.
pub fn try_apply_splices<'a>(
    chars: &[char],
    splices: impl IntoIterator<Item = &'a Splice>,
) -> Result<String, SpliceError> {
    let mut sorted: Vec<&Splice> = splices.into_iter().collect();
    sorted.cold_sort_by_key(|s| (s.start, s.end));
    let mut out = String::with_capacity(chars.len());
    let mut at = 0usize;
    let mut prev: Option<&Splice> = None;
    for s in sorted {
        if s.start > s.end || s.end > chars.len() {
            return Err(SpliceError::OutOfRange { start: s.start, end: s.end, len: chars.len() });
        }
        if let Some(p) = prev
            && s.start < p.end
        {
            return Err(SpliceError::Overlap { first: (p.start, p.end), second: (s.start, s.end) });
        }
        out.extend(&chars[at..s.start]);
        out.push_str(&s.text);
        at = s.end;
        prev = Some(s);
    }
    out.extend(&chars[at..]);
    Ok(out)
}

/// [`try_apply_splices`] for splices that are known to be in range and
/// disjoint, in any order. Panics otherwise: overlapping splices are a bug in
/// whatever planned them.
pub fn apply_splices(chars: &[char], splices: &[Splice]) -> String {
    try_apply_splices(chars, splices).unwrap_or_else(|e| panic!("apply_splices: {e}"))
}

/// Tree splice: replace the node of `tree` whose significant tokens cover
/// exactly `span` with `replacement`, parsed as a single expression (or
/// statement). The old node's leading/trailing trivia leaves — indentation and
/// comments at its edges — are kept around the new subtree, and everything
/// outside the node is shared with the original tree, so all other formatting
/// survives by construction.
///
/// Returns the edited tree (read the new source off it with
/// [`crate::cst::GreenNode::text`]), or `None` when the splice can't be
/// resolved to tree nodes: no node's significant range matches `span`, or
/// `replacement` doesn't parse as a single statement whose node reproduces it
/// verbatim. Callers should then fall back to the string-level [`splice`].
pub fn splice_node(
    tree: &Rc<GreenNode>,
    span: SourceSpan,
    replacement: &str,
) -> Option<Rc<GreenNode>> {
    let root = SyntaxNode::new_root(Rc::clone(tree));
    let path = find_node_path(&root, (span.start.offset, span.end.offset))?;
    let repl = replacement_node(replacement)?;
    Some(splice_at(tree, &path, repl))
}

/// The deepest node under `root` whose significant range (first .. last
/// non-trivia token) is exactly `range` — the tree node an AST span names.
pub(crate) fn find_node(root: &SyntaxNode, range: (u32, u32)) -> Option<SyntaxNode> {
    let mut node = root.clone();
    for i in find_node_path(root, range)? {
        let SyntaxElement::Node(child) = node.children().into_iter().nth(i)? else {
            return None;
        };
        node = child;
    }
    Some(node)
}

/// Path of child indices from `node` to the deepest descendant node whose
/// significant range (first .. last non-trivia token) is exactly `range` —
/// the tree node an AST span identifies, since AST spans exclude trivia.
fn find_node_path(node: &SyntaxNode, range: (u32, u32)) -> Option<Vec<usize>> {
    for (i, el) in node.children().into_iter().enumerate() {
        let SyntaxElement::Node(child) = el else {
            continue;
        };
        // The node's full extent (trivia included) must cover the range; a
        // node's extent is always a superset of its significant range.
        if child.offset() > range.0 || child.offset() + child.text_len() < range.1 {
            continue;
        }
        if let Some(mut path) = find_node_path(&child, range) {
            path.insert(0, i);
            return Some(path);
        }
        if significant_range(&child) == Some(range) {
            return Some(vec![i]);
        }
    }
    None
}

/// Char range `[start, end)` of `node`'s significant tokens, or `None` for an
/// all-trivia node.
pub(crate) fn significant_range(node: &SyntaxNode) -> Option<(u32, u32)> {
    let first = edge_significant_token(node, false)?;
    let last = edge_significant_token(node, true)?;
    Some((first.offset(), last.offset() + last.text_len()))
}

/// First (`from_end: false`) or last (`from_end: true`) non-trivia token leaf
/// in `node`'s subtree.
pub(crate) fn edge_significant_token(node: &SyntaxNode, from_end: bool) -> Option<SyntaxToken> {
    let mut children = node.children();
    if from_end {
        children.reverse();
    }
    children.into_iter().find_map(|el| match el {
        SyntaxElement::Node(n) => edge_significant_token(&n, from_end),
        SyntaxElement::Token(t) if !t.is_trivia() => Some(t),
        SyntaxElement::Token(_) => None,
    })
}

/// Parse `replacement` and return its sole statement's node — unwrapping an
/// `ExprStmt` to the expression inside, so a call replaces a call. Returns
/// `None` unless the node's text reproduces `replacement` exactly (a trailing
/// newline or comment falls outside the node and would be dropped, and a
/// multi-statement replacement has no single node), so the caller's verbatim
/// contract can never be silently violated.
fn replacement_node(replacement: &str) -> Option<Rc<GreenNode>> {
    let root = SyntaxNode::new_root(parse_cst(replacement).ok()?);
    let mut stmts = root.children().into_iter().filter_map(|el| match el {
        SyntaxElement::Node(n) => Some(n),
        SyntaxElement::Token(_) => None,
    });
    let stmt = stmts.next()?;
    if stmts.next().is_some() {
        return None;
    }
    let node = if stmt.kind() == SyntaxKind::ExprStmt {
        match &stmt.children()[..] {
            [SyntaxElement::Node(expr)] => expr.clone(),
            _ => stmt,
        }
    } else {
        stmt
    };
    (node.text() == replacement).then(|| Rc::clone(node.green()))
}

/// Rebuild the spine along `path`, replacing the node at its end with `repl`
/// plus the replaced node's own leading/trailing trivia leaves — the comments
/// and indentation sitting inside the old node's edges survive the edit.
fn splice_at(node: &Rc<GreenNode>, path: &[usize], repl: Rc<GreenNode>) -> Rc<GreenNode> {
    let (&i, rest) = path.split_first().expect("splice path is never empty");
    let GreenChild::Node(child) = &node.children()[i] else {
        unreachable!("splice path indexes a token leaf");
    };
    if !rest.is_empty() {
        return node.replace_child(i, GreenChild::Node(splice_at(child, rest, repl)));
    }
    // Old node -> [its leading trivia..., repl, its trailing trivia...],
    // spliced into the parent as siblings so the result stays structurally a
    // 1:1 node replacement (trivia leaves are transparent to projection).
    let mut spliced = Vec::new();
    collect_edge_trivia(child, false, &mut spliced);
    spliced.push(GreenChild::Node(repl));
    let at = spliced.len();
    collect_edge_trivia(child, true, &mut spliced);
    spliced[at..].reverse();
    let mut children = node.children().to_vec();
    children.splice(i..=i, spliced);
    GreenNode::with_children(node.kind(), children)
}

/// Collect the trivia leaves at one edge of `node`'s subtree: everything
/// before its first significant token (`from_end: false`) or after its last
/// (`from_end: true`), pushed in visit order — reversed source order for the
/// trailing edge, so that caller reverses its slice.
fn collect_edge_trivia(node: &GreenNode, from_end: bool, out: &mut Vec<GreenChild>) -> bool {
    let mut children: Vec<&GreenChild> = node.children().iter().collect();
    if from_end {
        children.reverse();
    }
    for child in children {
        match child {
            GreenChild::Token(t) if t.is_trivia() => out.push(child.clone()),
            GreenChild::Token(_) => return true,
            GreenChild::Node(n) => {
                if collect_edge_trivia(n, from_end, out) {
                    return true;
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sp(start: usize, end: usize, text: &str) -> Splice {
        Splice { start, end, text: text.to_string() }
    }

    #[test]
    fn splices_apply_in_any_order() {
        let chars: Vec<char> = "0123456789".chars().collect();
        let fwd = [sp(1, 2, "a"), sp(5, 5, "X"), sp(5, 8, "B")];
        let rev = [sp(5, 8, "B"), sp(5, 5, "X"), sp(1, 2, "a")];
        assert_eq!(try_apply_splices(&chars, &fwd).unwrap(), "0a234XB89");
        assert_eq!(try_apply_splices(&chars, &rev).unwrap(), "0a234XB89");
        // Insertions at one offset keep their given order.
        assert_eq!(apply_splices(&chars, &[sp(3, 3, "p"), sp(3, 3, "q")]), "012pq3456789");
    }

    #[test]
    fn overlapping_or_out_of_range_splices_fail() {
        let chars: Vec<char> = "0123456789".chars().collect();
        assert!(matches!(
            try_apply_splices(&chars, &[sp(2, 6, "a"), sp(4, 8, "b")]),
            Err(SpliceError::Overlap { .. })
        ));
        assert!(matches!(
            try_apply_splices(&chars, &[sp(8, 11, "a")]),
            Err(SpliceError::OutOfRange { .. })
        ));
    }

    #[test]
    fn finds_top_level_call_span() {
        let src = "x = 1\nlayout(editor())\n";
        let (_, stmts) = parse_ast(src).unwrap();
        let span = find_call(&stmts, "layout").expect("layout call found");
        // The span should cover exactly `layout(editor())`.
        let chars: Vec<char> = src.chars().collect();
        let text: String = chars[span.start.offset as usize..span.end.offset as usize]
            .iter()
            .collect();
        assert_eq!(text, "layout(editor())");
    }

    #[test]
    fn splice_preserves_surrounding_code_and_comments() {
        let src = "// a comment\nx = 1\nlayout(editor())\n// trailing\n";
        let (_, stmts) = parse_ast(src).unwrap();
        let span = find_call(&stmts, "layout").unwrap();
        let out = splice(src, span, "layout(editor(\"new.rs\"))");
        assert_eq!(
            out,
            "// a comment\nx = 1\nlayout(editor(\"new.rs\"))\n// trailing\n"
        );
    }

    #[test]
    fn multiline_call_span_is_replaced_whole() {
        let src = "layout(\n    column([\n        editor(),\n    ])\n)\nx = 2\n";
        let (_, stmts) = parse_ast(src).unwrap();
        let span = find_call(&stmts, "layout").unwrap();
        let out = splice(src, span, "layout(editor())");
        assert_eq!(out, "layout(editor())\nx = 2\n");
    }

    /// The source text `span` covers, for asserting on found spans.
    fn text_at(src: &str, span: SourceSpan) -> String {
        let chars: Vec<char> = src.chars().collect();
        chars[span.start.offset as usize..span.end.offset as usize]
            .iter()
            .collect()
    }

    #[test]
    fn finds_let_binding_value_span() {
        let src = "// config\nlet size = 14 // points\n";
        let (_, stmts) = parse_ast(src).unwrap();
        let span = find_binding(&stmts, "size").expect("size bound");
        // The span covers the value only, not the `let size = ` prefix.
        assert_eq!(text_at(src, span), "14");
    }

    #[test]
    fn parses_binding_paths() {
        assert_eq!(parse_binding_path("size"), Some(("size".into(), vec![])));
        assert_eq!(
            parse_binding_path("POST.effects[2].amount"),
            Some((
                "POST".into(),
                vec![
                    PathSeg::Field("effects".into()),
                    PathSeg::Index(2),
                    PathSeg::Field("amount".into()),
                ]
            ))
        );
        assert_eq!(parse_binding_path(""), None);
        assert_eq!(parse_binding_path("a..b"), None);
        assert_eq!(parse_binding_path("a[x]"), None);
        assert_eq!(parse_binding_path("a b"), None);
    }

    #[test]
    fn finds_a_value_inside_a_binding_by_path() {
        let src = "pub let POST = tunable({\n  exposure: 1.45,  // the night look\n  tint: :ff2e88,\n  effects: [{effect: \"grain\", amount: 0.3}, {effect: \"crt\"}],\n})\nlet DIR = vec3(0.35, -1.0, 0.55)\n";
        let (_, stmts) = parse_ast(src).unwrap();
        let at = |path: &str| {
            let (name, segs) = parse_binding_path(path).unwrap();
            find_binding_path(&stmts, &name, &segs).map(|span| text_at(src, span))
        };
        assert_eq!(at("POST.exposure").as_deref(), Some("1.45"));
        // A color literal is one value, whatever it lowers to.
        assert_eq!(at("POST.tint").as_deref(), Some(":ff2e88"));
        assert_eq!(at("POST.effects[0].amount").as_deref(), Some("0.3"));
        assert_eq!(at("POST.effects[1]").as_deref(), Some("{effect: \"crt\"}"));
        // A call's arguments are entered by position, like a list's elements.
        assert_eq!(at("DIR[1]").as_deref(), Some("-1.0"));
        // An empty path is the whole right-hand side.
        assert_eq!(at("DIR").as_deref(), Some("vec3(0.35, -1.0, 0.55)"));
        // A step that doesn't exist, or doesn't fit the value's shape, finds nothing.
        assert_eq!(at("POST.bloom"), None);
        assert_eq!(at("POST.effects[2]"), None);
        assert_eq!(at("POST.exposure.x"), None);
        assert_eq!(at("POST.tint.r"), None);
        assert_eq!(at("MISSING.x"), None);
    }

    #[test]
    fn a_path_splice_changes_one_value_and_keeps_the_rest() {
        let src = "let GEN = tunable({\n  half: 800.0,                // the city spans -half..half\n  lane_w: 3.4,                // one traffic lane\n})\n";
        let (tree, stmts) = parse_ast(src).unwrap();
        let span = find_binding_path(&stmts, "GEN", &[PathSeg::Field("lane_w".into())]).unwrap();
        let out = splice_node(&tree, span, "3.6").unwrap().text();
        assert_eq!(out, src.replace("3.4", "3.6"));
    }

    #[test]
    fn finds_bare_assignment_binding() {
        let src = "size = { tab_width: 4 }\n";
        let (_, stmts) = parse_ast(src).unwrap();
        let span = find_binding(&stmts, "size").unwrap();
        assert_eq!(text_at(src, span), "{ tab_width: 4 }");
    }

    #[test]
    fn finds_the_last_binding_not_the_first() {
        // The last binding is the value the program ends up with, so that is
        // the one an edit must change.
        let src = "let size = 12\nlet size = 14\nsize = 16\n";
        let (_, stmts) = parse_ast(src).unwrap();
        let span = find_binding(&stmts, "size").unwrap();
        assert_eq!(text_at(src, span), "16");
    }

    #[test]
    fn ignores_bindings_that_are_not_top_level() {
        // A binding inside a function body is that body's scope, not config.
        let src = "fn f() let size = 14 end\n";
        let (_, stmts) = parse_ast(src).unwrap();
        assert!(find_binding(&stmts, "size").is_none());
    }

    #[test]
    fn ignores_state_declarations_and_other_names() {
        let src = "state count = 0\nlet size = 14\n";
        let (_, stmts) = parse_ast(src).unwrap();
        assert!(find_binding(&stmts, "count").is_none());
        assert!(find_binding(&stmts, "missing").is_none());
    }

    #[test]
    fn binding_value_span_tree_splices() {
        // The RHS span resolves to a real tree node, so an edit to it keeps the
        // surrounding comments — the property `should_set_value` relies on.
        let src = "// config\nlet size = 12 // points\nlet other = 1\n";
        let (tree, stmts) = parse_ast(src).unwrap();
        let span = find_binding(&stmts, "size").unwrap();
        let edited = splice_node(&tree, span, "14").expect("tree splice resolved");
        assert_eq!(
            edited.text(),
            "// config\nlet size = 14 // points\nlet other = 1\n"
        );
    }

    #[test]
    fn ignores_calls_with_other_names() {
        let src = "layout(editor())\n";
        let (_, stmts) = parse_ast(src).unwrap();
        assert!(find_call(&stmts, "set_layout").is_none());
    }

    /// Tree-splice `src`'s first top-level `name(...)` call, asserting the
    /// tree path was actually taken (no silent string fallback).
    fn tree_replaced(src: &str, name: &str, replacement: &str) -> String {
        let (tree, stmts) = parse_ast(src).unwrap();
        let span = find_call(&stmts, name).expect("call found");
        let edited = splice_node(&tree, span, replacement).expect("tree splice resolved");
        edited.text()
    }

    #[test]
    fn tree_splice_keeps_inline_comment_after_replaced_call() {
        // The comment-preservation win of 3d-ii: the comment trailing the
        // replaced call is a trivia leaf outside the call node and survives.
        let out = tree_replaced(
            "layout(editor()) // chosen by user\nx = 1\n",
            "layout",
            "layout(row([editor()]))",
        );
        assert_eq!(out, "layout(row([editor()])) // chosen by user\nx = 1\n");
    }

    #[test]
    fn tree_splice_keeps_leading_trivia_inside_replaced_node() {
        // The indentation before `layout` is a trivia leaf *inside* the call's
        // node (leading trivia of its first token); the splice must keep it
        // around the new subtree rather than dropping it with the old node.
        let out = tree_replaced(
            "    x = 1\n    layout(editor()) // note\n",
            "layout",
            "layout(editor(\"a.rs\"))",
        );
        assert_eq!(out, "    x = 1\n    layout(editor(\"a.rs\")) // note\n");
    }

    #[test]
    fn tree_splice_keeps_comments_around_multiline_call() {
        let src =
            "// before\nlayout(\n    column([\n        editor(),\n    ])\n)\n// after\nx = 2\n";
        let out = tree_replaced(src, "layout", "layout(editor())");
        assert_eq!(out, "// before\nlayout(editor())\n// after\nx = 2\n");
    }

    #[test]
    fn edited_tree_reparses_and_can_be_edited_again() {
        // The edit's output is real source: parse it again and splice again.
        let once = tree_replaced("layout(a()) // c\n", "layout", "layout(b())");
        let twice = tree_replaced(&once, "layout", "layout(c())");
        assert_eq!(twice, "layout(c()) // c\n");
    }

    #[test]
    fn multibyte_source_splices_by_char() {
        // A comment with multi-byte characters before the call: the char-offset
        // splice must not corrupt it.
        let src = "// café ☕ notes\nlayout(editor())\n";
        let (_, stmts) = parse_ast(src).unwrap();
        let span = find_call(&stmts, "layout").unwrap();
        let out = splice(src, span, "layout(editor(\"x\"))");
        assert_eq!(out, "// café ☕ notes\nlayout(editor(\"x\"))\n");
    }
}

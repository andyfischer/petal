//! Project the typed AST out of the lossless CST.
//!
//! [`project`] walks a structured green tree produced by
//! [`crate::cst::parse_cst`] and rebuilds the exact [`crate::ast`] values the
//! parser builds directly — same shapes, same [`SourceSpan`]s. A differential
//! test proves the two agree over the entire repo `.ptl` corpus. This
//! establishes that the CST carries everything the AST needs, which is what
//! lets a later step (3d) make `parse_cst` the sole parser and derive the AST
//! from the tree instead of building both in parallel.
//!
//! The walk mirrors `parse/` construct-for-construct, including its span
//! conventions:
//!
//! - Most constructs span "first token .. last consumed token"; in tree terms,
//!   the node's first .. last significant token leaf.
//! - Binary and postfix expressions start at their *left operand's expression
//!   span*, which excludes grouping parens the CST keeps (`(a + b).x` spans
//!   from `a`, not `(`).
//! - A pipe call `a |> f` spans from the `|>` token, matching the parser's
//!   rewrite of pipe syntax into a call.
//! - Compound assignment `x += e` desugars into `x = x + e` with the value
//!   expression spanning the whole statement.
//!
//! Line/column positions are 1-based and reset on `'\n'`, exactly like the
//! lexer's tracking, so they are recomputed here from a line index over the
//! tree's own text.

use crate::ast::*;
use crate::cst::{SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken};
use crate::lexer::Token;
use crate::line_index::LineIndex;
use crate::parse::{expr_to_assign_target, parse_color_hex, pattern_from_path};
use crate::source_map::{ENTRY_FILE, FileId, SourcePosition, SourceSpan};

/// Project the statements of a whole-file `Root` node, with spans tagged as
/// the entry file (matching a tree built by [`crate::cst::parse_cst`]).
pub fn project(root: &SyntaxNode) -> Result<Vec<Stmt>, String> {
    project_in_file(root, ENTRY_FILE)
}

/// Like [`project`], but tags every span with `file` (for trees of imported
/// modules, whose positions stay file-local).
pub fn project_in_file(root: &SyntaxNode, file: FileId) -> Result<Vec<Stmt>, String> {
    let text = root.text();
    let mut p = Projector {
        lines: LineIndex::new(&text),
        file,
        tests: 0,
    };
    child_nodes(root)
        .iter()
        .filter(|n| n.kind() != SyntaxKind::ModuleDoc)
        .map(|n| p.stmt(n))
        .collect()
}

/// The file's `@module_doc(…)`, read from the [`SyntaxKind::ModuleDoc`]
/// child of a whole-file `Root` node (docs/standard-docs/language-guide/annotations.md).
/// `None` when the file has none. Spans are tagged with `file`.
pub fn module_doc(root: &SyntaxNode, file: FileId) -> Result<Option<Doc>, String> {
    let Some(node) = child_nodes(root).into_iter().find(|n| n.kind() == SyntaxKind::ModuleDoc)
    else {
        return Ok(None);
    };
    let text = root.text();
    let mut p = Projector {
        lines: LineIndex::new(&text),
        file,
        tests: 0,
    };
    let ann = child_nodes(&node)
        .into_iter()
        .find(|n| n.kind() == SyntaxKind::Annotation)
        .ok_or("@module_doc missing its annotation")?;
    let (ann, span) = p.annotation(&ann)?;
    crate::doc_annotation::doc_from_annotation(&ann, span)
        .map(Some)
        .map_err(|(_, msg)| msg)
}

struct Projector {
    lines: LineIndex,
    file: FileId,
    /// How many test blocks have been projected: the next one's position
    /// among the file's tests, which names its function.
    tests: usize,
}

// ---- Red-tree access helpers ----

/// The child nodes of a declaration node other than its
/// [`SyntaxKind::Annotation`]s, which [`Projector::lower_annotations`] reads.
fn decl_child_nodes(node: &SyntaxNode) -> Vec<SyntaxNode> {
    child_nodes(node)
        .into_iter()
        .filter(|n| n.kind() != SyntaxKind::Annotation)
        .collect()
}

fn child_nodes(node: &SyntaxNode) -> Vec<SyntaxNode> {
    node.children()
        .into_iter()
        .filter_map(|el| match el {
            SyntaxElement::Node(n) => Some(n),
            SyntaxElement::Token(_) => None,
        })
        .collect()
}

/// Direct significant (non-trivia) token children, in source order. Includes
/// separators like `Newline`/`Comma`; callers match on token kind.
fn direct_tokens(node: &SyntaxNode) -> Vec<SyntaxToken> {
    node.children()
        .into_iter()
        .filter_map(|el| match el {
            SyntaxElement::Token(t) if !t.is_trivia() => Some(t),
            _ => None,
        })
        .collect()
}

/// Wrap `access` in [`ExprKind::OptionalAccess`] when the node it came from
/// carries a `?.` token — i.e. the link was written `a?.b` (or `a?.[i]`) rather
/// than `a.b`.
///
/// The CST is the authoritative parse artifact, so a projection that ignored the
/// token would quietly turn every `?.` back into a hard `.` the first time a
/// program was round-tripped through a modification.
fn wrap_optional(node: &SyntaxNode, access: Expr) -> Expr {
    let optional = direct_tokens(node)
        .iter()
        .any(|t| matches!(t.token(), Some(Token::QuestionDot)));
    if !optional {
        return access;
    }
    Expr {
        span: access.span,
        kind: ExprKind::OptionalAccess(Box::new(access)),
    }
}

/// First significant token leaf in the subtree (the construct's first token).
fn first_token_deep(node: &SyntaxNode) -> Option<SyntaxToken> {
    for el in node.children() {
        match el {
            SyntaxElement::Token(t) if !t.is_trivia() => return Some(t),
            SyntaxElement::Node(n) => {
                if let Some(t) = first_token_deep(&n) {
                    return Some(t);
                }
            }
            SyntaxElement::Token(_) => {}
        }
    }
    None
}

/// Last significant token leaf in the subtree (the construct's last consumed
/// token — every parser span ends here).
fn last_token_deep(node: &SyntaxNode) -> Option<SyntaxToken> {
    for el in node.children().into_iter().rev() {
        match el {
            SyntaxElement::Token(t) if !t.is_trivia() => return Some(t),
            SyntaxElement::Node(n) => {
                if let Some(t) = last_token_deep(&n) {
                    return Some(t);
                }
            }
            SyntaxElement::Token(_) => {}
        }
    }
    None
}

fn ident_value(t: &SyntaxToken) -> Option<String> {
    match t.token()? {
        Token::Ident(name) => Some(name.clone()),
        _ => None,
    }
}

/// [`ident_value`], plus the `const` keyword read as the name of the
/// annotation `const(e)` (the parser's `CONST_ANNOTATION`): an identifier
/// expression or a `native fn` name.
fn name_value(t: &SyntaxToken) -> Option<String> {
    match t.token()? {
        Token::Const => Some(crate::parse::CONST_ANNOTATION.to_string()),
        _ => ident_value(t),
    }
}

/// The name spelling of a token in *member-name* position — a record key or
/// the field of a field access. Mirrors the parser's `expect_field_name`:
/// keywords are ordinary names there (`{when: 3}`, `r.when`).
fn field_name_value(t: &SyntaxToken) -> Option<String> {
    let tok = t.token()?;
    if let Token::Ident(name) = tok {
        return Some(name.clone());
    }
    crate::lexer::keyword_text(tok).map(str::to_string)
}

/// The type-name spelling of a token in type position: a plain identifier, or
/// the two vocabulary names that lex as keywords (`nil`/`enum`). Mirrors the
/// parser's `expect_type_name`; the `:`/`->` leaders yield `None` and are
/// skipped.
fn type_name_value(t: &SyntaxToken) -> Option<String> {
    match t.token()? {
        Token::Ident(name) => Some(name.clone()),
        Token::Nil => Some("nil".to_string()),
        Token::Enum => Some("enum".to_string()),
        _ => None,
    }
}

impl Projector {
    // ---- Annotations and parameters ----
    //
    // Methods rather than free functions because a `TypeAnn` carries the span
    // of the name as written, which only the projector can reconstruct.

    /// Read the declared [`TypeAnn`] from a `TypeAnnotation` (or `ReturnType`)
    /// node — the type-name identifier it wraps, preserved raw and resolved via
    /// [`Type::from_name`], mirroring the parser (see `parse_type_annotation`). An
    /// unrecognized name is kept with `resolved: None`.
    ///
    /// A qualified name (`sh.Circle`) is the three tokens `sh`, `.`, `Circle`,
    /// joined back into one name whose span runs from the first to the last.
    fn type_from_annotation_node(&self, ann: &SyntaxNode) -> Option<TypeAnn> {
        let tokens = direct_tokens(ann);
        let at = tokens.iter().position(|t| type_name_value(t).is_some())?;
        let first = &tokens[at];
        let mut name = type_name_value(first)?;
        let mut span = self.token_span(first);
        if let (Some(dot), Some(member)) = (tokens.get(at + 1), tokens.get(at + 2))
            && matches!(dot.token(), Some(Token::Dot))
            && let Some(Token::Ident(member_name)) = member.token()
        {
            name = format!("{name}.{member_name}");
            span.end = self.token_span(member).end;
        }
        Some(TypeAnn::at(name, span))
    }

    /// Project the parameters of a `ParamList` node, pairing each parameter name
    /// with a following `TypeAnnotation` node (if any). Un-annotated params get
    /// `ty: None`.
    ///
    /// A `ParamDefault` node (`= expr`) likewise attaches its one expression
    /// child to the parameter before it.
    fn projected_params(&mut self, param_list: &SyntaxNode) -> Result<Vec<Param>, String> {
        let mut params: Vec<Param> = Vec::new();
        for el in param_list.children() {
            match el {
                SyntaxElement::Token(t) => {
                    if let Some(name) = ident_value(&t) {
                        params.push(Param::plain(name));
                    }
                }
                SyntaxElement::Node(n) if n.kind() == SyntaxKind::TypeAnnotation => {
                    if let Some(last) = params.last_mut() {
                        last.ty = self.type_from_annotation_node(&n);
                    }
                }
                SyntaxElement::Node(n) if n.kind() == SyntaxKind::ParamDefault => {
                    let default = self.only_expr(&n)?;
                    if let Some(last) = params.last_mut() {
                        last.default = Some(default);
                    }
                }
                SyntaxElement::Node(_) => {}
            }
        }
        Ok(params)
    }

    // ---- Span reconstruction ----

    fn pos_at(&self, offset: u32) -> SourcePosition {
        self.lines.position(offset)
    }

    fn span_between(&self, start_offset: u32, end_offset: u32) -> SourceSpan {
        SourceSpan {
            start: self.pos_at(start_offset),
            end: self.pos_at(end_offset),
            file: self.file,
        }
    }

    fn token_span(&self, t: &SyntaxToken) -> SourceSpan {
        self.span_between(t.offset(), t.offset() + t.text_len())
    }

    /// The parser's `span_from(first token of the construct)`: first .. last
    /// significant token leaf of the node.
    fn node_span(&self, node: &SyntaxNode) -> Result<SourceSpan, String> {
        let first = first_token_deep(node)
            .ok_or_else(|| format!("CST {:?} node has no tokens", node.kind()))?;
        let last = last_token_deep(node).expect("node with a first token has a last");
        Ok(self.span_between(first.offset(), last.offset() + last.text_len()))
    }

    /// End position of the node's last significant token — where the parser's
    /// `prev_span().end` pointed when it built the construct.
    fn end_of(&self, node: &SyntaxNode) -> Result<SourcePosition, String> {
        let last = last_token_deep(node)
            .ok_or_else(|| format!("CST {:?} node has no tokens", node.kind()))?;
        Ok(self.pos_at(last.offset() + last.text_len()))
    }

    // ---- Statements ----

    fn stmt(&mut self, node: &SyntaxNode) -> Result<Stmt, String> {
        let span = self.node_span(node)?;
        let mut test = None;
        let kind = match node.kind() {
            SyntaxKind::TestDecl => {
                // `test "title" do … end`: the title is the node's one direct
                // string token, and the function is named by position.
                let title = direct_tokens(node)
                    .iter()
                    .find_map(|t| match t.token() {
                        Some(Token::String(s)) => Some(s.clone()),
                        _ => None,
                    })
                    .ok_or("test block missing its name")?;
                let body = self.block(node)?;
                let name = crate::ast::test_fn_name(self.tests);
                self.tests += 1;
                test = Some(title);
                StmtKind::FnDecl {
                    name,
                    class: None,
                    params: Vec::new(),
                    ret: None,
                    body,
                }
            }
            SyntaxKind::LetStmt => {
                // The one direct ident token is the bound name.
                let name = direct_tokens(node)
                    .iter()
                    .find_map(ident_value)
                    .ok_or_else(|| format!("{:?} missing an identifier token", node.kind()))?;
                let ty = decl_child_nodes(node)
                    .iter()
                    .find(|n| n.kind() == SyntaxKind::TypeAnnotation)
                    .and_then(|n| self.type_from_annotation_node(n));
                // The value is the sole child node that isn't the type annotation.
                let value_node = decl_child_nodes(node)
                    .into_iter()
                    .find(|n| n.kind() != SyntaxKind::TypeAnnotation)
                    .ok_or("let binding missing its value expression")?;
                let value = self.expr(&value_node)?;
                // `var x = …` keeps its keyword as a direct token child, the
                // same way `pub` does, so the flag survives the round trip.
                let is_var = direct_tokens(node)
                    .iter()
                    .any(|t| matches!(t.token(), Some(Token::Var)));
                // `const X = …` likewise.
                let is_const = direct_tokens(node)
                    .iter()
                    .any(|t| matches!(t.token(), Some(Token::Const)));
                StmtKind::Let {
                    name,
                    ty,
                    value,
                    is_var,
                    is_const,
                }
            }
            SyntaxKind::AssignStmt => return self.assign_stmt(node, span, false),
            SyntaxKind::SetStmt => return self.assign_stmt(node, span, true),
            SyntaxKind::ExprStmt => StmtKind::Expr(self.only_expr(node)?),
            SyntaxKind::FnDecl => {
                // A method declaration writes two direct identifier tokens
                // around a `.` (`fn Rect.center_x`); a plain function writes
                // one. The AST stores the qualified name either way.
                let idents: Vec<String> =
                    direct_tokens(node).iter().filter_map(ident_value).collect();
                let (class, name) = match idents.as_slice() {
                    [only] => (None, only.clone()),
                    [class, method, ..] => (
                        Some(class.clone()),
                        crate::classes::qualified_method_name(class, method),
                    ),
                    [] => return Err("fn declaration missing its name".to_string()),
                };
                let params = self.param_list(node)?;
                let ret = child_nodes(node)
                    .iter()
                    .find(|n| n.kind() == SyntaxKind::ReturnType)
                    .and_then(|n| self.type_from_annotation_node(n));
                let body = self.block(node)?;
                StmtKind::FnDecl {
                    name,
                    class,
                    params,
                    ret,
                    body,
                }
            }
            SyntaxKind::NativeFnDecl => {
                // Direct identifier tokens: the contextual `native`, then the
                // name (two around a `.` for a method).
                let idents: Vec<String> = direct_tokens(node)
                    .iter()
                    .filter_map(name_value)
                    .skip(1)
                    .collect();
                let (class, name) = match idents.as_slice() {
                    [only] => (None, only.clone()),
                    [class, method, ..] => (
                        Some(class.clone()),
                        crate::classes::qualified_method_name(class, method),
                    ),
                    [] => return Err("native fn declaration missing its name".to_string()),
                };
                let list = child_nodes(node)
                    .into_iter()
                    .find(|n| n.kind() == SyntaxKind::ParamList)
                    .ok_or("native fn declaration missing its ParamList child")?;
                // A parameter name is a member name (a keyword works: `end`),
                // and a trailing `?` on it marks the parameter optional.
                let mut params: Vec<Param> = Vec::new();
                let mut rest = None;
                for el in list.children() {
                    match el {
                        SyntaxElement::Token(t) => {
                            if let Some(written) = field_name_value(&t) {
                                let mut param = Param::plain(written);
                                if let Some(base) = param.name.strip_suffix('?')
                                    && !base.is_empty()
                                {
                                    param.name = base.to_string();
                                    param.optional = true;
                                }
                                params.push(param);
                            }
                        }
                        SyntaxElement::Node(n) if n.kind() == SyntaxKind::TypeAnnotation => {
                            if let Some(last) = params.last_mut() {
                                last.ty = self.type_from_annotation_node(&n);
                            }
                        }
                        SyntaxElement::Node(n) if n.kind() == SyntaxKind::RestParam => {
                            rest = direct_tokens(&n).iter().find_map(ident_value);
                        }
                        SyntaxElement::Node(_) => {}
                    }
                }
                let ret = child_nodes(node)
                    .iter()
                    .find(|n| n.kind() == SyntaxKind::ReturnType)
                    .and_then(|n| self.type_from_annotation_node(n));
                let host = child_nodes(node)
                    .iter()
                    .find(|n| n.kind() == SyntaxKind::NativeBinding)
                    .and_then(|n| {
                        direct_tokens(n).iter().find_map(|t| match t.token() {
                            Some(Token::String(s)) => Some(s.clone()),
                            _ => None,
                        })
                    });
                StmtKind::NativeFn(crate::ast::NativeFnDecl {
                    name,
                    class,
                    params,
                    rest,
                    ret,
                    host,
                })
            }
            SyntaxKind::EnumDecl => self.enum_decl(node)?,
            SyntaxKind::ClassDecl => {
                // `class` is contextual, so it is an `Ident` token like the
                // class's own name — the declared name is the *second* one.
                let name = direct_tokens(node)
                    .iter()
                    .filter_map(ident_value)
                    .nth(1)
                    .ok_or("class declaration missing its name")?;
                let fields = child_nodes(node)
                    .iter()
                    .filter(|n| n.kind() == SyntaxKind::ClassField)
                    .map(|f| {
                        let fname = self.only_ident(f)?;
                        let ty = child_nodes(f)
                            .iter()
                            .find(|n| n.kind() == SyntaxKind::TypeAnnotation)
                            .and_then(|n| self.type_from_annotation_node(n));
                        Ok(ClassFieldDecl {
                            name: fname,
                            ty,
                            span: self.node_span(f)?,
                        })
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                StmtKind::ClassDecl { name, fields }
            }
            SyntaxKind::ForStmt => {
                let (var, iter, key, body, flatten) = self.for_parts(node)?;
                StmtKind::For { var, iter, key, body, flatten }
            }
            SyntaxKind::WhileStmt => {
                let nodes = child_nodes(node);
                let condition =
                    self.expr(nodes.first().ok_or("while statement missing condition")?)?;
                let body = self.block(node)?;
                StmtKind::While { condition, body }
            }
            SyntaxKind::ReturnStmt => {
                let nodes = child_nodes(node);
                StmtKind::Return(match nodes.first() {
                    Some(value) => Some(self.expr(value)?),
                    None => None,
                })
            }
            SyntaxKind::BreakStmt => StmtKind::Break,
            SyntaxKind::ContinueStmt => StmtKind::Continue,
            SyntaxKind::StateStmt => {
                let name = self.only_ident(node)?;
                let ty = decl_child_nodes(node)
                    .iter()
                    .find(|n| n.kind() == SyntaxKind::TypeAnnotation)
                    .and_then(|n| self.type_from_annotation_node(n));
                // The annotation is not an expression node; what remains is the
                // init.
                let nodes: Vec<SyntaxNode> = decl_child_nodes(node)
                    .into_iter()
                    .filter(|n| n.kind() != SyntaxKind::TypeAnnotation)
                    .collect();
                let [init_node] = nodes.as_slice() else {
                    return Err(format!("state statement with {} expression nodes", nodes.len()));
                };
                let init = self.expr(init_node)?;
                let is_var = direct_tokens(node)
                    .iter()
                    .any(|t| matches!(t.token(), Some(Token::Var)));
                StmtKind::State {
                    name,
                    ty,
                    init,
                    is_var,
                }
            }
            SyntaxKind::MemoStmt => {
                let name = self.only_ident(node)?;
                let ty = decl_child_nodes(node)
                    .iter()
                    .find(|n| n.kind() == SyntaxKind::TypeAnnotation)
                    .and_then(|n| self.type_from_annotation_node(n));
                // The key is required, so there are always exactly two
                // expression nodes once the annotation is set aside.
                let nodes: Vec<SyntaxNode> = decl_child_nodes(node)
                    .into_iter()
                    .filter(|n| n.kind() != SyntaxKind::TypeAnnotation)
                    .collect();
                let [key_node, init_node] = nodes.as_slice() else {
                    return Err(format!("memo statement with {} expression nodes", nodes.len()));
                };
                StmtKind::Memo {
                    name,
                    ty,
                    key: self.expr(key_node)?,
                    init: self.expr(init_node)?,
                }
            }
            SyntaxKind::ImportStmt => self.import_stmt(node)?,
            other => return Err(format!("expected a statement node, got {other:?}")),
        };
        // `@f(a) let X = v` is `let X = f(v, a)`: the parser lowers the
        // annotations onto the value, and so does the projection.
        let (kind, doc) = self.lower_annotations(node, kind)?;
        // A leading `pub` modifier (or its deprecated spelling `export`) is
        // kept as a direct token child of the decl node (fn/let/state/enum),
        // so its presence gates module exports.
        let exported = direct_tokens(node)
            .iter()
            .any(|t| matches!(t.token(), Some(Token::Pub | Token::Export)));
        Ok(Stmt {
            kind,
            span,
            exported,
            test,
            doc,
        })
    }

    /// The declaration `kind` projected from `node`, with the value
    /// annotations among the [`SyntaxKind::Annotation`] children of `node`
    /// applied to its value ([`crate::ast::apply_annotations`]), and its
    /// `@doc` read beside it. Unchanged, with no doc, when there are none.
    fn lower_annotations(
        &mut self,
        node: &SyntaxNode,
        mut kind: StmtKind,
    ) -> Result<(StmtKind, Option<Box<Doc>>), String> {
        let nodes: Vec<SyntaxNode> = child_nodes(node)
            .into_iter()
            .filter(|n| n.kind() == SyntaxKind::Annotation)
            .collect();
        if nodes.is_empty() {
            return Ok((kind, None));
        }
        let mut annotations = Vec::with_capacity(nodes.len());
        let mut doc = None;
        for ann_node in &nodes {
            let (ann, span) = self.annotation(ann_node)?;
            if ann.name == crate::ast::DOC_ANNOTATION {
                let read = crate::doc_annotation::doc_from_annotation(&ann, span)
                    .map_err(|(_, msg)| msg)?;
                doc = Some(Box::new(read));
            } else {
                annotations.push(ann);
            }
        }
        if annotations.is_empty() {
            return Ok((kind, doc));
        }
        match &mut kind {
            StmtKind::Let { value: v, .. }
            | StmtKind::State { init: v, .. }
            | StmtKind::Memo { init: v, .. } => {
                let value = std::mem::replace(
                    v,
                    Expr {
                        kind: ExprKind::Literal(crate::ast::Literal::Nil),
                        span: crate::source_map::ZERO_SPAN,
                    },
                );
                *v = crate::ast::apply_annotations(value, annotations);
            }
            _ => return Err(format!("value annotations on a {:?} node", node.kind())),
        }
        Ok((kind, doc))
    }

    /// One [`SyntaxKind::Annotation`] node, and its span from the `@` to its
    /// last token.
    fn annotation(
        &mut self,
        ann: &SyntaxNode,
    ) -> Result<(crate::ast::Annotation, SourceSpan), String> {
        let name_tok = direct_tokens(ann)
            .into_iter()
            .find(|t| matches!(t.token(), Some(Token::Ident(_) | Token::Const)))
            .ok_or("annotation missing its name")?;
        let name = match name_tok.token() {
            Some(Token::Ident(n)) => n.clone(),
            _ => crate::parse::CONST_ANNOTATION.to_string(),
        };
        let (args, arg_names) = match child_nodes(ann)
            .into_iter()
            .find(|n| n.kind() == SyntaxKind::ArgList)
        {
            Some(list) => self.arg_list(&list)?,
            None => (Vec::new(), Vec::new()),
        };
        let span = self.node_span(ann)?;
        Ok((
            crate::ast::Annotation {
                name,
                name_span: self.token_span(&name_tok),
                args,
                arg_names,
            },
            span,
        ))
    }

    /// Project an `AssignStmt` or a `SetStmt` — structurally identical, and
    /// differing only in which `StmtKind` they produce.
    fn assign_stmt(
        &mut self,
        node: &SyntaxNode,
        span: SourceSpan,
        is_set: bool,
    ) -> Result<Stmt, String> {
        let nodes = child_nodes(node);
        let [target_node, value_node] = nodes.as_slice() else {
            return Err(format!("assignment with {} expression nodes", nodes.len()));
        };
        let target_expr = self.expr(target_node)?;
        let rhs = self.expr(value_node)?;
        let compound_op = direct_tokens(node).iter().find_map(|t| match t.token() {
            Some(Token::PlusAssign) => Some(BinOp::Add),
            Some(Token::MinusAssign) => Some(BinOp::Sub),
            Some(Token::StarAssign) => Some(BinOp::Mul),
            Some(Token::SlashAssign) => Some(BinOp::Div),
            Some(Token::PercentAssign) => Some(BinOp::Mod),
            Some(Token::ConcatAssign) => Some(BinOp::Concat),
            Some(Token::CoalesceAssign) => Some(BinOp::Coalesce),
            _ => None,
        });
        let (target, value) = match compound_op {
            // `target op= rhs` desugars to `target = target op rhs`, the
            // desugared value spanning the whole statement.
            Some(op) => {
                // A compound `set` reads a cell, so the read half is spelled
                // `get` — see `parse::cell_get_at_root`. A compound `=` reads
                // an ordinary binding and stays bare.
                let left = if is_set {
                    crate::parse::cell_get_at_root(target_expr.clone())
                } else {
                    target_expr.clone()
                };
                (
                    expr_to_assign_target(target_expr)?,
                    Expr {
                        kind: ExprKind::BinaryOp {
                            op,
                            left: Box::new(left),
                            right: Box::new(rhs),
                        },
                        span,
                    },
                )
            }
            None => (expr_to_assign_target(target_expr)?, rhs),
        };
        Ok(Stmt {
            kind: if is_set {
                StmtKind::Set { target, value }
            } else {
                StmtKind::Assign { target, value }
            },
            span,
            exported: false,
            test: None,
            doc: None,
        })
    }

    fn enum_decl(&mut self, node: &SyntaxNode) -> Result<StmtKind, String> {
        // The enum's name is the one direct identifier; each variant is its
        // own node.
        let name = self.only_ident(node)?;
        let mut variants: Vec<EnumVariant> = Vec::new();
        for n in decl_child_nodes(node) {
            if n.kind() != SyntaxKind::EnumVariant {
                return Err(format!(
                    "unexpected {:?} node in enum declaration",
                    n.kind()
                ));
            }
            let mut fields = Vec::new();
            let mut data = Vec::new();
            if let Some(list) = child_nodes(&n)
                .into_iter()
                .find(|c| c.kind() == SyntaxKind::ParamList)
            {
                for el in list.children() {
                    match el {
                        SyntaxElement::Token(t) => fields.extend(ident_value(&t)),
                        SyntaxElement::Node(d) if d.kind() == SyntaxKind::EnumData => {
                            data.push(EnumData {
                                key: self.only_ident(&d)?,
                                value: self.only_expr(&d)?,
                            });
                        }
                        SyntaxElement::Node(d) => {
                            return Err(format!(
                                "unexpected {:?} node in enum variant",
                                d.kind()
                            ));
                        }
                    }
                }
            }
            variants.push(EnumVariant {
                name: self.only_ident(&n)?,
                fields,
                data,
                span: self.node_span(&n)?,
            });
        }
        Ok(StmtKind::EnumDecl { name, variants })
    }

    /// `import m` / `import m as u` / `import m: a, b`. A selective list may
    /// wrap across lines and may end with a trailing comma, so the separators
    /// the parser kept inside the node — `,` and `Newline` — are skipped here
    /// and only the identifier leaves are read.
    fn import_stmt(&mut self, node: &SyntaxNode) -> Result<StmtKind, String> {
        let tokens = direct_tokens(node);
        // The module path comes first: a quoted string, or an identifier
        // then any number of `/ identifier` pairs. Everything after it is the `as` alias or the
        // selective list — for which only the identifier leaves matter, so the
        // newlines a wrapped list swallowed need no handling here.
        // `pub import …`: the `pub` token is a direct child of this node,
        // ahead of `import`, exactly as it is for a `let`.
        let exported = tokens
            .iter()
            .any(|t| matches!(t.token(), Some(Token::Pub | Token::Export)));
        let mut i = tokens
            .iter()
            .position(|t| ident_value(t).is_some() || matches!(t.token(), Some(Token::String(_))))
            .ok_or("import missing module name")?;
        let mut module = String::new();
        if let Some(Token::String(path)) = tokens[i].token() {
            // A quoted path (`import "./my-lib"`) is the whole path.
            module.push_str(path);
        } else {
            // A relative prefix (`./`, `../../`) sits between `import` and
            // the first identifier.
            for t in &tokens[..i] {
                match t.token() {
                    Some(Token::Dot) => module.push_str("./"),
                    Some(Token::DotDot) => module.push_str("../"),
                    _ => {}
                }
            }
            module.push_str(&ident_value(&tokens[i]).expect("just matched an identifier"));
        }
        while matches!(
            tokens.get(i + 1).and_then(|t| t.token()),
            Some(Token::Slash)
        ) {
            let segment = tokens
                .get(i + 2)
                .and_then(ident_value)
                .ok_or("import path missing a segment after '/'")?;
            module.push('/');
            module.push_str(&segment);
            i += 2;
        }
        let rest = &tokens[i + 1..];

        let mut alias = None;
        let mut names = None;
        let has_colon = rest.iter().any(|t| matches!(t.token(), Some(Token::Colon)));
        // `: *` — the removed spelling of a plain import (see `ImportDecl::star`).
        let star = rest.iter().any(|t| matches!(t.token(), Some(Token::Star)));
        let mut idents = rest.iter().filter_map(ident_value);
        if star {
            // nothing to collect: the star stands for every export.
        } else if has_colon {
            names = Some(idents.collect());
        } else if let Some(kw) = idents.next() {
            debug_assert_eq!(kw, "as", "only `as` can follow the module path");
            alias = Some(idents.next().ok_or("import `as` missing alias")?);
        }
        // Mirror the parser's default: a nested path binds its last segment.
        if alias.is_none() && module.contains('/') {
            alias = Some(crate::ast::module_local_name(&module).to_string());
        }
        Ok(StmtKind::Import(ImportDecl {
            module,
            alias,
            names,
            star,
            exported,
        }))
    }

    /// The statements of the node's `Block` child (fn/for/while bodies, etc.).
    fn block(&mut self, parent: &SyntaxNode) -> Result<Vec<Stmt>, String> {
        let block = child_nodes(parent)
            .into_iter()
            .find(|n| n.kind() == SyntaxKind::Block)
            .ok_or_else(|| format!("{:?} missing its Block child", parent.kind()))?;
        self.block_stmts(&block)
    }

    /// The key expression of a `for … key k do` header, if it has one.
    /// A `ForStmt`/`ForExpr` node's outermost loop: the first generator's
    /// parts are direct children, each later one a `ForGenerator` node, and
    /// [`crate::ast::desugar_multi_for`] nests them as the parser does.
    fn for_parts(&mut self, node: &SyntaxNode) -> Result<crate::ast::DesugaredFor, String> {
        let mut gens = vec![self.for_generator(node)?];
        for g in child_nodes(node).iter().filter(|n| n.kind() == SyntaxKind::ForGenerator) {
            gens.push(self.for_generator(g)?);
        }
        let body = self.block(node)?;
        let end = self.end_of(node)?;
        crate::ast::desugar_multi_for(gens, body, end, self.file)
    }

    /// One generator: the first direct identifier, the first child node (the
    /// iterable) and a direct `ForKey`. Serves the `for` node itself (its first
    /// generator) and a `ForGenerator` node alike.
    fn for_generator(&mut self, node: &SyntaxNode) -> Result<crate::ast::ForGenerator, String> {
        let ident = direct_tokens(node)
            .into_iter()
            .find(|t| ident_value(t).is_some())
            .ok_or_else(|| format!("{:?} missing an identifier token", node.kind()))?;
        let var = ident_value(&ident).expect("found above");
        let start = self.pos_at(ident.offset());
        let nodes = child_nodes(node);
        let iter = self.expr(nodes.first().ok_or("for loop missing its iterable")?)?;
        let key = self.for_key(node)?;
        Ok(crate::ast::ForGenerator { var, iter, key, start })
    }

    fn for_key(&mut self, node: &SyntaxNode) -> Result<Option<Box<Expr>>, String> {
        let Some(clause) = child_nodes(node).into_iter().find(|n| n.kind() == SyntaxKind::ForKey) else {
            return Ok(None);
        };
        let nodes = child_nodes(&clause);
        let k = self.expr(nodes.first().ok_or("for key clause missing its expression")?)?;
        Ok(Some(Box::new(k)))
    }

    fn block_stmts(&mut self, block: &SyntaxNode) -> Result<Vec<Stmt>, String> {
        child_nodes(block).iter().map(|n| self.stmt(n)).collect()
    }

    fn param_list(&mut self, parent: &SyntaxNode) -> Result<Vec<Param>, String> {
        let params = child_nodes(parent)
            .into_iter()
            .find(|n| n.kind() == SyntaxKind::ParamList)
            .ok_or_else(|| format!("{:?} missing its ParamList child", parent.kind()))?;
        self.projected_params(&params)
    }

    /// The first direct identifier token — the declared name of a let / fn /
    /// state / for construct (identifiers inside sub-expressions are nested in
    /// their own nodes, never direct children).
    fn only_ident(&self, node: &SyntaxNode) -> Result<String, String> {
        direct_tokens(node)
            .iter()
            .find_map(ident_value)
            .ok_or_else(|| format!("{:?} missing an identifier token", node.kind()))
    }

    /// The first direct token usable as a member name — a record key or the
    /// field of a field access, where keywords are ordinary names.
    fn only_field_name(&self, node: &SyntaxNode) -> Result<String, String> {
        direct_tokens(node)
            .iter()
            .find_map(field_name_value)
            .ok_or_else(|| format!("{:?} missing an identifier token", node.kind()))
    }

    /// The node's single expression child.
    fn only_expr(&mut self, node: &SyntaxNode) -> Result<Expr, String> {
        let nodes = child_nodes(node);
        let [expr] = nodes.as_slice() else {
            return Err(format!(
                "{:?} expected exactly one expression node, got {}",
                node.kind(),
                nodes.len()
            ));
        };
        self.expr(expr)
    }

    // ---- Expressions ----

    fn expr(&mut self, node: &SyntaxNode) -> Result<Expr, String> {
        match node.kind() {
            // The AST drops grouping parens; the projected expression is the
            // inner one, spans and all.
            SyntaxKind::ParenExpr => self.only_expr(node),
            SyntaxKind::LiteralExpr => self.literal_expr(node),
            SyntaxKind::IdentExpr => Ok(Expr {
                kind: ExprKind::Ident(
                    direct_tokens(node)
                        .iter()
                        .find_map(name_value)
                        .ok_or("IdentExpr missing an identifier token")?,
                ),
                span: self.node_span(node)?,
            }),
            SyntaxKind::GetExpr => Ok(Expr {
                kind: ExprKind::CellGet(self.only_ident(node)?),
                span: self.node_span(node)?,
            }),
            SyntaxKind::UnaryExpr => {
                let op = direct_tokens(node)
                    .iter()
                    .find_map(|t| match t.token() {
                        Some(Token::Minus) => Some(UnaryOp::Neg),
                        Some(Token::Bang) => Some(UnaryOp::Not),
                        _ => None,
                    })
                    .ok_or("unary expression missing its operator")?;
                let operand = self.only_expr(node)?;
                Ok(Expr {
                    kind: ExprKind::UnaryOp {
                        op,
                        operand: Box::new(operand),
                    },
                    span: self.node_span(node)?,
                })
            }
            SyntaxKind::BinaryExpr => self.binary_expr(node),
            SyntaxKind::CallExpr => self.call_expr(node),
            SyntaxKind::FieldAccessExpr => {
                let object = self.field_access_object(node)?;
                let field = self.only_field_name(node)?;
                let span = SourceSpan {
                    start: object.span.start,
                    end: self.end_of(node)?,
                    file: object.span.file,
                };
                Ok(wrap_optional(
                    node,
                    Expr {
                        kind: ExprKind::FieldAccess {
                            object: Box::new(object),
                            field,
                        },
                        span,
                    },
                ))
            }
            SyntaxKind::IndexAccessExpr => {
                let nodes = child_nodes(node);
                let [object_node, index_node] = nodes.as_slice() else {
                    return Err(format!(
                        "index access with {} expression nodes",
                        nodes.len()
                    ));
                };
                let object = self.expr(object_node)?;
                let index = self.expr(index_node)?;
                let span = SourceSpan {
                    start: object.span.start,
                    end: self.end_of(node)?,
                    file: object.span.file,
                };
                Ok(wrap_optional(
                    node,
                    Expr {
                        kind: ExprKind::IndexAccess {
                            object: Box::new(object),
                            index: Box::new(index),
                        },
                        span,
                    },
                ))
            }
            SyntaxKind::ListExpr => {
                let elements = child_nodes(node)
                    .iter()
                    .map(|n| self.expr(n))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Expr {
                    kind: ExprKind::List(elements),
                    span: self.node_span(node)?,
                })
            }
            SyntaxKind::RecordExpr => {
                let fields = child_nodes(node)
                    .iter()
                    .map(|n| self.record_field(n))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Expr {
                    kind: ExprKind::Record(fields),
                    span: self.node_span(node)?,
                })
            }
            SyntaxKind::IfExpr => self.if_expr(node),
            SyntaxKind::MatchExpr => {
                let nodes = child_nodes(node);
                let subject = self.expr(nodes.first().ok_or("match missing its subject")?)?;
                let arms = nodes
                    .iter()
                    .filter(|n| n.kind() == SyntaxKind::MatchArm)
                    .map(|n| self.match_arm(n))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Expr {
                    kind: ExprKind::Match {
                        subject: Box::new(subject),
                        arms,
                    },
                    span: self.node_span(node)?,
                })
            }
            SyntaxKind::ForExpr => {
                let (var, iter, key, body, flatten) = self.for_parts(node)?;
                Ok(Expr {
                    kind: ExprKind::For {
                        var,
                        iter: Box::new(iter),
                        key,
                        body,
                        flatten,
                    },
                    span: self.node_span(node)?,
                })
            }
            SyntaxKind::LambdaExpr => self.lambda_expr(node),
            SyntaxKind::StringInterpExpr => {
                let (parts, exprs) = self.interp_parts(node)?;
                Ok(Expr {
                    kind: ExprKind::StringInterp { parts, exprs },
                    span: self.node_span(node)?,
                })
            }
            SyntaxKind::ElementExpr => self.element_expr(node),
            other => Err(format!("expected an expression node, got {other:?}")),
        }
    }

    fn literal_expr(&mut self, node: &SyntaxNode) -> Result<Expr, String> {
        let span = self.node_span(node)?;
        let tokens = direct_tokens(node);
        let first = tokens.first().and_then(|t| t.token().cloned());
        let kind = match first {
            // A signed number: `-` then the number, one literal.
            Some(Token::Minus) => match tokens.get(1).and_then(|t| t.token().cloned()) {
                Some(Token::Int(n)) => ExprKind::Literal(Literal::Int(-n)),
                Some(Token::Float(f)) => ExprKind::Literal(Literal::Float(-f)),
                other => return Err(format!("expected number after '-' in literal, got {other:?}")),
            },
            Some(Token::Int(n)) => ExprKind::Literal(Literal::Int(n)),
            Some(Token::Float(f)) => ExprKind::Literal(Literal::Float(f)),
            Some(Token::String(s)) => ExprKind::Literal(Literal::String(s)),
            Some(Token::True) => ExprKind::Literal(Literal::Bool(true)),
            Some(Token::False) => ExprKind::Literal(Literal::Bool(false)),
            Some(Token::Nil) => ExprKind::Literal(Literal::Nil),
            // A color literal parses into a record of channel values, every
            // span being the color token itself.
            Some(Token::Color(hex)) => ExprKind::Record(
                parse_color_hex(&hex)
                    .into_iter()
                    .map(|(name, value)| {
                        RecordField::Named(
                            name.to_string(),
                            Expr {
                                kind: ExprKind::Literal(Literal::Int(value)),
                                span,
                            },
                        )
                    })
                    .collect(),
            ),
            // An interpolated string with no holes collapses to a plain string
            // literal: its single part, or "" when even that is absent.
            Some(Token::InterpStart) => {
                let value = tokens
                    .iter()
                    .find_map(|t| match t.token() {
                        Some(Token::String(s)) => Some(s.clone()),
                        _ => None,
                    })
                    .unwrap_or_default();
                ExprKind::Literal(Literal::String(value))
            }
            other => return Err(format!("unexpected literal token {other:?}")),
        };
        Ok(Expr { kind, span })
    }

    fn binary_expr(&mut self, node: &SyntaxNode) -> Result<Expr, String> {
        let nodes = child_nodes(node);
        let [left_node, right_node] = nodes.as_slice() else {
            return Err(format!(
                "binary expression with {} operand nodes",
                nodes.len()
            ));
        };
        let op = direct_tokens(node)
            .iter()
            .find_map(|t| bin_op(t.token()?))
            .ok_or("binary expression missing its operator")?;
        let left = self.expr(left_node)?;
        let right = self.expr(right_node)?;
        Ok(Expr {
            span: SourceSpan {
                start: left.span.start,
                end: right.span.end,
                file: left.span.file,
            },
            kind: ExprKind::BinaryOp {
                op,
                left: Box::new(left),
                right: Box::new(right),
            },
        })
    }

    /// A `CallExpr` is either pipe syntax (`a |> f`, marked by a direct `|>`
    /// token) or a postfix call (`f(args)`, marked by an `ArgList` child).
    fn call_expr(&mut self, node: &SyntaxNode) -> Result<Expr, String> {
        let nodes = child_nodes(node);
        let pipe_tok = direct_tokens(node)
            .into_iter()
            .find(|t| matches!(t.token(), Some(Token::Pipe)));

        if let Some(pipe) = pipe_tok {
            // `left |> rhs` — the parser rewrites into a call whose span runs
            // from the `|>` token to the end of the right-hand side.
            let [left_node, rhs_node] = nodes.as_slice() else {
                return Err(format!(
                    "pipe expression with {} operand nodes",
                    nodes.len()
                ));
            };
            let left = self.expr(left_node)?;
            let rhs = self.expr(rhs_node)?;
            let span = SourceSpan {
                start: self.pos_at(pipe.offset()),
                end: self.end_of(node)?,
                file: self.file,
            };
            let kind = match rhs.kind {
                ExprKind::Call {
                    function,
                    mut args,
                    mut arg_names,
                } => {
                    args.insert(0, left);
                    if !arg_names.is_empty() {
                        arg_names.insert(0, None);
                    }
                    ExprKind::Call {
                        function,
                        args,
                        arg_names,
                    }
                }
                _ => ExprKind::Call {
                    function: Box::new(rhs),
                    args: vec![left],
                    arg_names: Vec::new(),
                },
            };
            return Ok(Expr { kind, span });
        }

        let [callee_node, arg_list] = nodes.as_slice() else {
            return Err(format!("call expression with {} nodes", nodes.len()));
        };
        if arg_list.kind() != SyntaxKind::ArgList {
            return Err(format!(
                "call expression missing ArgList, got {:?}",
                arg_list.kind()
            ));
        }
        let function = self.expr(callee_node)?;
        let (args, arg_names) = self.arg_list(arg_list)?;
        let span = SourceSpan {
            start: function.span.start,
            end: self.end_of(node)?,
            file: function.span.file,
        };
        Ok(Expr {
            kind: ExprKind::Call {
                function: Box::new(function),
                args,
                arg_names,
            },
            span,
        })
    }

    /// The arguments of an [`SyntaxKind::ArgList`] node and their
    /// `arg_names`.
    fn arg_list(&mut self, arg_list: &SyntaxNode) -> Result<(Vec<Expr>, Vec<Option<String>>), String> {
        // A `name: value` argument arrives wrapped in a NamedArg node; its name
        // goes to the parallel `arg_names`, which stays empty when every
        // argument is positional.
        let arg_nodes = child_nodes(arg_list);
        let mut args = Vec::with_capacity(arg_nodes.len());
        let mut arg_names: Vec<Option<String>> = Vec::new();
        for n in &arg_nodes {
            if n.kind() == SyntaxKind::NamedArg {
                let name = self.only_field_name(n)?;
                arg_names.resize(args.len(), None);
                arg_names.push(Some(name));
                args.push(self.only_expr(n)?);
            } else if n.kind() == SyntaxKind::SpreadArg {
                arg_names.resize(args.len(), None);
                arg_names.push(Some(crate::ast::SPREAD_ARG.to_string()));
                args.push(self.only_expr(n)?);
            } else {
                args.push(self.expr(n)?);
            }
        }
        Ok((args, arg_names))
    }

    fn field_access_object(&mut self, node: &SyntaxNode) -> Result<Expr, String> {
        let nodes = child_nodes(node);
        let [object] = nodes.as_slice() else {
            return Err(format!(
                "field access with {} expression nodes",
                nodes.len()
            ));
        };
        self.expr(object)
    }

    fn record_field(&mut self, node: &SyntaxNode) -> Result<RecordField, String> {
        if node.kind() != SyntaxKind::RecordField {
            return Err(format!("expected RecordField, got {:?}", node.kind()));
        }
        let is_spread = direct_tokens(node)
            .iter()
            .any(|t| matches!(t.token(), Some(Token::DotDotDot)));
        // `[key]: value`: the field opens with a bracket, and holds the key
        // and the value as its two expressions.
        let is_computed = matches!(
            direct_tokens(node).first().and_then(|t| t.token()),
            Some(Token::LBracket)
        );
        if is_spread {
            Ok(RecordField::Spread(self.only_expr(node)?))
        } else if is_computed {
            let nodes = child_nodes(node);
            let [key, value] = nodes.as_slice() else {
                return Err(format!(
                    "computed record field with {} expression nodes",
                    nodes.len()
                ));
            };
            let (key, value) = (self.expr(key)?, self.expr(value)?);
            Ok(crate::ast::computed_record_field(key, value))
        } else {
            let key = self.only_field_name(node)?;
            Ok(RecordField::Named(key, self.only_expr(node)?))
        }
    }

    fn if_expr(&mut self, node: &SyntaxNode) -> Result<Expr, String> {
        let nodes = child_nodes(node);
        let condition = self.expr(nodes.first().ok_or("if missing its condition")?)?;
        let then_body = self.block(node)?;
        let else_body = match nodes
            .into_iter()
            .find(|n| n.kind() == SyntaxKind::ElseBranch)
        {
            Some(branch) => Some(self.else_branch(&branch)?),
            None => None,
        };
        Ok(Expr {
            kind: ExprKind::If {
                condition: Box::new(condition),
                then_body,
                else_body,
            },
            span: self.node_span(node)?,
        })
    }

    /// An `ElseBranch` node is either `else <block> end` or an `else if`
    /// chain (old spelling `elsif`), which the AST represents as a nested
    /// if-expression spanning from the `else if` keyword through the chain's
    /// closing `end`.
    fn else_branch(&mut self, node: &SyntaxNode) -> Result<ElseBranch, String> {
        let is_elsif = matches!(
            first_token_deep(node).and_then(|t| t.token().cloned()),
            Some(Token::ElseIf | Token::Elsif)
        );
        if !is_elsif {
            return Ok(ElseBranch::Block(self.block(node)?));
        }
        let nodes = child_nodes(node);
        let condition = self.expr(nodes.first().ok_or("else if missing its condition")?)?;
        let then_body = self.block(node)?;
        let else_body = match nodes
            .into_iter()
            .find(|n| n.kind() == SyntaxKind::ElseBranch)
        {
            Some(branch) => Some(self.else_branch(&branch)?),
            None => None,
        };
        Ok(ElseBranch::ElseIf(Box::new(Expr {
            kind: ExprKind::If {
                condition: Box::new(condition),
                then_body,
                else_body,
            },
            span: self.node_span(node)?,
        })))
    }

    fn match_arm(&mut self, node: &SyntaxNode) -> Result<MatchArm, String> {
        let nodes = child_nodes(node);
        let (pattern_node, rest) = nodes.split_first().ok_or("match arm missing its pattern")?;
        let pattern = self.pattern(pattern_node)?;

        // A direct `if` token marks a guard, whose expression node directly
        // follows the pattern; the body node is always last.
        let has_guard = direct_tokens(node)
            .iter()
            .any(|t| matches!(t.token(), Some(Token::If)));
        let (guard_node, body_node) = match (has_guard, rest) {
            (true, [guard, body]) => (Some(guard), body),
            (false, [body]) => (None, body),
            _ => {
                return Err(format!(
                    "match arm with {} nodes after the pattern",
                    rest.len()
                ));
            }
        };
        let guard = match guard_node {
            Some(g) => Some(self.expr(g)?),
            None => None,
        };

        if body_node.kind() != SyntaxKind::Block {
            return Err(format!(
                "match arm body is a {:?}, not a Block",
                body_node.kind()
            ));
        }
        Ok(MatchArm {
            pattern,
            pattern_span: self.node_span(pattern_node)?,
            guard,
            body: self.block_stmts(body_node)?,
        })
    }

    fn pattern(&mut self, node: &SyntaxNode) -> Result<Pattern, String> {
        if node.kind() != SyntaxKind::Pattern {
            return Err(format!("expected Pattern node, got {:?}", node.kind()));
        }
        let tokens = direct_tokens(node);
        // `a | b`: the alternatives are child Pattern nodes, the bars direct
        // tokens. (No other pattern has a direct `|`.)
        if tokens.iter().any(|t| matches!(t.token(), Some(Token::Bar))) {
            let alternatives = child_nodes(node)
                .iter()
                .map(|n| self.pattern(n))
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(Pattern::Or(alternatives));
        }
        let first = tokens.first().and_then(|t| t.token().cloned());
        match first {
            Some(Token::Ident(name)) if name == "_" => Ok(Pattern::Wildcard),
            Some(Token::Ident(_)) => {
                // The dotted path before any `(`: its identifiers are direct
                // tokens, while a field pattern's live in child nodes.
                let path: Vec<String> = tokens
                    .iter()
                    .take_while(|t| !matches!(t.token(), Some(Token::LParen)))
                    .filter_map(ident_value)
                    .collect();
                let has_parens = tokens
                    .iter()
                    .any(|t| matches!(t.token(), Some(Token::LParen)));
                let fields = child_nodes(node)
                    .iter()
                    .map(|n| self.pattern(n))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(pattern_from_path(path, has_parens.then_some(fields)))
            }
            Some(Token::Int(n)) => Ok(Pattern::Literal(Literal::Int(n))),
            Some(Token::Float(f)) => Ok(Pattern::Literal(Literal::Float(f))),
            Some(Token::String(s)) => Ok(Pattern::Literal(Literal::String(s))),
            Some(Token::True) => Ok(Pattern::Literal(Literal::Bool(true))),
            Some(Token::False) => Ok(Pattern::Literal(Literal::Bool(false))),
            Some(Token::Nil) => Ok(Pattern::Literal(Literal::Nil)),
            Some(Token::Minus) => match tokens.get(1).and_then(|t| t.token().cloned()) {
                Some(Token::Int(n)) => Ok(Pattern::Literal(Literal::Int(-n))),
                Some(Token::Float(f)) => Ok(Pattern::Literal(Literal::Float(-f))),
                other => Err(format!(
                    "expected number after '-' in pattern, got {other:?}"
                )),
            },
            Some(Token::LBracket) => {
                let elements = child_nodes(node)
                    .iter()
                    .map(|n| self.pattern(n))
                    .collect::<Result<Vec<_>, _>>()?;
                // `...rest` — the rest name is the direct identifier token
                // following `...` (element identifiers live in Pattern nodes).
                let mut rest = None;
                let mut after_dots = false;
                for t in &tokens {
                    if matches!(t.token(), Some(Token::DotDotDot)) {
                        after_dots = true;
                    } else if after_dots && let Some(name) = ident_value(t)
                    {
                        rest = Some(name);
                        after_dots = false;
                    }
                }
                Ok(Pattern::List { elements, rest })
            }
            Some(Token::LBrace) => {
                // Direct identifier tokens are the keys, in order, pairing
                // with the Pattern child nodes.
                let keys: Vec<String> = tokens.iter().filter_map(field_name_value).collect();
                let values = child_nodes(node);
                if keys.len() != values.len() {
                    return Err(format!(
                        "record pattern with {} keys but {} value patterns",
                        keys.len(),
                        values.len()
                    ));
                }
                let fields = keys
                    .into_iter()
                    .zip(values.iter())
                    .map(|(k, v)| Ok((k, self.pattern(v)?)))
                    .collect::<Result<Vec<_>, String>>()?;
                Ok(Pattern::Record(fields))
            }
            other => Err(format!("unexpected pattern start {other:?}")),
        }
    }

    fn lambda_expr(&mut self, node: &SyntaxNode) -> Result<Expr, String> {
        let span = self.node_span(node)?;
        // An argless lambda (`fn 42 end`) emits no ParamList node at all.
        let params = child_nodes(node)
            .into_iter()
            .find(|n| n.kind() == SyntaxKind::ParamList)
            .map(|n| self.projected_params(&n))
            .transpose()?
            .unwrap_or_default();
        let has_arrow = direct_tokens(node)
            .iter()
            .any(|t| matches!(t.token(), Some(Token::Arrow)));
        let body = if has_arrow {
            // `fn(x) -> expr` — a single expression statement whose span the
            // parser stretches over the whole lambda.
            let expr_node = child_nodes(node)
                .into_iter()
                .find(|n| n.kind() != SyntaxKind::ParamList)
                .ok_or("arrow lambda missing its body expression")?;
            let expr = self.expr(&expr_node)?;
            vec![Stmt {
                kind: StmtKind::Expr(expr),
                span,
                exported: false,
                test: None,
                doc: None,
            }]
        } else {
            self.block(node)?
        };
        Ok(Expr {
            kind: ExprKind::Lambda { params, body },
            span,
        })
    }

    /// Rebuild interpolation parts/exprs: parts are the direct string tokens
    /// in order, and when a hole abuts the closing quote the parser appends an
    /// empty final part (the lexer emits no string token there). The invariant
    /// `parts.len() == exprs.len() + 1` always holds.
    fn interp_parts(&mut self, node: &SyntaxNode) -> Result<(Vec<String>, Vec<Expr>), String> {
        let mut parts: Vec<String> = direct_tokens(node)
            .iter()
            .filter_map(|t| match t.token() {
                Some(Token::String(s)) => Some(s.clone()),
                _ => None,
            })
            .collect();
        let exprs = child_nodes(node)
            .iter()
            .map(|n| self.expr(n))
            .collect::<Result<Vec<_>, _>>()?;
        if parts.len() == exprs.len() {
            parts.push(String::new());
        }
        if parts.len() != exprs.len() + 1 {
            return Err(format!(
                "interpolation with {} parts and {} exprs",
                parts.len(),
                exprs.len()
            ));
        }
        Ok((parts, exprs))
    }

    fn element_expr(&mut self, node: &SyntaxNode) -> Result<Expr, String> {
        let span = self.node_span(node)?;
        let mut tag = None;
        let mut props = Vec::new();
        let mut children = Vec::new();
        // Whether the last non-trivia element was a text run. Two runs in a
        // row had a comment line between them; the parser joins them with a
        // space (see `Parser::parse_jsx_element`), and so does this.
        let mut after_text = false;
        for el in node.children() {
            match el {
                SyntaxElement::Token(t) => match t.token() {
                    // The first tag name is the element's tag; the second (the
                    // closing tag) is validated by the parser and dropped.
                    Some(Token::JsxTagName(name)) if tag.is_none() => {
                        tag = Some(name.clone());
                        after_text = false;
                    }
                    Some(Token::JsxText(text)) => {
                        match children.last_mut() {
                            Some(JsxChild::Text(prev)) if after_text => {
                                prev.push(' ');
                                prev.push_str(text);
                            }
                            _ => children.push(JsxChild::Text(text.clone())),
                        }
                        after_text = true;
                    }
                    Some(_) => after_text = false,
                    None => {}
                },
                SyntaxElement::Node(n) if n.kind() == SyntaxKind::JsxAttr => {
                    props.push(self.jsx_attr(&n)?);
                    after_text = false;
                }
                // Child content: a nested element or a `{expr}` hole.
                SyntaxElement::Node(n) => {
                    children.push(JsxChild::Expr(self.expr(&n)?));
                    after_text = false;
                }
            }
        }
        Ok(Expr {
            kind: ExprKind::Element {
                tag: tag.ok_or("JSX element missing its tag name")?,
                props,
                children,
            },
            span,
        })
    }

    fn jsx_attr(&mut self, node: &SyntaxNode) -> Result<(String, Expr), String> {
        let name = self.only_field_name(node)?;
        let value = match child_nodes(node).first() {
            // `name={expr}` — the braced expression.
            Some(expr_node) => self.expr(expr_node)?,
            // `name="value"` — a string literal spanning its token.
            None => {
                let tokens = direct_tokens(node);
                match tokens
                    .iter()
                    .find(|t| matches!(t.token(), Some(Token::String(_))))
                {
                    Some(string_tok) => {
                        let Some(Token::String(s)) = string_tok.token().cloned() else {
                            unreachable!()
                        };
                        Expr {
                            kind: ExprKind::Literal(Literal::String(s)),
                            span: self.token_span(string_tok),
                        }
                    }
                    // A bare `name` is `name={true}`, spanning the name.
                    None => {
                        let name_tok = tokens.first().ok_or("JSX attribute missing its name")?;
                        Expr {
                            kind: ExprKind::Literal(Literal::Bool(true)),
                            span: self.token_span(name_tok),
                        }
                    }
                }
            }
        };
        Ok((name, value))
    }
}

fn bin_op(tok: &Token) -> Option<BinOp> {
    Some(match tok {
        Token::Plus => BinOp::Add,
        Token::Minus => BinOp::Sub,
        Token::Star => BinOp::Mul,
        Token::Slash => BinOp::Div,
        Token::Percent => BinOp::Mod,
        Token::PlusPlus => BinOp::Concat,
        Token::Eq => BinOp::Eq,
        Token::Ne => BinOp::Ne,
        Token::Lt => BinOp::Lt,
        Token::Le => BinOp::Le,
        Token::Gt => BinOp::Gt,
        Token::Ge => BinOp::Ge,
        Token::And => BinOp::And,
        Token::Or => BinOp::Or,
        Token::DoubleQuestion => BinOp::Coalesce,
        _ => return None,
    })
}

#[cfg(test)]
mod tests;

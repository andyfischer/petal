//! Statement parsing: declarations, imports, annotations, loops, assignments,
//! parameter lists and type annotations.

use crate::ast::*;
use crate::cst::SyntaxKind;
use crate::lexer::Token;
use crate::source_map::{SourceSpan, ZERO_SPAN};

use super::messages::{
    ANNOTATION_NEEDS_DECL, DOC_NEEDS_DECL, MODULE_DOC_PLACEMENT, annotation_on_decl_message,
    error_at_span, literal_token_text, token_source_text,
};
use super::{
    Body, CLASS_KEYWORD, CONST_ANNOTATION, Closers, KEY_KEYWORD, LetKeyword, NATIVE_KEYWORD,
    OpenBlock, Parser, REMOVED_CONFIG_MODIFIER, bare_import_path_text, cell_get_at_root,
    config_let_removed_message, expr_to_assign_target, keyed_state_removed_message, token_desc,
};

impl Parser {
    // ---- Statement Parsing ----

    pub(super) fn parse_stmt(&mut self) -> Result<Stmt, String> {
        self.skip_newlines();
        let start = self.pos;
        // Whatever this statement is, the statements inside it are nested.
        let top_level = std::mem::take(&mut self.at_top_level);
        // An import binds names for the whole file and is resolved before
        // anything runs, so it only means something at the top of a file. The
        // loader collects top-level imports alone; one written inside a
        // function, a block or a test used to be dropped without a word.
        if !top_level && self.starts_import() {
            return Err(self.error_at_current(
                "an `import` is only allowed at the top of a file, before any other statement, \
                 not inside a function, a block or a test"
                    .to_string(),
            ));
        }
        match self.peek().clone() {
            // `test` is contextual: a keyword only when a string follows it at
            // the start of a statement, which no expression can be.
            Token::Ident(ref w) if w == TEST_KEYWORD && self.starts_test_decl() => {
                if !top_level {
                    return Err(self.error_at_current(
                        "a `test` block is only allowed at the top level of a file, not inside \
                         a function, a loop or another block"
                            .to_string(),
                    ));
                }
                self.parse_test_decl(start)
            }
            Token::Let => self.parse_let(start, false, LetKeyword::Let),
            Token::Var => self.parse_let(start, false, LetKeyword::Var),
            // `const(e)` is the annotation call (an expression statement);
            // `const NAME = …` is the declaration.
            Token::Const if !matches!(self.peek_at(1), Token::LParen) => {
                self.parse_let(start, false, LetKeyword::Const)
            }
            Token::Set => self.parse_set(start),
            // `fn(` is a lambda: an expression statement, and so the value
            // of a one-expression branch or arm (`when 1 -> fn() -> 2`).
            Token::Fn if !matches!(self.peek_at(1), Token::LParen) => {
                self.parse_fn_decl(start, false)
            }
            Token::For => self.parse_for(start),
            Token::While => self.parse_while(start),
            Token::Return => self.parse_return(start),
            Token::Break => {
                self.ev_open(SyntaxKind::BreakStmt);
                self.advance();
                self.ev_close();
                Ok(self.mk_stmt(StmtKind::Break, start))
            }
            Token::Continue => {
                self.ev_open(SyntaxKind::ContinueStmt);
                self.advance();
                self.ev_close();
                Ok(self.mk_stmt(StmtKind::Continue, start))
            }
            Token::State => self.parse_state(start, false),
            Token::Memo => self.parse_memo(start),
            Token::Enum => self.parse_enum_decl(start, false),
            // `class` is contextual, not a reserved word: it stays usable as an
            // identifier (and, crucially, as the JSX attribute `class="..."`).
            // A declaration is the only place `class` is followed by a name.
            Token::Ident(ref w) if w == CLASS_KEYWORD && self.starts_class_decl() => {
                self.parse_class_decl(start, false)
            }
            // `config let`, removed: `config` is an ordinary name, and the
            // parser only says where the form went.
            Token::Ident(_) if self.config_let_at(0) => Err(self.config_let_removed(0)),
            // `native` is contextual: only a keyword directly before `fn`.
            Token::Ident(ref w) if w == NATIVE_KEYWORD && self.starts_native_decl(0) => {
                self.parse_native_fn_decl(start, false)
            }
            Token::Import => self.parse_import(start, false),
            Token::Pub | Token::Export => self.parse_export(start),
            Token::At => self.parse_annotated(start),
            _ => self.parse_expr_or_assign(start),
        }
    }

    /// Does the statement at the cursor start with `import` (or `pub import`
    /// / `export import`)?
    fn starts_import(&self) -> bool {
        match self.peek() {
            Token::Import => true,
            Token::Pub | Token::Export => {
                matches!(self.tokens.get(self.pos + 1), Some(Token::Import))
            }
            _ => false,
        }
    }

    /// `pub <decl>` — a modifier on a top-level `fn`/`let`/`state`/`enum`
    /// that makes the declared name visible to importers (see
    /// `docs/standard-docs/modules/index.md`). The `pub` token is consumed inside the
    /// declaration's own CST node so the tree round-trips; the resulting
    /// [`Stmt`] carries `exported = true`. Routes on the token *after* `pub`.
    ///
    /// `export` is the deprecated spelling of the same modifier and takes
    /// every path here that `pub` does; only the error text below, which
    /// quotes whichever word was written, can tell them apart. Reporting the
    /// old spelling is the `export-to-pub` migration's job.
    fn parse_export(&mut self, start: usize) -> Result<Stmt, String> {
        match self.tokens.get(self.pos + 1) {
            Some(Token::Fn) => self.parse_fn_decl(start, true),
            Some(Token::Let) => self.parse_let(start, true, LetKeyword::Let),
            Some(Token::Var) => self.parse_let(start, true, LetKeyword::Var),
            Some(Token::Const) => self.parse_let(start, true, LetKeyword::Const),
            // `pub config let`, removed.
            Some(Token::Ident(_)) if self.config_let_at(1) => Err(self.config_let_removed(1)),
            Some(Token::State) => self.parse_state(start, true),
            Some(Token::Enum) => self.parse_enum_decl(start, true),
            Some(Token::Ident(w)) if w == CLASS_KEYWORD => self.parse_class_decl(start, true),
            Some(Token::Ident(w)) if w == NATIVE_KEYWORD && self.starts_native_decl(1) => {
                self.parse_native_fn_decl(start, true)
            }
            // `pub @tunable let …`: the annotations come first.
            Some(Token::At) => Err(self.error_at(
                self.pos + 1,
                "annotations go before `pub`: write `@… pub let NAME = …`".to_string(),
            )),
            // `pub import m` — a re-export: the names this file imports
            // become its own exports (docs/standard-docs/modules/exporting.md#re-exporting).
            Some(Token::Import) => self.parse_import(start, true),
            _ => {
                let word = match self.tokens.get(self.pos) {
                    Some(Token::Export) => "export",
                    _ => "pub",
                };
                Err(self.error_at_current(format!(
                    "`{word}` must be followed by a fn, native fn, let, const, var, state, enum, \
                     class, or import declaration"
                )))
            }
        }
    }

    /// `@name` / `@name(args)` declaration annotations and the declaration
    /// they annotate (docs/standard-docs/syntax/annotations.md).
    ///
    /// `@f(a, b) let X = v` is exactly `let X = f(v, a, b)`: the declared
    /// value goes in as the first argument, and stacked annotations apply
    /// bottom-up (the one nearest the declaration is innermost). `f` is one of
    /// [`crate::ast::ANNOTATION_NAMES`]. The annotations may share the
    /// declaration's line or sit on lines of their own above it, and they go
    /// before `pub`.
    ///
    /// The AST gets the call ([`crate::ast::apply_annotations`]), so nothing
    /// after the parser can tell the spellings apart except by spans
    /// ([`crate::ast::is_annotation_call`]). The CST keeps each annotation as
    /// an [`SyntaxKind::Annotation`] node, the first children of the
    /// declaration's node.
    ///
    /// The declarations that take one are the bindings whose initializer the
    /// call form can wrap: `let` (and `pub let`), and also `var`, `state`,
    /// `memo` and the deprecated `const NAME =`, where the
    /// lowered call meets the diagnostics the call form meets there.
    ///
    /// The compile-time annotation `@doc(…)` (docs/standard-docs/language-guide/annotations.md)
    /// is split off first: it lowers to nothing and is stored on the statement
    /// ([`Stmt::doc`]), stacked in any order with value annotations. It also
    /// goes on a `fn`, `native fn`, `class` or `enum`, which take no other
    /// annotation (F1). `@module_doc` is the file's, read by
    /// [`Parser::parse_module_doc`].
    fn parse_annotated(&mut self, start: usize) -> Result<Stmt, String> {
        let outer = self.ev_checkpoint();
        let mut written = Vec::new();
        while matches!(self.peek(), Token::At) {
            let at = self.pos;
            let ann = self.parse_annotation()?;
            let span = self.span_from(at);
            written.push((ann, at, span));
            self.skip_newlines();
        }
        // Split the compile-time annotations, which are stored on the
        // statement, from the value annotations, which are lowered onto its
        // value. Their order does not matter.
        let mut doc: Option<Box<crate::ast::Doc>> = None;
        let mut annotations = Vec::new();
        let mut positions = Vec::new();
        for (i, (ann, at, span)) in written.into_iter().enumerate() {
            match ann.name.as_str() {
                crate::ast::MODULE_DOC_ANNOTATION => {
                    let msg = if i == 0 {
                        MODULE_DOC_PLACEMENT.to_string()
                    } else {
                        "`@module_doc` annotates the file, not a declaration: write it on a \
                         line of its own at the top of the file"
                            .to_string()
                    };
                    return Err(self.error_at(at, msg));
                }
                crate::ast::DOC_ANNOTATION => {
                    if doc.is_some() {
                        return Err(self.error_at(
                            at,
                            "a declaration takes one `@doc`, and this one already has one: \
                             merge the two"
                                .to_string(),
                        ));
                    }
                    doc = Some(Box::new(self.read_doc(&ann, span)?));
                }
                _ => {
                    annotations.push(ann);
                    positions.push(at);
                }
            }
        }
        // The first value annotation, for the errors where none is allowed.
        let first_value = annotations.first().map(|a| (a.name.clone(), positions[0]));
        // What the annotations are written on.
        enum Target {
            Let(bool, LetKeyword),
            State(bool),
            Memo,
            Fn(bool),
            Native(bool),
            Enum(bool),
            Class(bool),
        }
        let needs_decl = if first_value.is_none() {
            DOC_NEEDS_DECL
        } else {
            ANNOTATION_NEEDS_DECL
        };
        let target = match self.peek() {
            Token::Let => Target::Let(false, LetKeyword::Let),
            Token::Var => Target::Let(false, LetKeyword::Var),
            Token::Const if !matches!(self.peek_at(1), Token::LParen) => {
                Target::Let(false, LetKeyword::Const)
            }
            Token::State => Target::State(false),
            Token::Memo => Target::Memo,
            _ if self.config_let_at(0) => return Err(self.config_let_removed(0)),
            Token::Pub | Token::Export => match self.peek_at(1) {
                Token::Let => Target::Let(true, LetKeyword::Let),
                Token::Var => Target::Let(true, LetKeyword::Var),
                Token::Const => Target::Let(true, LetKeyword::Const),
                Token::State => Target::State(true),
                _ if self.config_let_at(1) => return Err(self.config_let_removed(1)),
                Token::At => {
                    return Err(self.error_at(
                        self.pos + 1,
                        "annotations go before `pub`: write `@… pub let NAME = …`".to_string(),
                    ));
                }
                Token::Fn => Target::Fn(true),
                Token::Ident(w) if w == NATIVE_KEYWORD && self.starts_native_decl(1) => {
                    Target::Native(true)
                }
                Token::Enum => Target::Enum(true),
                Token::Ident(w) if w == CLASS_KEYWORD => Target::Class(true),
                _ => return Err(self.error_at_current(needs_decl.to_string())),
            },
            Token::Fn if !matches!(self.peek_at(1), Token::LParen) => Target::Fn(false),
            Token::Ident(w) if w == NATIVE_KEYWORD && self.starts_native_decl(0) => {
                Target::Native(false)
            }
            Token::Enum => Target::Enum(false),
            Token::Ident(w) if w == CLASS_KEYWORD && self.starts_class_decl() => {
                Target::Class(false)
            }
            _ => return Err(self.error_at_current(needs_decl.to_string())),
        };
        // A function, class or enum takes only `@doc`.
        if let Some((name, at)) = &first_value {
            let what = match target {
                Target::Fn(_) | Target::Native(_) => Some("a function"),
                Target::Enum(_) => Some("an enum declaration"),
                Target::Class(_) => Some("a class declaration"),
                _ => None,
            };
            if let Some(what) = what {
                return Err(self.error_at(*at, annotation_on_decl_message(name, what)));
            }
        }
        // Only the reserved annotations: `@` never calls an arbitrary
        // function. The suggestion spells the call the author can write.
        for (ann, &pos) in annotations.iter().zip(&positions) {
            if !crate::ast::ANNOTATION_NAMES.contains(&ann.name.as_str()) {
                let decl = self.annotated_decl_preview(&ann.name);
                return Err(self.error_at(
                    pos,
                    format!(
                        "`@{}` is not an annotation. `@` takes `const`, `tunable`, `rigid` or \
                         `doc`. To pass the value through a function, write `{decl}`",
                        ann.name
                    ),
                ));
            }
        }
        let inner = self.ev_checkpoint();
        let mut stmt = match target {
            Target::Let(exported, keyword) => self.parse_let(start, exported, keyword)?,
            Target::State(exported) => self.parse_state(start, exported)?,
            Target::Memo => self.parse_memo(start)?,
            Target::Fn(exported) => self.parse_fn_decl(start, exported)?,
            Target::Native(exported) => self.parse_native_fn_decl(start, exported)?,
            Target::Enum(exported) => self.parse_enum_decl(start, exported)?,
            Target::Class(exported) => self.parse_class_decl(start, exported)?,
        };
        // The declaration's node takes the annotations in as its first
        // children.
        self.events.hoist_open(inner, outer);
        stmt.doc = doc;
        if annotations.is_empty() {
            return Ok(stmt);
        }
        match &mut stmt.kind {
            StmtKind::Let { value: v, .. }
            | StmtKind::State { init: v, .. }
            | StmtKind::Memo { init: v, .. } => {
                let value = std::mem::replace(
                    v,
                    Expr {
                        kind: ExprKind::Literal(Literal::Nil),
                        span: ZERO_SPAN,
                    },
                );
                *v = crate::ast::apply_annotations(value, annotations);
            }
            _ => unreachable!("value annotations are only taken by a binding"),
        }
        Ok(stmt)
    }

    /// Read a `@doc`/`@module_doc` written at `span` into a [`crate::ast::Doc`],
    /// reporting what is wrong with its arguments
    /// ([`crate::doc_annotation::doc_from_annotation`]).
    fn read_doc(
        &self,
        ann: &crate::ast::Annotation,
        span: SourceSpan,
    ) -> Result<crate::ast::Doc, String> {
        crate::doc_annotation::doc_from_annotation(ann, span)
            .map_err(|(at, msg)| error_at_span(at, msg))
    }

    /// Whether the statement at the cursor is `@module_doc`.
    pub(super) fn starts_module_doc(&self) -> bool {
        matches!(self.peek(), Token::At)
            && matches!(self.peek_at(1), Token::Ident(w) if w == crate::ast::MODULE_DOC_ANNOTATION)
    }

    /// The file's `@module_doc(…)`: a statement of its own, before every
    /// other (`first`), at most once. It is recorded as a
    /// [`SyntaxKind::ModuleDoc`] node holding the annotation, and kept on the
    /// parser ([`Parser::module_doc`]) rather than among the statements.
    pub(super) fn parse_module_doc(&mut self, first: bool) -> Result<(), String> {
        let at = self.pos;
        if self.module_doc.is_some() {
            return Err(self.error_at(
                at,
                "a file takes one `@module_doc`, and this one already has one: merge the two"
                    .to_string(),
            ));
        }
        if !first {
            return Err(self.error_at(at, MODULE_DOC_PLACEMENT.to_string()));
        }
        self.ev_open(SyntaxKind::ModuleDoc);
        let ann = self.parse_annotation()?;
        self.ev_close();
        let span = self.span_from(at);
        if !matches!(self.peek(), Token::Newline | Token::Eof) {
            return Err(self.error_at_current(
                "`@module_doc` annotates the file and is a statement of its own: start the \
                 next statement on a new line"
                    .to_string(),
            ));
        }
        self.module_doc = Some(self.read_doc(&ann, span)?);
        Ok(())
    }

    /// One `@name` or `@name(args)`, as an [`SyntaxKind::Annotation`] node.
    /// The name is checked by the caller, which knows what is annotated.
    fn parse_annotation(&mut self) -> Result<crate::ast::Annotation, String> {
        self.ev_open(SyntaxKind::Annotation);
        let at = self.pos;
        self.advance(); // consume '@'
        let name = match self.peek() {
            Token::Ident(name) => name.clone(),
            // `const` is still a keyword token.
            Token::Const => CONST_ANNOTATION.to_string(),
            _ => {
                return Err(self.error_at(
                    at,
                    "`@` must be followed by an annotation name: `@const`, `@tunable`, \
                     `@rigid` or `@doc`"
                        .to_string(),
                ));
            }
        };
        let name_pos = self.pos;
        let adjacent = self.token_spans.get(at).zip(self.token_spans.get(name_pos)).is_none_or(
            |(a, n)| a.end.offset == n.start.offset,
        );
        if !adjacent {
            return Err(self.error_at(
                at,
                format!("write the annotation `@{name}` with no space after the `@`"),
            ));
        }
        self.advance(); // consume the name
        let name_span = self.prev_span();
        let compile_time = crate::ast::COMPILE_TIME_ANNOTATIONS.contains(&name.as_str());
        let (args, arg_names) = if matches!(self.peek(), Token::LParen) {
            if compile_time {
                self.no_interpolated_doc_text(&name)?;
            }
            self.ev_open(SyntaxKind::ArgList);
            self.advance();
            let open = self.pos;
            let (args, arg_names) = self.parse_arg_list()?;
            self.expect(&Token::RParen)?;
            self.ev_close(); // ArgList
            if !compile_time && arg_names.iter().any(|n| n.as_deref() == Some("value")) {
                return Err(self.error_at(
                    open,
                    format!(
                        "`@{name}(…)` passes the declared value as its first argument; it \
                         cannot also be named `value:`"
                    ),
                ));
            }
            (args, arg_names)
        } else {
            (Vec::new(), Vec::new())
        };
        self.ev_close(); // Annotation
        Ok(crate::ast::Annotation {
            name,
            name_span,
            args,
            arg_names,
        })
    }

    /// A doc annotation's arguments, from the `(` at the cursor, hold no
    /// `"…{x}…"` interpolation: the hole would otherwise be parsed as code and
    /// fail there (`{bg, fg}` is not an expression), far from the mistake.
    fn no_interpolated_doc_text(&self, name: &str) -> Result<(), String> {
        let mut depth = 0usize;
        let mut i = self.pos;
        while let Some(tok) = self.tokens.get(i) {
            match tok {
                Token::LParen => depth += 1,
                Token::RParen => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Ok(());
                    }
                }
                Token::InterpStart => {
                    // InterpStart, the literal part up to the `{`, then the
                    // hole's tokens up to the next literal part.
                    let mut text = String::from("{");
                    let mut prev_end: Option<u32> = None;
                    for j in i + 2..self.tokens.len() {
                        if matches!(self.tokens[j], Token::String(_) | Token::InterpEnd) {
                            break;
                        }
                        let span = self.token_spans[j];
                        if prev_end.is_some_and(|e| span.start.offset > e) {
                            text.push(' ');
                        }
                        text.push_str(&token_source_text(&self.tokens[j]));
                        prev_end = Some(span.end.offset);
                    }
                    text.push('}');
                    let at = format!("`@{name}`");
                    return Err(self.error_at(
                        i,
                        crate::doc_annotation::interpolation_message(&at, Some(&text)),
                    ));
                }
                Token::Eof => return Ok(()),
                _ => {}
            }
            i += 1;
        }
        Ok(())
    }

    /// `let X = name(v)` for the declaration at the cursor, for the
    /// unknown-annotation error: `v` is the initializer when it is one
    /// literal token, else `…`.
    fn annotated_decl_preview(&self, name: &str) -> String {
        let mut i = 0;
        let mut words = Vec::new();
        loop {
            match self.peek_at(i) {
                Token::Pub => words.push("pub".to_string()),
                Token::Export => words.push("export".to_string()),
                tok => {
                    if let Some(kw) = crate::lexer::keyword_text(tok) {
                        words.push(kw.to_string());
                    }
                    break;
                }
            }
            i += 1;
        }
        let decl_name = match self.peek_at(i + 1) {
            Token::Ident(n) => n.clone(),
            _ => "X".to_string(),
        };
        // Skip a `: type` to the `=`.
        let mut j = i + 2;
        while !matches!(self.peek_at(j), Token::Assign | Token::Newline | Token::Eof) {
            j += 1;
        }
        let value = match (self.peek_at(j), self.peek_at(j + 1), self.peek_at(j + 2)) {
            (Token::Assign, tok, Token::Newline | Token::Eof) => literal_token_text(tok),
            _ => None,
        }
        .unwrap_or_else(|| "…".to_string());
        format!("{} {decl_name} = {name}({value})", words.join(" "))
    }

    /// `config let` at `ahead` tokens on: the removed declaration.
    fn config_let_at(&self, ahead: usize) -> bool {
        matches!(self.peek_at(ahead), Token::Ident(w) if w == REMOVED_CONFIG_MODIFIER)
            && matches!(self.peek_at(ahead + 1), Token::Let)
    }

    /// The error for the `config let` at `ahead` tokens on, at its `config`.
    fn config_let_removed(&self, ahead: usize) -> String {
        let name = match self.peek_at(ahead + 2) {
            Token::Ident(name) => Some(name.as_str()),
            _ => None,
        };
        self.error_at(self.pos + ahead, config_let_removed_message(name))
    }

    /// `let x = …`, its mutable twin `var x = …` and its must-be-static twin
    /// `const X = …`, which differ only in the keyword and the `is_var` /
    /// `is_const` flags. The `var` or `const` token stays a direct child of
    /// the `LetStmt` node so the CST projection can recover the flag the same
    /// way it recovers `pub`.
    fn parse_let(
        &mut self,
        start: usize,
        exported: bool,
        keyword: LetKeyword,
    ) -> Result<Stmt, String> {
        let is_var = keyword == LetKeyword::Var;
        let is_const = keyword == LetKeyword::Const;
        self.ev_open(SyntaxKind::LetStmt);
        if exported {
            self.advance(); // consume 'pub' / 'export'
        }
        self.advance(); // consume 'let' / 'var' / 'const'
        let name = self.expect_ident()?;
        let ty = self.parse_type_annotation()?;
        self.expect_initializer(keyword.text(), &name)?;
        self.continue_after_assign(start)?;
        let value = self.parse_expr()?;
        self.ev_close();
        let mut stmt = self.mk_stmt(
            StmtKind::Let {
                name,
                ty,
                value,
                is_var,
                is_const,
            },
            start,
        );
        stmt.exported = exported;
        Ok(stmt)
    }

    /// `set x = …` / `set r.f = …` / `set xs[i] = …` — a write through a `var`
    /// cell. The target is parsed as an ordinary expression and converted with
    /// the same [`expr_to_assign_target`] the `=` form uses, so field and index
    /// targets and their error message come free. Compound forms
    /// (`set x += 1`) desugar exactly as `x += 1` does.
    fn parse_set(&mut self, start: usize) -> Result<Stmt, String> {
        self.ev_open(SyntaxKind::SetStmt);
        self.advance(); // consume 'set'
        let target_expr = self.parse_expr()?;
        let (target, value) = if let Some(op) = self.peek_compound_assign_op() {
            self.advance(); // consume the compound operator
            self.continue_after_assign(start)?;
            let rhs = self.parse_expr()?;
            // `set x += 1` desugars like `x += 1`: the value spans the whole
            // statement, which is what the CST projection reproduces.
            //
            // The read half is spelled `get x`, because `set` only ever writes
            // a cell: `set x += 1` means `set x = get x + 1`. Synthesizing the
            // bare `Ident` instead would make the statement demand a `get` the
            // author never had anywhere to write, since the read here has no
            // source text of its own.
            let left = cell_get_at_root(target_expr.clone());
            let value = Expr {
                kind: ExprKind::BinaryOp {
                    op,
                    left: Box::new(left),
                    right: Box::new(rhs),
                },
                span: self.span_from(start),
            };
            (expr_to_assign_target(target_expr)?, value)
        } else {
            self.expect_set_value(&target_expr)?;
            self.continue_after_assign(start)?;
            let value = self.parse_expr()?;
            (expr_to_assign_target(target_expr)?, value)
        };
        self.ev_close();
        Ok(self.mk_stmt(StmtKind::Set { target, value }, start))
    }

    fn parse_state(&mut self, start: usize, exported: bool) -> Result<Stmt, String> {
        self.ev_open(SyntaxKind::StateStmt);
        if exported {
            self.advance(); // consume 'pub' / 'export'
        }
        self.advance(); // consume 'state'

        // `state(key) name = init`, absolute keyed state, was removed on
        // 2026-11-13: one slot per key value whatever call path reached it,
        // a global hidden in a function. `petal migrate`
        // (`state-key-deprecated`) still reads it.
        if matches!(self.peek(), Token::LParen) {
            return Err(self.error_at_current(keyed_state_removed_message()));
        }

        let is_var = if matches!(self.peek(), Token::Var) {
            self.advance();
            true
        } else {
            false
        };

        let name = self.expect_ident()?;
        // `state x: int = …` takes the same annotation slot `let`/`var` do.
        let ty = self.parse_type_annotation()?;
        self.expect_initializer(if is_var { "state var" } else { "state" }, &name)?;
        self.continue_after_assign(start)?;
        let init = self.parse_expr()?;
        self.ev_close();
        let mut stmt = self.mk_stmt(
            StmtKind::State {
                name,
                ty,
                init,
                is_var,
            },
            start,
        );
        stmt.exported = exported;
        Ok(stmt)
    }

    /// `memo(key) name = init`, optionally `memo(key) name: type = init`. The
    /// key group is required and there is no `var` form: a memo is a cache of a
    /// pure result, so it has nothing to say without a key and nothing to write
    /// afterwards (docs/standard-docs/language-guide/memo.md).
    fn parse_memo(&mut self, start: usize) -> Result<Stmt, String> {
        self.ev_open(SyntaxKind::MemoStmt);
        self.advance(); // consume 'memo'

        if !matches!(self.peek(), Token::LParen) {
            return Err(self.error_at_current(
                "`memo` needs a key: write `memo(key) name = ...`. A value built once is a \
                 `const`; a value kept per callsite is a `state`"
                    .to_string(),
            ));
        }
        self.advance(); // consume '('
        let key = self.parse_expr()?;
        self.expect(&Token::RParen)?;

        if matches!(self.peek(), Token::Var) {
            return Err(self.error_at_current(
                "a `memo` is immutable, so there is no `memo var`. Shared data the program \
                 writes belongs in a top-level `state var`"
                    .to_string(),
            ));
        }

        let name = self.expect_ident()?;
        let ty = self.parse_type_annotation()?;
        self.expect_initializer("memo(...)", &name)?;
        self.continue_after_assign(start)?;
        let init = self.parse_expr()?;
        self.ev_close();
        Ok(self.mk_stmt(StmtKind::Memo { name, ty, key, init }, start))
    }

    /// After the `:` or a `,` of a selective import list, with a newline at the
    /// cursor: does the list continue on a later line?
    ///
    /// Only a name that is itself followed by another `,` or the end of its
    /// line continues the list, so a trailing comma in front of an ordinary
    /// statement (`import a: b,` then `print(x)`) still ends the import rather
    /// than swallowing the next line.
    fn import_list_continues(&self) -> bool {
        let mut n = 0;
        while matches!(self.peek_at(n), Token::Newline) {
            n += 1;
        }
        matches!(self.peek_at(n), Token::Ident(_))
            && matches!(
                self.peek_at(n + 1),
                Token::Comma | Token::Newline | Token::Eof
            )
    }

    /// One segment of a module path. Only an identifier is a segment: `.` and
    /// `..` are rejected here rather than at resolution time, so a path can
    /// never climb out of the directory it is resolved against.
    ///
    /// `path_start` is the path's first token: a `.` or `..` further on gets
    /// the collapsed path as a suggestion (`./../lib/x` → `../lib/x`).
    fn expect_path_segment(&mut self, path_start: usize) -> Result<String, String> {
        if matches!(
            self.peek(),
            Token::Dot | Token::DotDot | Token::DotDotDot | Token::Slash
        ) {
            let suggestion = bare_import_path_text(&self.tokens, path_start)
                .and_then(|(path, _)| crate::ast::normalized_relative_import(&path))
                .map(|n| format!(" — did you mean `{n}`? (`petal migrate` rewrites it)"))
                .unwrap_or_default();
            return Err(self.error_at_current(format!(
                "a module path segment must be an identifier ('.' and '..' are only allowed \
                 at the start of an import path: `./name`, `../name`){suggestion}"
            )));
        }
        self.expect_ident()
    }

    /// `import m` / `import m as u` / `import m: a, b`, where `m` is a module
    /// path of one or more identifier segments joined by `/`
    /// (`import bloom/menu`). The path is the module's identity; the local
    /// name it binds is its last segment, which `as` overrides.
    ///
    /// The path may instead be a quoted string (`import "./my-lib" as lib`),
    /// for a file or directory name that is not an identifier. A quoted path
    /// whose last segment is not a name needs `as` (or a selective list),
    /// since there is no qualifier to bind it under otherwise.
    ///
    /// A selective name list may wrap: a line break is allowed after the `:`
    /// and after each `,`, and a trailing comma is allowed. Every other import
    /// form still ends at the newline; `as` is contextual (not a keyword).
    ///
    /// `pub import …` (`exported = true` here) makes what this file imports
    /// part of what it exports — the declarative facade described in
    /// docs/standard-docs/modules/exporting.md#re-exporting. `import m: *` is a form that no
    /// longer exists; it is still parsed (`star`) so the loader can say so
    /// and `petal migrate` can rewrite it.
    fn parse_import(&mut self, start: usize, exported: bool) -> Result<Stmt, String> {
        self.ev_open(SyntaxKind::ImportStmt);
        if exported {
            // The `pub` token stays a direct child of the ImportStmt node so
            // the CST projection can recover the flag, as it does for `let`.
            self.advance(); // consume 'pub' / 'export'
        }
        self.advance(); // consume 'import'
        // A quoted path (`import "./my-lib"`) spells a module whose path is
        // not a run of identifiers — a hyphenated file or directory name. It
        // means exactly what the same path written bare would.
        let path_pos = self.pos;
        let mut module = String::new();
        let quoted = matches!(self.peek(), Token::String(_));
        if let Token::String(path) = self.peek().clone() {
            self.advance(); // consume the path string
            if let Some(err) = crate::ast::quoted_import_path_error(&path) {
                return Err(self.error_at(path_pos, err));
            }
            module = path;
        } else if matches!(self.peek(), Token::InterpStart) {
            return Err(self.error_at_current(
                "an import path is a plain string: it may not interpolate `{…}` \
                 (write `\\{` for a literal brace)"
                    .to_string(),
            ));
        } else {
            self.parse_bare_import_path(&mut module)?;
        }

        let mut alias = None;
        let mut names = None;
        let mut star = false;
        match self.peek().clone() {
            Token::Ident(kw) if kw == "as" => {
                self.advance(); // consume 'as'
                alias = Some(self.expect_ident()?);
            }
            Token::Colon => {
                self.advance(); // consume ':'
                if matches!(self.peek(), Token::Newline) && self.import_list_continues() {
                    self.skip_newlines();
                }
                // `: *` — the removed spelling of a plain import; kept in
                // the AST for the loader's error and for `migrate`.
                if matches!(self.peek(), Token::Star) {
                    self.advance(); // consume '*'
                    star = true;
                    self.expect_import_end(&module, quoted, true)?;
                    return self.finish_import(start, module, alias, None, star, exported);
                }
                let mut list = Vec::new();
                loop {
                    list.push(self.expect_ident()?);
                    if !matches!(self.peek(), Token::Comma) {
                        break;
                    }
                    self.advance(); // consume ','
                    if matches!(self.peek(), Token::Newline) {
                        // A trailing comma: the newline ends the statement.
                        if !self.import_list_continues() {
                            break;
                        }
                        self.skip_newlines();
                    }
                }
                names = Some(list);
            }
            _ => {}
        }

        // A plain import binds the path's last segment as its qualifier, so
        // that segment has to be a name. `import "./my-lib"` cannot bind
        // `my-lib`; it needs an `as` (a selective import binds no qualifier).
        if quoted && alias.is_none() && names.is_none() {
            let local = crate::ast::module_local_name(&module);
            if !crate::ast::is_plain_identifier(local) {
                let suggestion = crate::ast::suggested_qualifier(local);
                return Err(self.error_at(
                    path_pos,
                    format!(
                        "`{local}` is not a name, so `import \"{module}\"` cannot bind it as \
                         the module's qualifier — write `import \"{module}\" as {suggestion}`, \
                         or import names from it: `import \"{module}\": a, b`"
                    ),
                ));
            }
        }

        self.expect_import_end(&module, quoted, names.is_some())?;
        self.finish_import(start, module, alias, names, star, exported)
    }

    /// An import ends at the end of its line. Statements need no separator,
    /// so without this check whatever follows was parsed as a new statement
    /// and failed far from the cause: `import ./my-mod` read as `import ./my`
    /// then the expression `-mod`. Each common slip gets the fix spelled out.
    fn expect_import_end(&self, module: &str, quoted: bool, selective: bool) -> Result<(), String> {
        let next = self.peek().clone();
        let after = self.tokens.get(self.pos + 1).cloned();
        let word_after = match &after {
            Some(Token::Ident(w)) => Some(w.clone()),
            _ => None,
        };
        let message = match next {
            Token::Newline | Token::Eof => return Ok(()),
            Token::Minus if !quoted => {
                let rest = word_after.unwrap_or_default();
                let path = format!("{module}-{rest}");
                let local = crate::ast::module_local_name(&path);
                format!(
                    "a module name with a `-` in it must be quoted: write `import \"{path}\" as \
                     {}`",
                    crate::ast::suggested_qualifier(local)
                )
            }
            Token::Dot if word_after.as_deref() == Some("ptl") => format!(
                "an import names a module, not a file: drop the extension and write `import \
                 {module}`"
            ),
            Token::Dot => match word_after {
                Some(w) => format!(
                    "module paths are separated by `/`, not `.`: write `import {module}/{w}`"
                ),
                None => "module paths are separated by `/`, not `.`".to_string(),
            },
            Token::Ident(ref w) if w == "as" && selective => {
                "a selective import cannot rename the names it brings in: import them as they \
                 are, then bind a new name with `let`, or import the module `as` a qualifier"
                    .to_string()
            }
            other => format!(
                "unexpected {} after an import: an import ends at the end of its line",
                token_desc(&other)
            ),
        };
        Err(self.error_at_current(message))
    }

    /// The bare (unquoted) spelling of an import path: a relative prefix —
    /// `./` (beside the importing file) or one or more `../` (above it) —
    /// then identifier segments joined by `/`. Anything without a prefix
    /// starts with a package name. The prefix is kept in the path as written.
    fn parse_bare_import_path(&mut self, module: &mut String) -> Result<(), String> {
        let path_start = self.pos;
        if matches!(self.peek(), Token::Dot) {
            self.advance(); // consume '.'
            if !matches!(self.peek(), Token::Slash) {
                return Err(self.error_at_current(
                    "a relative import is written `./name` or `../name`".to_string(),
                ));
            }
            self.advance(); // consume '/'
            module.push_str("./");
        } else {
            while matches!(self.peek(), Token::DotDot) {
                self.advance(); // consume '..'
                if !matches!(self.peek(), Token::Slash) {
                    return Err(self.error_at_current(
                        "a relative import is written `./name` or `../name`".to_string(),
                    ));
                }
                self.advance(); // consume '/'
                module.push_str("../");
            }
        }
        module.push_str(&self.expect_path_segment(path_start)?);
        while matches!(self.peek(), Token::Slash) {
            self.advance(); // consume '/'
            let segment = self.expect_path_segment(path_start)?;
            module.push('/');
            module.push_str(&segment);
        }
        Ok(())
    }

    /// Close the `ImportStmt` node and build the statement. Shared by the two
    /// exits from [`parse_import`] (`: *` returns early, since nothing may
    /// follow the star).
    fn finish_import(
        &mut self,
        start: usize,
        module: String,
        alias: Option<String>,
        names: Option<Vec<String>>,
        star: bool,
        exported: bool,
    ) -> Result<Stmt, String> {
        // A nested path binds its last segment by default, so `bloom/menu`
        // reads as `menu.open`. A flat name keeps `alias: None` and binds under
        // the module name itself, exactly as before.
        let alias = match alias {
            None if module.contains('/') => {
                Some(crate::ast::module_local_name(&module).to_string())
            }
            other => other,
        };

        self.ev_close();
        let mut stmt = self.mk_stmt(
            StmtKind::Import(ImportDecl {
                module,
                alias,
                names,
                star,
                exported,
            }),
            start,
        );
        stmt.exported = exported;
        Ok(stmt)
    }

    fn parse_fn_decl(&mut self, start: usize, exported: bool) -> Result<Stmt, String> {
        self.ev_open(SyntaxKind::FnDecl);
        if exported {
            self.advance(); // consume 'pub' / 'export'
        }
        self.advance(); // consume 'fn'
        // `fn Rect.center_x(…)` declares a method: the name before the dot is
        // the receiver's class, and the binding is the qualified name. A dot is
        // otherwise impossible here, so no lookahead beyond one token.
        let first = self.expect_ident()?;
        let (class, name) = if matches!(self.peek(), Token::Dot) {
            self.advance(); // consume '.'
            let method = self.expect_ident()?;
            (
                Some(first.clone()),
                crate::classes::qualified_method_name(&first, &method),
            )
        } else {
            (None, first)
        };
        self.ev_open(SyntaxKind::ParamList);
        self.expect(&Token::LParen)?;
        let params = self.parse_param_list()?;
        self.expect(&Token::RParen)?;
        self.ev_close(); // ParamList
        let arrow = self.pos;
        let ret = self.parse_return_type(Some(&params))?;
        // `fn f(x) -> x * 2`: the arrow is followed by one of the function's
        // own parameters, and what comes next is not a body.
        let named_param = ret.is_some() && self.at_param(arrow + 1, &params);
        if named_param && let Some(msg) = self.body_after_arrow(&ret) {
            return Err(self.error_at(arrow + 1, msg));
        }
        let body_pos = self.pos;
        let no_block = self.at_line_break() && {
            let first = self.next_code();
            Self::ends_body(self.token_at(first)) || self.column_of(first) <= self.indent_of(start)
        };
        let closers = Closers::Own { head: start, clause: start, or_else: false };
        let Body { stmts: body, semi } =
            self.parse_body(start, "the `fn` header", closers, "fn").map_err(|e| {
                // Failed before a body began.
                let none = no_block || (self.pos <= body_pos + 1 && !self.is_first_on_line(body_pos));
                if named_param && none { with_return_type_note(e) } else { e }
            })?;
        self.close_block(start, &format!("the function `{name}`"), semi)?;
        self.ev_close(); // FnDecl
        let mut stmt = self.mk_stmt(
            StmtKind::FnDecl {
                name,
                class,
                params,
                ret,
                body,
            },
            start,
        );
        stmt.exported = exported;
        Ok(stmt)
    }

    /// `test` opens a test block only when a string literal follows it.
    fn starts_test_decl(&self) -> bool {
        // An interpolated string is no name for a test, and no expression
        // either: it is taken for the attempt it is, and refused by name.
        matches!(
            self.tokens.get(self.pos + 1),
            Some(Token::String(_) | Token::InterpStart)
        )
    }

    /// `test "title" do … end` — a block a test runner finds and calls, and an
    /// ordinary run never does. Carried as a function of no parameters (see
    /// [`Stmt::test`]), so its body is checked and compiled like any other.
    fn parse_test_decl(&mut self, start: usize) -> Result<Stmt, String> {
        self.ev_open(SyntaxKind::TestDecl);
        self.advance(); // consume 'test'
        let title_pos = self.pos;
        let Token::String(title) = self.peek().clone() else {
            return Err(self.error_at_current(
                "the name of a test is a plain string, with no `{…}` holes".to_string(),
            ));
        };
        self.advance(); // consume the title
        if !matches!(self.peek(), Token::Do) {
            return Err(self.error_at_current(format!(
                "Expected `do` after the name of the test, got {}. A test is written \
                 `test \"name\" do` with its body indented under it, and its name is a plain string (no `{{…}}` holes)",
                token_desc(&self.peek().clone())
            )));
        }
        if title.trim().is_empty() {
            return Err(self.error_at(title_pos, "a test needs a name".to_string()));
        }
        if self.test_titles.contains(&title) {
            return Err(self.error_at(
                title_pos,
                format!("this file already has a test named \"{title}\""),
            ));
        }
        self.advance(); // consume 'do'
        let closers = Closers::Own { head: start, clause: start, or_else: false };
        let Body { stmts: body, semi } = self.parse_body(start, "`do`", closers, "test")?;
        self.close_block(start, &format!("the test \"{title}\""), semi)?;
        self.ev_close(); // TestDecl
        let name = crate::ast::test_fn_name(self.test_titles.len());
        self.test_titles.push(title.clone());
        let mut stmt = self.mk_stmt(
            StmtKind::FnDecl {
                name,
                class: None,
                params: Vec::new(),
                ret: None,
                body,
            },
            start,
        );
        stmt.test = Some(title);
        Ok(stmt)
    }

    /// Whether the `native` identifier `offset` tokens ahead opens a
    /// declaration — i.e. `fn` follows it. `native` anywhere else is a name.
    fn starts_native_decl(&self, offset: usize) -> bool {
        matches!(self.tokens.get(self.pos + offset + 1), Some(Token::Fn))
    }

    /// `native fn name(a: int, b?, ...rest) -> type = "host_name"` — the
    /// declaration of a function the host implements. It has no body and no
    /// `end`: everything after the signature is the next statement.
    ///
    /// The parameter grammar is a `fn`'s with two differences, both because a
    /// native has no body to put an expression in: an optional parameter is
    /// written `name?` rather than `name = expr`, and the list may end in a
    /// rest parameter `...name`.
    fn parse_native_fn_decl(&mut self, start: usize, exported: bool) -> Result<Stmt, String> {
        self.ev_open(SyntaxKind::NativeFnDecl);
        if exported {
            self.advance(); // consume 'pub' / 'export'
        }
        self.advance(); // consume the contextual `native`
        self.advance(); // consume 'fn'
        // The core package declares the annotation `native fn const(value)`.
        let first = if matches!(self.peek(), Token::Const) {
            self.advance();
            CONST_ANNOTATION.to_string()
        } else {
            self.expect_ident()?
        };
        let (class, name) = if matches!(self.peek(), Token::Dot) {
            self.advance(); // consume '.'
            let method = self.expect_ident()?;
            (
                Some(first.clone()),
                crate::classes::qualified_method_name(&first, &method),
            )
        } else {
            (None, first)
        };
        self.ev_open(SyntaxKind::ParamList);
        self.expect(&Token::LParen)?;
        let mut params: Vec<Param> = Vec::new();
        let mut rest: Option<String> = None;
        self.skip_newlines();
        while !matches!(self.peek(), Token::RParen | Token::Eof) {
            if let Some(rest) = &rest {
                return Err(self.error_at_current(format!(
                    "The rest parameter '...{rest}' must be the last parameter"
                )));
            }
            if matches!(self.peek(), Token::DotDotDot) {
                self.ev_open(SyntaxKind::RestParam);
                self.advance(); // consume '...'
                rest = Some(self.expect_ident()?);
                self.ev_close();
                self.expect_element_separator(&Token::RParen, "parameters")?;
                continue;
            }
            self.expect_element_start("a parameter name")?;
            let name_pos = self.pos;
            // A member name, so a keyword works (`end`): the name is only
            // ever a call's argument label, which takes keywords too.
            let written = self.expect_field_name()?;
            let (pname, optional) = match written.strip_suffix('?') {
                Some(base) if !base.is_empty() => (base.to_string(), true),
                _ => (written, false),
            };
            let ty = self.parse_type_annotation()?;
            if matches!(self.peek(), Token::Assign) {
                return Err(self.error_at_current(format!(
                    "A native fn parameter cannot have a default value — write '{pname}?' for \
                     one a call may leave off"
                )));
            }
            if !optional && let Some(prev) = params.iter().rev().find(|p| p.optional) {
                let msg = format!(
                    "Parameter '{pname}' is required but follows '{}?', which is optional — \
                     optional parameters must come after all required parameters",
                    prev.name
                );
                return Err(self.error_at(name_pos, msg));
            }
            if params.iter().any(|p| p.name == pname) {
                return Err(self.error_at(
                    name_pos,
                    format!("Parameter '{pname}' is declared twice"),
                ));
            }
            params.push(Param {
                name: pname,
                ty,
                default: None,
                default_in_body: false,
                optional,
            });
            self.expect_element_separator(&Token::RParen, "parameters")?;
        }
        self.expect(&Token::RParen)?;
        self.ev_close(); // ParamList
        let ret = self.parse_return_type(None)?;
        let host = if matches!(self.peek(), Token::Assign) {
            self.ev_open(SyntaxKind::NativeBinding);
            self.advance(); // consume '='
            let host = match self.peek().clone() {
                Token::String(s) => {
                    self.advance();
                    s
                }
                _ => {
                    return Err(self.error_at_current(
                        "Expected the host native's name as a string after '=' \
                         (native fn local_name(...) = \"host_name\")"
                            .to_string(),
                    ));
                }
            };
            self.ev_close();
            Some(host)
        } else {
            None
        };
        if !matches!(self.peek(), Token::Newline | Token::Eof) {
            return Err(self.error_at_current(format!(
                "A native fn declaration has no body: expected the end of the line after \
                 the signature of `{name}`"
            )));
        }
        self.ev_close(); // NativeFnDecl
        let mut stmt = self.mk_stmt(
            StmtKind::NativeFn(crate::ast::NativeFnDecl {
                name,
                class,
                params,
                rest,
                ret,
                host,
            }),
            start,
        );
        stmt.exported = exported;
        Ok(stmt)
    }

    /// Whether the `class` identifier at the cursor opens a declaration —
    /// i.e. the next token is a name. `class` alone (a variable called `class`,
    /// a JSX `class=` attribute, `class.foo`) is left to expression parsing.
    fn starts_class_decl(&self) -> bool {
        matches!(self.tokens.get(self.pos + 1), Some(Token::Ident(_)))
    }

    /// `class Name` … `end`, a comma-separated list of `field: type`. Field
    /// annotations are optional and follow the same grammar as a parameter's,
    /// so an un-annotated field is `any`.
    ///
    /// Fields follow the same comma rule as every other delimited,
    /// comma-separated construct, `enum` bodies included (docs/standard-docs/syntax/commas.md):
    /// a newline is not a separator, and a trailing comma before `end` is fine.
    fn parse_class_decl(&mut self, start: usize, exported: bool) -> Result<Stmt, String> {
        self.ev_open(SyntaxKind::ClassDecl);
        if exported {
            self.advance(); // consume 'pub' / 'export'
        }
        self.advance(); // consume the contextual `class`
        let name = self.expect_ident()?;
        let closes = format!("class `{name}`");
        let block = self.member_block(start, "the `class` header", |tok| {
            matches!(tok, Token::Ident(_))
        })?;
        self.open.push(OpenBlock { head: start, name: "class" });
        let mut fields: Vec<ClassFieldDecl> = Vec::new();
        let mut after_comma = true;
        while self.next_member(start, block, after_comma, "class fields", &closes)? {
            let field_start = self.pos;
            self.ev_open(SyntaxKind::ClassField);
            let field_name = self.expect_member_name("a field name", &closes)?;
            let ty = self.parse_type_annotation()?;
            self.ev_close(); // ClassField
            fields.push(ClassFieldDecl {
                name: field_name,
                ty,
                span: self.span_from(field_start),
            });
            after_comma = self.member_comma();
        }
        self.open.pop();
        self.close_block(start, "a `class` declaration", None)?;
        self.ev_close(); // ClassDecl
        let mut stmt = self.mk_stmt(StmtKind::ClassDecl { name, fields }, start);
        stmt.exported = exported;
        Ok(stmt)
    }

    fn parse_enum_decl(&mut self, start: usize, exported: bool) -> Result<Stmt, String> {
        self.ev_open(SyntaxKind::EnumDecl);
        if exported {
            self.advance(); // consume 'pub' / 'export'
        }
        self.advance(); // consume 'enum'
        let name = self.expect_ident()?;
        let closes = format!("enum `{name}`");
        let block = self.member_block(start, "the `enum` header", |tok| {
            matches!(tok, Token::Ident(_))
        })?;
        self.open.push(OpenBlock { head: start, name: "enum" });
        let mut variants = Vec::new();
        let mut after_comma = true;
        while self.next_member(start, block, after_comma, "enum variants", &closes)? {
            let variant_start = self.pos;
            self.ev_open(SyntaxKind::EnumVariant);
            let variant_name = self.expect_member_name("a variant name", &closes)?;
            let mut fields = Vec::new();
            let mut data = Vec::new();
            if matches!(self.peek(), Token::LParen) {
                self.ev_open(SyntaxKind::ParamList);
                self.advance(); // consume '('
                self.skip_newlines();
                while !matches!(self.peek(), Token::RParen | Token::Eof) {
                    self.expect_element_start("a field name")?;
                    // A bare identifier is a payload field; `key: expr` is
                    // constant data attached to the variant.
                    let cp = self.ev_checkpoint();
                    let field = self.expect_ident()?;
                    match self.peek() {
                        Token::Colon => {
                            self.advance();
                            self.skip_newlines();
                            let value = self.parse_expr()?;
                            self.ev_wrap(cp, SyntaxKind::EnumData);
                            data.push(EnumData { key: field, value });
                        }
                        Token::Assign => {
                            return Err(self.error_at_current(
                                "An enum variant's fields cannot have default values \
                                 (write `key: value` to attach constant data to the variant)"
                                    .to_string(),
                            ));
                        }
                        _ => fields.push(field),
                    }
                    self.expect_element_separator(&Token::RParen, "variant fields")?;
                }
                self.expect(&Token::RParen)?;
                self.ev_close();
            }
            self.ev_close(); // EnumVariant
            variants.push(EnumVariant {
                name: variant_name,
                fields,
                data,
                span: self.span_from(variant_start),
            });
            after_comma = self.member_comma();
        }
        self.open.pop();
        self.close_block(start, "an `enum` declaration", None)?;
        self.ev_close();
        let mut stmt = self.mk_stmt(StmtKind::EnumDecl { name, variants }, start);
        stmt.exported = exported;
        Ok(stmt)
    }

    fn parse_for(&mut self, start: usize) -> Result<Stmt, String> {
        self.ev_open(SyntaxKind::ForStmt);
        let (var, iter, key, body, flatten) = self.parse_for_inner()?;
        self.ev_close();
        Ok(self.mk_stmt(StmtKind::For { var, iter, key, body, flatten }, start))
    }

    /// The expression form of `for`, reached only in value position (`x = for …`,
    /// `f(for …)`, `return for …`): evaluates to a list of each iteration's last
    /// expression. A `for` that begins a statement stays [`parse_for`] (side
    /// effects, no collection).
    pub(super) fn parse_for_expr(&mut self) -> Result<Expr, String> {
        let start = self.pos;
        self.ev_open(SyntaxKind::ForExpr);
        let (var, iter, key, body, flatten) = self.parse_for_inner()?;
        self.ev_close();
        Ok(self.mk_expr(
            ExprKind::For {
                var,
                iter: Box::new(iter),
                key,
                body,
                flatten,
            },
            start,
        ))
    }

    /// Shared body of the statement and expression `for` forms: consumes
    /// `for <var> in <iter> [key <expr>] {, <var> in <iter> [key <expr>]} do
    /// <body> end` and returns the outermost loop's parts, later generators
    /// desugared into nested loops ([`crate::ast::desugar_multi_for`]).
    fn parse_for_inner(&mut self) -> Result<crate::ast::DesugaredFor, String> {
        let for_pos = self.pos;
        self.advance(); // consume 'for'
        let mut gens = vec![self.parse_for_generator()?];
        while matches!(self.peek(), Token::Comma) {
            self.ev_open(SyntaxKind::ForGenerator);
            self.advance(); // consume ','
            self.skip_newlines();
            gens.push(self.parse_for_generator()?);
            self.ev_close();
        }
        self.skip_newlines();
        self.expect(&Token::Do)?;
        let closers = Closers::Own { head: for_pos, clause: for_pos, or_else: false };
        let Body { stmts: body, semi } = self.parse_body(for_pos, "`do`", closers, "for")?;
        self.close_block(for_pos, "a `for` loop", semi)?;
        let end = self.span_from(for_pos);
        crate::ast::desugar_multi_for(gens, body, end.end, end.file)
    }

    /// One `<var> in <iter> [key <expr>]` clause of a `for` header.
    fn parse_for_generator(&mut self) -> Result<crate::ast::ForGenerator, String> {
        let start = self.span_from(self.pos).start;
        let var = self.expect_ident()?;
        self.expect(&Token::In)?;
        let iter = self.parse_expr()?;
        let key = if matches!(self.peek(), Token::Ident(w) if w == KEY_KEYWORD) {
            self.ev_open(SyntaxKind::ForKey);
            self.advance(); // consume 'key'
            let k = self.parse_expr()?;
            self.ev_close();
            Some(Box::new(k))
        } else {
            None
        };
        Ok(crate::ast::ForGenerator { var, iter, key, start })
    }

    /// `while` is statement-only (no expression / collecting form).
    fn parse_while(&mut self, start: usize) -> Result<Stmt, String> {
        self.ev_open(SyntaxKind::WhileStmt);
        self.advance(); // consume 'while'
        let condition = self.parse_expr()?;
        self.skip_newlines();
        self.expect(&Token::Do)?;
        let closers = Closers::Own { head: start, clause: start, or_else: false };
        let Body { stmts: body, semi } = self.parse_body(start, "`do`", closers, "while")?;
        self.close_block(start, "a `while` loop", semi)?;
        self.ev_close();
        Ok(self.mk_stmt(StmtKind::While { condition, body }, start))
    }

    fn parse_return(&mut self, start: usize) -> Result<Stmt, String> {
        self.ev_open(SyntaxKind::ReturnStmt);
        self.advance(); // consume 'return'
        // A bare `return` ends where its body does: at the end of the line or
        // at a token that ends a body (`foo(fn() return)`).
        let stmt = if matches!(self.peek(), Token::Newline) || Self::ends_body(self.peek()) {
            self.mk_stmt(StmtKind::Return(None), start)
        } else {
            let expr = self.parse_expr()?;
            self.mk_stmt(StmtKind::Return(Some(expr)), start)
        };
        self.ev_close();
        Ok(stmt)
    }

    fn parse_expr_or_assign(&mut self, start: usize) -> Result<Stmt, String> {
        let cp = self.ev_checkpoint();
        let expr = self.parse_expr()?;

        if matches!(self.peek(), Token::Assign) {
            self.advance(); // consume '='
            self.continue_after_assign(start)?;
            let value = self.parse_expr()?;
            let target = expr_to_assign_target(expr)?;
            self.ev_wrap(cp, SyntaxKind::AssignStmt);
            Ok(self.mk_stmt(StmtKind::Assign { target, value }, start))
        } else if let Some(op) = self.peek_compound_assign_op() {
            self.advance(); // consume the compound assignment token
            self.continue_after_assign(start)?;
            let rhs = self.parse_expr()?;
            // Desugar: target op= rhs  →  target = target op rhs
            let target = expr_to_assign_target(expr.clone())?;
            let value = Expr {
                kind: ExprKind::BinaryOp {
                    op,
                    left: Box::new(expr),
                    right: Box::new(rhs),
                },
                span: self.span_from(start),
            };
            self.ev_wrap(cp, SyntaxKind::AssignStmt);
            Ok(self.mk_stmt(StmtKind::Assign { target, value }, start))
        } else {
            self.ev_wrap(cp, SyntaxKind::ExprStmt);
            Ok(self.mk_stmt(StmtKind::Expr(expr), start))
        }
    }

    fn peek_compound_assign_op(&self) -> Option<BinOp> {
        match self.peek() {
            Token::PlusAssign => Some(BinOp::Add),
            Token::MinusAssign => Some(BinOp::Sub),
            Token::StarAssign => Some(BinOp::Mul),
            Token::SlashAssign => Some(BinOp::Div),
            Token::PercentAssign => Some(BinOp::Mod),
            Token::ConcatAssign => Some(BinOp::Concat),
            Token::CoalesceAssign => Some(BinOp::Coalesce),
            _ => None,
        }
    }

    pub(super) fn parse_param_list(&mut self) -> Result<Vec<Param>, String> {
        let mut params: Vec<Param> = Vec::new();
        self.skip_newlines();
        while !matches!(self.peek(), Token::RParen | Token::Eof) {
            self.expect_element_start("a parameter name")?;
            let name_pos = self.pos;
            let name = self.expect_ident()?;
            let ty = self.parse_type_annotation()?;
            let default = self.parse_param_default()?;
            // A call fills parameters left to right, so one that can be left
            // out may only be followed by others that can.
            if default.is_none()
                && let Some(prev) = params.iter().rev().find(|p| p.default.is_some())
            {
                let msg = format!(
                    "Parameter '{name}' has no default value but follows '{}', which has one \
                     — parameters with defaults must come after all required parameters",
                    prev.name
                );
                return Err(self.error_at(name_pos, msg));
            }
            params.push(Param {
                name,
                ty,
                default,
                default_in_body: false,
                optional: false,
            });
            self.expect_element_separator(&Token::RParen, "parameters")?;
        }
        Ok(params)
    }

    /// Parse an optional `= expr` default on a parameter. Consumes nothing and
    /// returns `Ok(None)` when the next token isn't `=`. The `=` and the
    /// expression are wrapped in a `ParamDefault` CST node, so a parameter
    /// without one keeps its old CST shape.
    fn parse_param_default(&mut self) -> Result<Option<Expr>, String> {
        if !matches!(self.peek(), Token::Assign) {
            return Ok(None);
        }
        self.ev_open(SyntaxKind::ParamDefault);
        self.expect(&Token::Assign)?;
        self.skip_newlines();
        let expr = self.parse_expr()?;
        self.ev_close();
        Ok(Some(expr))
    }

    /// Parse an optional `: type` annotation. Consumes nothing and returns
    /// `Ok(None)` when the next token isn't a colon. The `:` and type-name
    /// identifier are wrapped in a `TypeAnnotation` CST node so the projected
    /// AST can recover the type while un-annotated code keeps its old CST shape.
    ///
    /// Type names are contextual (not reserved): `int`/`float`/`str` are still
    /// callable builtins elsewhere. The raw name is always preserved in the AST
    /// as a [`TypeAnn`]; an unrecognized name resolves to `None` so the checker
    /// can later warn on it.
    fn parse_type_annotation(&mut self) -> Result<Option<TypeAnn>, String> {
        if !matches!(self.peek(), Token::Colon) {
            return Ok(None);
        }
        self.ev_open(SyntaxKind::TypeAnnotation);
        self.expect(&Token::Colon)?;
        let name_pos = self.pos;
        let name = self.expect_type_name()?;
        self.ev_close();
        Ok(Some(TypeAnn::at(name, self.span_from(name_pos))))
    }

    /// Parse an optional `-> type` return annotation on a named `fn`. Returns
    /// `Ok(None)` when the next token isn't `->`. The `->` and type-name
    /// identifier are wrapped in a `ReturnType` CST node. Unambiguous because a
    /// named fn body is a block (`… end`), so `->` is not otherwise valid here
    /// (unlike lambdas, whose `->` introduces the body — hence lambdas have no
    /// return-type annotation). The raw name is preserved as a [`TypeAnn`], as
    /// with parameters.
    ///
    /// `params` are the parameters of a function that has a body (`None` for
    /// a `native fn`). Someone who writes a lambda's arrow there (`fn f(x) ->
    /// x * 2`) is told so where that is certain: what follows cannot start a
    /// type, or is a parameter's name.
    fn parse_return_type(&mut self, params: Option<&[Param]>) -> Result<Option<TypeAnn>, String> {
        if !matches!(self.peek(), Token::Arrow) {
            return Ok(None);
        }
        self.ev_open(SyntaxKind::ReturnType);
        self.expect(&Token::Arrow)?;
        let name_pos = self.pos;
        let meant_body = params.is_some_and(|params| {
            !matches!(self.peek(), Token::Ident(_) | Token::Nil | Token::Enum)
                || self.at_param(name_pos, params)
        });
        let name = self
            .expect_type_name()
            .map_err(|e| if meant_body { with_return_type_note(e) } else { e })?;
        self.ev_close();
        Ok(Some(TypeAnn::at(name, self.span_from(name_pos))))
    }

    /// Is the token at `pos` the name of one of `params`?
    fn at_param(&self, pos: usize, params: &[Param]) -> bool {
        matches!(self.token_at(pos), Token::Ident(name) if params.iter().any(|p| p.name == *name))
    }

    /// The error for a return type `ret` that is a parameter's name, when the
    /// header would parse but the author wrote an expression: `-> x - 1` is
    /// the type `x` and the body `-1`, and `-> x end` has no body at all. A
    /// parameter named like a built-in type is taken for the type (`fn f(int)
    /// -> int -1`).
    fn body_after_arrow(&self, ret: &Option<TypeAnn>) -> Option<String> {
        let ret = ret.as_ref()?;
        let builtin = ret.resolved.is_some();
        let same_line = !self.at_line_break();
        let expression = match self.peek() {
            Token::Pipe | Token::Bar => true,
            Token::Minus | Token::LParen | Token::LBracket | Token::Comma => !builtin && same_line,
            _ => !builtin && matches!(self.token_at(self.next_code()), Token::End),
        };
        expression
            .then(|| with_return_type_note(format!("Expected a type name, got the parameter `{}`", ret.name)))
    }
}

/// `error`, with what a named function's `->` means added before the position
/// it may end in.
fn with_return_type_note(error: String) -> String {
    let at = error.rfind(" [line ").unwrap_or(error.len());
    let (message, position) = error.split_at(at);
    format!(
        "{message}; after a named function's `->` comes its return type. Write the body without \
         the arrow: `fn f(x) x * 2`, or on the next line{position}"
    )
}

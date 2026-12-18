//! Expression parsing: the Pratt parser, literals, `if`/`match`, patterns,
//! lambdas, string interpolation, JSX and argument lists.

use crate::ast::*;
use crate::cst::SyntaxKind;
use crate::lexer::Token;
use crate::source_map::SourceSpan;

use super::{
    Body, CONST_ANNOTATION, Closers, OpenBlock, Parser, Semi, at_rebind_removed_message,
    parse_color_hex, pattern_from_path, token_desc,
};
use super::messages::match_arm_without_when_message;

impl Parser {
    // ---- Expression Parsing (Pratt parser) ----

    pub(super) fn parse_expr(&mut self) -> Result<Expr, String> {
        self.parse_pipe()
    }

    fn parse_pipe(&mut self) -> Result<Expr, String> {
        // The CST records pipe syntax as a CallExpr, matching the AST's
        // rewrite of `a |> f` into a call.
        let cp = self.ev_checkpoint();
        let mut left = self.parse_or()?;
        while self.at_binary_op(&[Token::Pipe]) {
            let start = self.pos;
            self.advance();
            self.skip_newlines();
            let rhs = self.parse_or()?;
            self.ev_wrap(cp, SyntaxKind::CallExpr);
            left = match rhs.kind {
                ExprKind::Call {
                    function,
                    mut args,
                    mut arg_names,
                } => {
                    // The piped value fills the first slot positionally, so it
                    // stays ahead of any named argument already written.
                    args.insert(0, left);
                    if !arg_names.is_empty() {
                        arg_names.insert(0, None);
                    }
                    self.mk_expr(
                        ExprKind::Call {
                            function,
                            args,
                            arg_names,
                        },
                        start,
                    )
                }
                _ => self.mk_expr(
                    ExprKind::Call {
                        function: Box::new(rhs),
                        args: vec![left],
                        arg_names: Vec::new(),
                    },
                    start,
                ),
            };
        }
        Ok(left)
    }

    fn parse_or(&mut self) -> Result<Expr, String> {
        let cp = self.ev_checkpoint();
        let mut left = self.parse_and()?;
        while self.at_binary_op(&[Token::Or]) {
            self.advance();
            self.skip_newlines();
            let right = self.parse_and()?;
            self.ev_wrap(cp, SyntaxKind::BinaryExpr);
            left = Expr {
                span: SourceSpan {
                    start: left.span.start,
                    end: right.span.end,
                    file: left.span.file,
                },
                kind: ExprKind::BinaryOp {
                    op: BinOp::Or,
                    left: Box::new(left),
                    right: Box::new(right),
                },
            };
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, String> {
        let cp = self.ev_checkpoint();
        let mut left = self.parse_equality()?;
        while self.at_binary_op(&[Token::And]) {
            self.advance();
            self.skip_newlines();
            let right = self.parse_equality()?;
            self.ev_wrap(cp, SyntaxKind::BinaryExpr);
            left = Expr {
                span: SourceSpan {
                    start: left.span.start,
                    end: right.span.end,
                    file: left.span.file,
                },
                kind: ExprKind::BinaryOp {
                    op: BinOp::And,
                    left: Box::new(left),
                    right: Box::new(right),
                },
            };
        }
        Ok(left)
    }

    fn parse_equality(&mut self) -> Result<Expr, String> {
        let cp = self.ev_checkpoint();
        let mut left = self.parse_comparison()?;
        while self.at_binary_op(&[Token::Eq, Token::Ne]) {
            let op = match self.advance() {
                Token::Eq => BinOp::Eq,
                Token::Ne => BinOp::Ne,
                _ => unreachable!(),
            };
            self.skip_newlines();
            let right = self.parse_comparison()?;
            self.ev_wrap(cp, SyntaxKind::BinaryExpr);
            left = Expr {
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
            };
        }
        Ok(left)
    }

    fn parse_comparison(&mut self) -> Result<Expr, String> {
        let cp = self.ev_checkpoint();
        let mut left = self.parse_coalesce()?;
        while self.at_binary_op(&[Token::Lt, Token::Le, Token::Gt, Token::Ge]) {
            let op = match self.advance() {
                Token::Lt => BinOp::Lt,
                Token::Le => BinOp::Le,
                Token::Gt => BinOp::Gt,
                Token::Ge => BinOp::Ge,
                _ => unreachable!(),
            };
            self.skip_newlines();
            let right = self.parse_coalesce()?;
            self.ev_wrap(cp, SyntaxKind::BinaryExpr);
            left = Expr {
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
            };
        }
        Ok(left)
    }

    /// `x ?? y` — binds tighter than comparison but looser than concat (`++`),
    /// so `count ?? 0 > 5` is `(count ?? 0) > 5` and `"a" ++ b ?? "x"` is
    /// `("a" ++ b) ?? "x"`. Short-circuits at lowering (RHS runs only when the
    /// LHS is absent).
    fn parse_coalesce(&mut self) -> Result<Expr, String> {
        let cp = self.ev_checkpoint();
        let mut left = self.parse_concat()?;
        while self.at_binary_op(&[Token::DoubleQuestion]) {
            self.advance();
            self.skip_newlines();
            let right = self.parse_concat()?;
            self.ev_wrap(cp, SyntaxKind::BinaryExpr);
            left = Expr {
                span: SourceSpan {
                    start: left.span.start,
                    end: right.span.end,
                    file: left.span.file,
                },
                kind: ExprKind::BinaryOp {
                    op: BinOp::Coalesce,
                    left: Box::new(left),
                    right: Box::new(right),
                },
            };
        }
        Ok(left)
    }

    fn parse_concat(&mut self) -> Result<Expr, String> {
        let cp = self.ev_checkpoint();
        let mut left = self.parse_additive()?;
        while self.at_binary_op(&[Token::PlusPlus]) {
            self.advance();
            self.skip_newlines();
            let right = self.parse_additive()?;
            self.ev_wrap(cp, SyntaxKind::BinaryExpr);
            left = Expr {
                span: SourceSpan {
                    start: left.span.start,
                    end: right.span.end,
                    file: left.span.file,
                },
                kind: ExprKind::BinaryOp {
                    op: BinOp::Concat,
                    left: Box::new(left),
                    right: Box::new(right),
                },
            };
        }
        Ok(left)
    }

    fn parse_additive(&mut self) -> Result<Expr, String> {
        let cp = self.ev_checkpoint();
        let mut left = self.parse_multiplicative()?;
        while self.at_binary_op(&[Token::Plus, Token::Minus]) {
            let op = match self.advance() {
                Token::Plus => BinOp::Add,
                Token::Minus => BinOp::Sub,
                _ => unreachable!(),
            };
            self.skip_newlines();
            let right = self.parse_multiplicative()?;
            self.ev_wrap(cp, SyntaxKind::BinaryExpr);
            left = Expr {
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
            };
        }
        Ok(left)
    }

    fn parse_multiplicative(&mut self) -> Result<Expr, String> {
        let cp = self.ev_checkpoint();
        let mut left = self.parse_unary()?;
        while self.at_binary_op(&[Token::Star, Token::Slash, Token::Percent]) {
            let op = match self.advance() {
                Token::Star => BinOp::Mul,
                Token::Slash => BinOp::Div,
                Token::Percent => BinOp::Mod,
                _ => unreachable!(),
            };
            self.skip_newlines();
            let right = self.parse_unary()?;
            self.ev_wrap(cp, SyntaxKind::BinaryExpr);
            left = Expr {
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
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        let start = self.pos;
        match self.peek().clone() {
            // `-3` is one negative literal, not a negation of `3`, so postfix
            // operators apply to the signed number: `-3.abs()` is `(-3).abs()`.
            Token::Minus if matches!(self.peek_at(1), Token::Int(_) | Token::Float(_)) => {
                self.parse_postfix()
            }
            Token::Minus => {
                self.ev_open(SyntaxKind::UnaryExpr);
                self.advance();
                let operand = self.parse_unary()?;
                self.ev_close();
                Ok(self.mk_expr(
                    ExprKind::UnaryOp {
                        op: UnaryOp::Neg,
                        operand: Box::new(operand),
                    },
                    start,
                ))
            }
            Token::Bang => {
                self.ev_open(SyntaxKind::UnaryExpr);
                self.advance();
                let operand = self.parse_unary()?;
                self.ev_close();
                Ok(self.mk_expr(
                    ExprKind::UnaryOp {
                        op: UnaryOp::Not,
                        operand: Box::new(operand),
                    },
                    start,
                ))
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Result<Expr, String> {
        let cp = self.ev_checkpoint();
        let mut expr = self.parse_primary()?;
        loop {
            match self.peek() {
                // `a?.b` and `a?.[i]` — the optional forms. A `?.` before a `[`
                // is the index spelling, matching JavaScript; the `[` arm below
                // then builds the access itself, and the `OptionalAccess`
                // wrapper is applied to the link it produces.
                Token::QuestionDot if matches!(self.peek_at(1), Token::LBracket) => {
                    self.advance();
                    self.pending_optional = true;
                    continue;
                }
                Token::QuestionDot => {
                    self.advance();
                    let field = self.expect_field_name()?;
                    self.ev_wrap(cp, SyntaxKind::FieldAccessExpr);
                    let span = SourceSpan {
                        start: expr.span.start,
                        end: self.prev_span().end,
                        file: expr.span.file,
                    };
                    expr = Expr {
                        span,
                        kind: ExprKind::OptionalAccess(Box::new(Expr {
                            span,
                            kind: ExprKind::FieldAccess {
                                object: Box::new(expr),
                                field,
                            },
                        })),
                    };
                }
                Token::Dot => {
                    self.advance();
                    let field = self.expect_field_name()?;
                    self.ev_wrap(cp, SyntaxKind::FieldAccessExpr);
                    expr = Expr {
                        span: SourceSpan {
                            start: expr.span.start,
                            end: self.prev_span().end,
                            file: expr.span.file,
                        },
                        kind: ExprKind::FieldAccess {
                            object: Box::new(expr),
                            field,
                        },
                    };
                }
                Token::LBracket => {
                    self.advance();
                    let index = self.parse_expr()?;
                    // `[[1,2] [3,4]]` parses as an *index* — the `[` after the
                    // first element is postfix. Blaming the `,` inside the
                    // second bracket ("Expected ']', got ','") points at the
                    // wrong place entirely, so name the real mistake.
                    if matches!(self.peek(), Token::Comma) {
                        return Err(self.error_at_current(
                            "Expected ']' to close the index, got ',' — an index takes one \
                             expression; separate two list elements with a ','"
                                .to_string(),
                        ));
                    }
                    // A block with no `end` leaves the closer on a later line.
                    self.skip_newlines();
                    self.expect(&Token::RBracket)?;
                    self.ev_wrap(cp, SyntaxKind::IndexAccessExpr);
                    let span = SourceSpan {
                        start: expr.span.start,
                        end: self.prev_span().end,
                        file: expr.span.file,
                    };
                    expr = Expr {
                        span,
                        kind: ExprKind::IndexAccess {
                            object: Box::new(expr),
                            index: Box::new(index),
                        },
                    };
                    // `a?.[i]` — the `?.` was consumed before the bracket.
                    if std::mem::take(&mut self.pending_optional) {
                        expr = Expr {
                            span,
                            kind: ExprKind::OptionalAccess(Box::new(expr)),
                        };
                    }
                }
                Token::LParen => {
                    self.check_callable(&expr)?;
                    self.ev_open(SyntaxKind::ArgList);
                    self.advance();
                    let (args, arg_names) = self.parse_arg_list()?;
                    self.expect(&Token::RParen)?;
                    self.ev_close(); // ArgList
                    self.ev_wrap(cp, SyntaxKind::CallExpr);
                    expr = Expr {
                        span: SourceSpan {
                            start: expr.span.start,
                            end: self.prev_span().end,
                            file: expr.span.file,
                        },
                        kind: ExprKind::Call {
                            function: Box::new(expr),
                            args,
                            arg_names,
                        },
                    };
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn check_callable(&self, expr: &Expr) -> Result<(), String> {
        match &expr.kind {
            // Definitely callable: identifiers, field/index access, calls, lambdas, blocks
            ExprKind::Ident(_)
            | ExprKind::CellGet(_)
            | ExprKind::FieldAccess { .. }
            | ExprKind::IndexAccess { .. }
            | ExprKind::OptionalAccess(_)
            | ExprKind::Call { .. }
            | ExprKind::Lambda { .. }
            | ExprKind::If { .. }
            | ExprKind::Match { .. } => Ok(()),

            // Not callable: literals, operators, collections, etc.
            ExprKind::Literal(_) => {
                Err(self
                    .error_at_current("Literal value cannot be called as a function".to_string()))
            }
            ExprKind::BinaryOp { .. } => Err(self.error_at_current(
                "Binary operation result cannot be called as a function".to_string(),
            )),
            ExprKind::UnaryOp { .. } => Err(self.error_at_current(
                "Unary operation result cannot be called as a function".to_string(),
            )),
            ExprKind::List(_) => {
                Err(self
                    .error_at_current("List literal cannot be called as a function".to_string()))
            }
            ExprKind::Record(_) => {
                Err(self
                    .error_at_current("Record literal cannot be called as a function".to_string()))
            }
            ExprKind::StringInterp { .. } => Err(self.error_at_current(
                "String interpolation cannot be called as a function".to_string(),
            )),
            ExprKind::Element { .. } => {
                Err(self.error_at_current("Element cannot be called as a function".to_string()))
            }
            ExprKind::For { .. } => Err(self.error_at_current(
                "For-loop result (a list) cannot be called as a function".to_string(),
            )),
        }
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        let start = self.pos;
        match self.peek().clone() {
            Token::Int(n) => {
                self.ev_open(SyntaxKind::LiteralExpr);
                self.advance();
                self.ev_close();
                Ok(self.mk_expr(ExprKind::Literal(Literal::Int(n)), start))
            }
            Token::Float(f) => {
                self.ev_open(SyntaxKind::LiteralExpr);
                self.advance();
                self.ev_close();
                Ok(self.mk_expr(ExprKind::Literal(Literal::Float(f)), start))
            }
            // A signed number: the `-` belongs to the literal and its span.
            Token::Minus if matches!(self.peek_at(1), Token::Int(_) | Token::Float(_)) => {
                self.ev_open(SyntaxKind::LiteralExpr);
                self.advance();
                let literal = match self.peek().clone() {
                    Token::Int(n) => Literal::Int(-n),
                    Token::Float(f) => Literal::Float(-f),
                    _ => unreachable!("guarded by the match arm"),
                };
                self.advance();
                self.ev_close();
                Ok(self.mk_expr(ExprKind::Literal(literal), start))
            }
            Token::InterpStart => self.parse_string_interp(),
            Token::String(s) => {
                self.ev_open(SyntaxKind::LiteralExpr);
                self.advance();
                self.ev_close();
                Ok(self.mk_expr(ExprKind::Literal(Literal::String(s)), start))
            }
            Token::True => {
                self.ev_open(SyntaxKind::LiteralExpr);
                self.advance();
                self.ev_close();
                Ok(self.mk_expr(ExprKind::Literal(Literal::Bool(true)), start))
            }
            Token::False => {
                self.ev_open(SyntaxKind::LiteralExpr);
                self.advance();
                self.ev_close();
                Ok(self.mk_expr(ExprKind::Literal(Literal::Bool(false)), start))
            }
            Token::Nil => {
                self.ev_open(SyntaxKind::LiteralExpr);
                self.advance();
                self.ev_close();
                Ok(self.mk_expr(ExprKind::Literal(Literal::Nil), start))
            }
            // `@` is kept free for declaration annotations
            // (docs/proposals/annotation-syntax.md). Its old meaning, the
            // `f(@x)` rebind operator, was removed; `petal migrate`
            // (`at-rebind`) rewrites it.
            Token::At => Err(self.error_at_current(at_rebind_removed_message(
                match self.peek_at(1) {
                    Token::Ident(name) => Some(name.as_str()),
                    Token::Const => Some(CONST_ANNOTATION),
                    _ => None,
                },
            ))),
            // `get x` reads a cell. Parsed in *primary* position rather than
            // as a prefix operator so the postfix loop wraps the result:
            // `get cfg.w` is `(get cfg).w`, which is what a cell holding a
            // record needs — the dereference has to happen before the field.
            Token::Get => {
                self.ev_open(SyntaxKind::GetExpr);
                self.advance(); // consume 'get'
                let name = self.expect_ident()?;
                self.ev_close();
                Ok(self.mk_expr(ExprKind::CellGet(name), start))
            }
            Token::Ident(_) => {
                self.ev_open(SyntaxKind::IdentExpr);
                let name = self.expect_ident()?;
                self.ev_close();
                Ok(self.mk_expr(ExprKind::Ident(name), start))
            }
            // `const(e)`: the builtin annotation
            // (docs/tasks/lifecycle-annotation-functions-refactor.md). The
            // keyword is a name when a `(` follows.
            Token::Const if matches!(self.peek_at(1), Token::LParen) => {
                self.ev_open(SyntaxKind::IdentExpr);
                self.advance();
                self.ev_close();
                Ok(self.mk_expr(ExprKind::Ident(CONST_ANNOTATION.to_string()), start))
            }
            Token::LParen => {
                self.ev_open(SyntaxKind::ParenExpr);
                self.advance();
                // Line breaks inside `( )` are free (docs/standard-docs/syntax/line-continuation.md),
                // so the expression may start on the line after the `(`.
                self.skip_newlines();
                let expr = self.parse_expr()?;
                // A block with no `end` leaves the closer on a later line.
                self.skip_newlines();
                self.expect(&Token::RParen)?;
                self.ev_close();
                Ok(expr)
            }
            Token::LBracket => self.parse_list_literal(),
            Token::LBrace => self.parse_record_literal(),
            Token::If => self.parse_if_expr(),
            Token::Match => self.parse_match_expr(),
            Token::For => self.parse_for_expr(),
            Token::Fn => self.parse_lambda(),
            Token::Color(hex) => {
                self.ev_open(SyntaxKind::LiteralExpr);
                self.advance();
                self.ev_close();
                let fields = parse_color_hex(&hex);
                let record_fields = fields
                    .into_iter()
                    .map(|(name, value)| {
                        RecordField::Named(
                            name.to_string(),
                            Expr {
                                kind: ExprKind::Literal(Literal::Int(value)),
                                span: self.span_from(start),
                            },
                        )
                    })
                    .collect();
                Ok(self.mk_expr(ExprKind::Record(record_fields), start))
            }
            Token::JsxOpenStart => self.parse_jsx_element(),
            other => {
                Err(self.error_at_current(format!("Unexpected token: {}", token_desc(&other))))
            }
        }
    }

    fn parse_list_literal(&mut self) -> Result<Expr, String> {
        let start = self.pos;
        self.ev_open(SyntaxKind::ListExpr);
        self.advance(); // consume '['
        let mut elements = Vec::new();
        self.skip_newlines();
        while !matches!(self.peek(), Token::RBracket | Token::Eof) {
            self.expect_element_start("a list element")?;
            if matches!(self.peek(), Token::DotDotDot) {
                return Err(self.error_at_current(
                    "A list has no spread: `...` works only in a record (`{...r, x: 1}`). \
                     Join lists with `++` instead: `[a] ++ xs`, `xs ++ [b]`"
                        .to_string(),
                ));
            }
            let elem = self.parse_expr()?;
            elements.push(elem);
            self.expect_element_separator(&Token::RBracket, "list elements")?;
        }
        self.expect(&Token::RBracket)?;
        self.ev_close();
        Ok(self.mk_expr(ExprKind::List(elements), start))
    }

    fn parse_record_literal(&mut self) -> Result<Expr, String> {
        let start = self.pos;
        self.ev_open(SyntaxKind::RecordExpr);
        self.advance(); // consume '{'
        let mut fields = Vec::new();
        self.skip_newlines();
        while !matches!(self.peek(), Token::RBrace | Token::Eof) {
            self.expect_element_start("a record field")?;
            self.ev_open(SyntaxKind::RecordField);
            if matches!(self.peek(), Token::DotDotDot) {
                self.advance(); // consume '...'
                let expr = self.parse_expr()?;
                fields.push(RecordField::Spread(expr));
            } else if matches!(self.peek(), Token::LBracket) {
                // `[key]: value` — a key that is computed. See
                // `ast::computed_record_field` for what it is parsed as.
                self.advance(); // consume '['
                let key = self.parse_expr()?;
                self.expect(&Token::RBracket)?;
                self.expect(&Token::Colon)?;
                self.skip_newlines();
                let value = self.parse_expr()?;
                fields.push(crate::ast::computed_record_field(key, value));
            } else {
                let key_pos = self.pos;
                if let Token::String(text) = self.peek().clone() {
                    // `{"X-Header": v}`, as JSON writes it. Quoted keys were
                    // declined; the computed form spells any key.
                    return Err(self.error_at(
                        key_pos,
                        format!(
                            "A record key is a name, not a string. For a key that is not \
                             a name, write a computed key: `{{[\"{text}\"]: ...}}`"
                        ),
                    ));
                }
                let key = self.expect_field_name()?;
                if matches!(self.peek(), Token::Comma | Token::RBrace | Token::Newline) {
                    // `{type: "rect", invert}`: a bare key. An element
                    // attribute written bare is `true`, and in JS `{invert}`
                    // means `{invert: invert}`, so the author meant one of
                    // those. Petal has neither shorthand; name both spellings.
                    return Err(self.error_at(
                        key_pos,
                        format!(
                            "Record field `{key}` needs a value. Write `{key}: true` \
                             (or `{key}: {key}` for the variable); records have no shorthand"
                        ),
                    ));
                }
                self.expect(&Token::Colon)?;
                // A field's value may start on the line after its `:`, as
                // a list element may after a `,`.
                self.skip_newlines();
                let value = self.parse_expr()?;
                fields.push(RecordField::Named(key, value));
            }
            self.ev_close(); // RecordField
            self.expect_element_separator(&Token::RBrace, "record fields")?;
        }
        self.expect(&Token::RBrace)?;
        self.ev_close(); // RecordExpr
        Ok(self.mk_expr(ExprKind::Record(fields), start))
    }

    fn parse_if_expr(&mut self) -> Result<Expr, String> {
        let start = self.pos;
        self.ev_open(SyntaxKind::IfExpr);
        self.advance(); // consume 'if'
        let condition = self.parse_expr()?;
        self.skip_newlines();
        self.expect(&Token::Then)?;
        let closers = Closers::Own { head: start, clause: start, or_else: true };
        let Body { stmts: then_body, semi } = self.parse_body(start, "`then`", closers, "if")?;
        let else_body = self.parse_else_chain(start, semi)?;
        self.ev_close();
        Ok(self.mk_expr(
            ExprKind::If {
                condition: Box::new(condition),
                then_body,
                else_body,
            },
            start,
        ))
    }

    /// Parse the tail of an if-expression after the then-body: the `else if`
    /// and `else` branches that continue it, and the single `end` that
    /// closes the whole chain when one is written. The body before left the
    /// cursor on the keyword when it is this chain's (see
    /// [`Parser::parse_body`]); anything else ends the chain with no `end`.
    /// `semi` is the first `;` of a one-line branch so far.
    fn parse_else_chain(
        &mut self,
        if_pos: usize,
        semi: Semi,
    ) -> Result<Option<ElseBranch>, String> {
        match self.peek() {
            Token::ElseIf | Token::Elsif => {
                let start = self.pos;
                let merged = matches!(self.peek(), Token::ElseIf);
                self.ev_open(SyntaxKind::ElseBranch);
                self.advance(); // consume 'else if' (or 'elsif')
                let condition = self.parse_expr()?;
                self.skip_newlines();
                self.expect(&Token::Then)?;
                let closers = Closers::Own { head: if_pos, clause: start, or_else: true };
                let Body { stmts: then_body, semi: branch_semi } =
                    self.parse_body(start, "`then`", closers, "if")?;
                // Consumes the final `end`, when there is one.
                let else_body = self.parse_else_chain(if_pos, semi.or(branch_semi))?;
                self.ev_close();
                if merged {
                    let next = (self.pos..self.tokens.len())
                        .find(|&i| !matches!(self.tokens[i], Token::Newline));
                    if let Some(i) = next
                        && matches!(self.tokens[i], Token::End)
                    {
                        self.else_if_second_end = Some(i);
                    }
                }
                let inner = self.mk_expr(
                    ExprKind::If {
                        condition: Box::new(condition),
                        then_body,
                        else_body,
                    },
                    start,
                );
                Ok(Some(ElseBranch::ElseIf(Box::new(inner))))
            }
            Token::Else => {
                let start = self.pos;
                self.ev_open(SyntaxKind::ElseBranch);
                self.advance(); // consume 'else'
                let closers = Closers::Own { head: if_pos, clause: start, or_else: false };
                let Body { stmts: body, semi: branch_semi } =
                    self.parse_body(start, "`else`", closers, "if")?;
                self.close_block(if_pos, "an `if` expression", semi.or(branch_semi))?;
                self.ev_close();
                Ok(Some(ElseBranch::Block(body)))
            }
            _ => {
                self.close_block(if_pos, "an `if` expression", semi)?;
                Ok(None)
            }
        }
    }

    fn parse_match_expr(&mut self) -> Result<Expr, String> {
        let start = self.pos;
        self.ev_open(SyntaxKind::MatchExpr);
        self.advance(); // consume 'match'
        let subject = self.parse_expr()?;
        // An arm written without its `when` (`1 -> "one"`), the shape of
        // other languages' match arms.
        if self.layout && self.at_line_break() {
            let t = self.next_code();
            if self.column_of(t) > self.indent_of(start)
                && !matches!(
                    self.token_at(t),
                    Token::When | Token::End | Token::Eof | Token::Else | Token::ElseIf | Token::Elsif
                )
            {
                let got = arm_pattern_text(self.token_at(t));
                return Err(self.error_at(t, match_arm_without_when_message(&got)));
            }
        }
        // The arms are a block under the header (each `when` on a line of
        // its own, at one column), or share the header's line.
        let arm_col = self.member_block(start, "the `match` header", |tok| {
            matches!(tok, Token::When)
        })?;
        let closers = Closers::Arm { head: start, arm_col };
        self.open.push(OpenBlock { head: start, name: "match" });
        let mut arms = Vec::new();
        let mut semi = None;
        if !self.layout {
            self.skip_newlines();
        }
        while !self.layout && !matches!(self.peek(), Token::End | Token::Eof) {
            arms.push(self.parse_match_arm(closers)?.0);
            self.skip_newlines();
        }
        while self.layout {
            let t = self.next_code();
            if !self.is_closing_keyword(t) {
                // A line at the arms' column that is not an arm: one
                // written without its `when`. Arms at the column of the
                // `match` itself are followed by the next statement there.
                if arm_col == Some(self.column_of(t))
                    && arm_col.is_some_and(|col| col > self.indent_of(start))
                    && self.is_first_on_line(t)
                    && !matches!(self.token_at(t), Token::Eof)
                {
                    let got = arm_pattern_text(self.token_at(t));
                    return Err(self.error_at(t, match_arm_without_when_message(&got)));
                }
                break;
            }
            if !self.closer_is_ours(t, closers)? {
                break;
            }
            self.skip_newlines();
            if matches!(self.peek(), Token::End) {
                break;
            }
            let (arm, arm_semi) = self.parse_match_arm(closers)?;
            arms.push(arm);
            semi = semi.or(arm_semi);
        }
        self.open.pop();
        self.close_block(start, "a `match` expression", semi)?;
        self.ev_close();
        Ok(self.mk_expr(
            ExprKind::Match {
                subject: Box::new(subject),
                arms,
            },
            start,
        ))
    }

    /// One arm of a `match`, whose `closers` say where the arm's body stops.
    /// Also returns the first `;` of a one-line `->` body (see
    /// [`Parser::close_block`]).
    fn parse_match_arm(&mut self, closers: Closers) -> Result<(MatchArm, Semi), String> {
        self.ev_open(SyntaxKind::MatchArm);
        if matches!(self.peek(), Token::Else | Token::Elsif | Token::ElseIf) {
            return Err(self.error_at_current(format!(
                "Expected `when`, got {} — a `match` has no `else` arm; the arm for \
                 everything else is `when _ -> …`",
                token_desc(self.peek())
            )));
        }
        let when_pos = self.pos;
        if !matches!(self.peek(), Token::When) {
            let got = arm_pattern_text(self.peek());
            return Err(self.error_at_current(match_arm_without_when_message(&got)));
        }
        self.expect(&Token::When)?;
        let pattern_start = self.pos;
        let pattern = self.parse_pattern()?;
        let pattern_span = self.span_from(pattern_start);
        let guard = if matches!(self.peek(), Token::If) {
            self.advance();
            Some(self.parse_expr()?)
        } else {
            None
        };
        let mut semi = None;
        let body = if matches!(self.peek(), Token::Do) {
            let do_pos = self.pos;
            self.advance(); // consume 'do'
            let own = Closers::Own { head: when_pos, clause: when_pos, or_else: false };
            let Body { stmts, semi: do_semi } = self.parse_body(when_pos, "`do`", own, "when")?;
            self.close_block(do_pos, "a `do` block", do_semi)?;
            stmts
        } else {
            self.expect(&Token::Arrow)?;
            // The body is a statement list, like an `if` branch: one line, or
            // an indented block under the arm. A nested construct consumes
            // its own `when`s and `end`.
            let body = self.parse_body(when_pos, "`->`", closers, "when")?;
            if body.stmts.is_empty() {
                let at = self.next_code();
                return Err(self.error_at(
                    at,
                    format!(
                        "Expected the arm's body after '->', got {} (an arm that does nothing \
                         is written `-> nil`)",
                        token_desc(self.token_at(at))
                    ),
                ));
            }
            semi = body.semi;
            body.stmts
        };
        self.ev_close(); // MatchArm
        Ok((
            MatchArm {
                pattern,
                pattern_span,
                guard,
                body,
            },
            semi,
        ))
    }

    /// A pattern: one alternative, or several separated by `|`.
    fn parse_pattern(&mut self) -> Result<Pattern, String> {
        let cp = self.ev_checkpoint();
        let first = self.parse_pattern_alternative()?;
        // Like any binary operator, `|` may end a line or begin the next.
        if !self.at_binary_op(&[Token::Bar]) {
            return Ok(first);
        }
        let mut alternatives = vec![first];
        while self.at_binary_op(&[Token::Bar]) {
            self.advance();
            self.skip_newlines();
            alternatives.push(self.parse_pattern_alternative()?);
        }
        // An or-pattern is a Pattern node whose children are its alternatives.
        self.ev_wrap(cp, SyntaxKind::Pattern);
        Ok(Pattern::Or(alternatives))
    }

    fn parse_pattern_alternative(&mut self) -> Result<Pattern, String> {
        self.ev_open(SyntaxKind::Pattern);
        let pattern = self.parse_pattern_inner()?;
        self.ev_close();
        Ok(pattern)
    }

    fn parse_pattern_inner(&mut self) -> Result<Pattern, String> {
        match self.peek().clone() {
            Token::Ident(name) if name == "_" => {
                self.advance();
                Ok(Pattern::Wildcard)
            }
            Token::Ident(name) => {
                self.advance();
                let mut path = vec![name];
                while matches!(self.peek(), Token::Dot) {
                    self.advance();
                    path.push(self.expect_ident()?);
                }
                if !matches!(self.peek(), Token::LParen) {
                    return Ok(pattern_from_path(path, None));
                }
                self.advance();
                let mut fields = Vec::new();
                self.skip_newlines();
                while !matches!(self.peek(), Token::RParen | Token::Eof) {
                    self.expect_element_start("a variant field pattern")?;
                    fields.push(self.parse_pattern()?);
                    self.expect_element_separator(&Token::RParen, "variant fields")?;
                }
                self.expect(&Token::RParen)?;
                Ok(pattern_from_path(path, Some(fields)))
            }
            Token::Int(n) => {
                self.advance();
                Ok(Pattern::Literal(Literal::Int(n)))
            }
            Token::Float(f) => {
                self.advance();
                Ok(Pattern::Literal(Literal::Float(f)))
            }
            Token::String(s) => {
                self.advance();
                Ok(Pattern::Literal(Literal::String(s)))
            }
            Token::True => {
                self.advance();
                Ok(Pattern::Literal(Literal::Bool(true)))
            }
            Token::False => {
                self.advance();
                Ok(Pattern::Literal(Literal::Bool(false)))
            }
            Token::Nil => {
                self.advance();
                Ok(Pattern::Literal(Literal::Nil))
            }
            Token::LBracket => self.parse_list_pattern(),
            Token::LBrace => self.parse_record_pattern(),
            Token::Minus => {
                self.advance();
                match self.peek().clone() {
                    Token::Int(n) => {
                        self.advance();
                        Ok(Pattern::Literal(Literal::Int(-n)))
                    }
                    Token::Float(f) => {
                        self.advance();
                        Ok(Pattern::Literal(Literal::Float(-f)))
                    }
                    _ => {
                        Err(self
                            .error_at_current("Expected number after '-' in pattern".to_string()))
                    }
                }
            }
            other => {
                Err(self
                    .error_at_current(format!("Expected a pattern, got {}", token_desc(&other))))
            }
        }
    }

    fn parse_list_pattern(&mut self) -> Result<Pattern, String> {
        self.advance(); // consume '['
        let mut elements = Vec::new();
        let mut rest = None;
        self.skip_newlines();

        while !matches!(self.peek(), Token::RBracket | Token::Eof) {
            self.expect_element_start("a list pattern element")?;
            if matches!(self.peek(), Token::DotDotDot) {
                self.advance();
                let name = self.expect_ident()?;
                rest = Some(name);
                self.expect_element_separator(&Token::RBracket, "list pattern elements")?;
                continue;
            }

            let elem = self.parse_pattern()?;
            elements.push(elem);
            self.expect_element_separator(&Token::RBracket, "list pattern elements")?;
        }
        self.expect(&Token::RBracket)?;
        Ok(Pattern::List { elements, rest })
    }

    fn parse_record_pattern(&mut self) -> Result<Pattern, String> {
        self.advance(); // consume '{'
        let mut fields = Vec::new();
        self.skip_newlines();

        while !matches!(self.peek(), Token::RBrace | Token::Eof) {
            self.expect_element_start("a record pattern field")?;
            let key = self.expect_field_name()?;
            self.expect(&Token::Colon)?;
            let pat = self.parse_pattern()?;
            fields.push((key, pat));
            self.expect_element_separator(&Token::RBrace, "record pattern fields")?;
        }
        self.expect(&Token::RBrace)?;
        Ok(Pattern::Record(fields))
    }

    fn parse_lambda(&mut self) -> Result<Expr, String> {
        let start = self.pos;
        self.ev_open(SyntaxKind::LambdaExpr);
        self.advance(); // consume 'fn'
        // The parameter list is optional: `fn 42 end` is an argless lambda. A
        // body starting with `(` is read as a parameter list — a documented wart.
        let params = if matches!(self.peek(), Token::LParen) {
            self.ev_open(SyntaxKind::ParamList);
            self.expect(&Token::LParen)?;
            let params = self.parse_param_list()?;
            self.expect(&Token::RParen)?;
            self.ev_close(); // ParamList
            params
        } else {
            Vec::new()
        };
        if matches!(self.peek(), Token::Arrow) {
            self.advance(); // consume '->'
            self.skip_newlines();
            if matches!(self.peek(), Token::Let | Token::Var) {
                return Err(self.error_at_current(
                    "A `fn(...) ->` lambda is a single expression, so it cannot start \
                     with a statement. For a body with statements, drop the `->` and \
                     write them on indented lines below `fn(...)`"
                        .to_string(),
                ));
            }
            let expr = self.parse_expr()?;
            self.arrow_lambda_end = Some(self.pos);
            let body = vec![self.mk_stmt(StmtKind::Expr(expr), start)];
            self.ev_close(); // LambdaExpr
            Ok(self.mk_expr(ExprKind::Lambda { params, body }, start))
        } else {
            let closers = Closers::Own { head: start, clause: start, or_else: false };
            let Body { stmts: body, semi } =
                self.parse_body(start, "the `fn` header", closers, "fn")?;
            self.close_block(start, "a `fn` expression", semi)?;
            self.ev_close(); // LambdaExpr
            Ok(self.mk_expr(ExprKind::Lambda { params, body }, start))
        }
    }

    /// The hole after the literal part at token `part`, as source text, when
    /// it reads as a regex quantifier rather than an expression: `{4}`,
    /// `{1,2}`, `{2,}`, `{,3}` — only integers and one comma, up to the next
    /// literal part, with no space anywhere (`{1, 2}` is not one).
    fn hole_quantifier(&self, part: usize) -> Option<String> {
        let mut inner = Vec::new();
        let mut i = part + 1;
        loop {
            let touches = |a: usize, b: usize| {
                matches!(
                    (self.token_spans.get(a), self.token_spans.get(b)),
                    (Some(x), Some(y)) if x.end.offset == y.start.offset
                )
            };
            if !touches(i - 1, i) {
                return None;
            }
            match self.tokens.get(i)? {
                Token::Int(n) if *n >= 0 => inner.push(Some(*n)),
                Token::Comma => inner.push(None),
                Token::String(_) => break,
                _ => return None,
            }
            i += 1;
        }
        let text = |n: &Option<i64>| n.map_or(",".to_string(), |n| n.to_string());
        match inner.as_slice() {
            [Some(_)] | [Some(_), None] | [Some(_), None, Some(_)] | [None, Some(_)] => {
                Some(format!("{{{}}}", inner.iter().map(text).collect::<String>()))
            }
            _ => None,
        }
    }

    /// The whole interpolated string starting at the `InterpStart` token
    /// `start`, written as a raw string, when each of its holes is a regex
    /// quantifier ([`Parser::hole_quantifier`]): `"\\d{1,2}"` →
    /// `"""\d{1,2}"""`. `None` when some hole is an expression, or the text
    /// cannot be a raw string.
    fn as_raw_string(&self, start: usize) -> Option<String> {
        let mut out = String::new();
        let mut i = start + 1;
        loop {
            match self.tokens.get(i)? {
                Token::String(s) => {
                    out.push_str(s);
                    i += 1;
                    if matches!(self.tokens.get(i)?, Token::InterpEnd) {
                        break;
                    }
                    out.push_str(&self.hole_quantifier(i - 1)?);
                    while !matches!(self.tokens.get(i)?, Token::String(_)) {
                        i += 1;
                    }
                }
                _ => return None,
            }
        }
        if out.contains("\"\"\"") || out.contains('\n') || out.ends_with('"') {
            return None;
        }
        Some(format!("\"\"\"{out}\"\"\""))
    }

    /// An error inside the interpolation hole whose `{` ends the literal part
    /// at token `part`, reported at that brace — the character to change —
    /// with `problem` (which names the original token and column) first.
    /// When the hole reads as a regex quantifier, it says so and spells the
    /// pattern as a raw string.
    fn interp_brace_error(&self, start: usize, part: usize, problem: String) -> String {
        let help = match self.hole_quantifier(part) {
            Some(q) => {
                let raw = self
                    .as_raw_string(start)
                    .unwrap_or_else(|| "\"\"\"…\"\"\"".to_string());
                format!(
                    "`{q}` looks like a regex quantifier: write the pattern as a raw string, \
                     {raw}, where braces and backslashes are literal (or write `\\{{` for a \
                     literal brace)"
                )
            }
            None => crate::lexer::LITERAL_BRACE_HELP.to_string(),
        };
        let msg = format!(
            "{problem} — a `{{` in a double-quoted string opens an interpolation hole; {help}"
        );
        // The part's span runs through its closing `{`.
        match self.token_spans.get(part) {
            Some(span) if span.end.line > 0 && span.end.column > 1 => format!(
                "{msg} [line {}, column {}]",
                span.end.line,
                span.end.column - 1
            ),
            _ => self.error_at_current(msg),
        }
    }

    fn parse_string_interp(&mut self) -> Result<Expr, String> {
        let start = self.pos;
        // Kind depends on whether any holes appear, so wrap retroactively.
        let cp = self.ev_checkpoint();
        self.advance(); // consume InterpStart
        let mut parts: Vec<String> = Vec::new();
        let mut exprs: Vec<Expr> = Vec::new();
        // The literal part (a `Token::String`) whose last character is the
        // `{` of the hole being read.
        let mut hole_part = start;

        loop {
            match self.peek().clone() {
                Token::String(s) => {
                    self.advance();
                    parts.push(s);
                }
                Token::InterpEnd => {
                    parts.push(String::new());
                }
                // `"{x:.1f}"`, `"{n:,}"`: the format spec of other
                // languages. A hole holds an expression and nothing else, and
                // the builtins that format a number are calls like any other.
                // (After a string literal the colon is JSON in a string,
                // which the message below already answers.)
                Token::Colon
                    if exprs.last().is_some_and(|e| {
                        !matches!(e.kind, ExprKind::Literal(Literal::String(_)))
                    }) =>
                {
                    return Err(self.error_at_current(
                        "Expected string part in interpolation, got Colon — a `{` in a \
                         double-quoted string opens an interpolation hole, which holds an \
                         expression and takes no format spec: for `{x:.1f}` write \
                         `{fixed(x, 1)}`, for `{n:,}` write `{commas(n)}` (`{commas(x, 2)}` \
                         for both). Write `\\{` for a literal brace"
                            .to_string(),
                    ));
                }
                other => {
                    // The hole closed after one expression and something
                    // else followed — almost always a literal brace
                    // (`"{\"a\": 1}"`, JSON in a string, or a regex's
                    // `\\d{1,2}`) read as a hole. Reported at that brace.
                    let problem = format!(
                        "Expected string part in interpolation, got {:?} (column {})",
                        other,
                        self.current_span().start.column
                    );
                    return Err(self.interp_brace_error(start, hole_part, problem));
                }
            }

            if matches!(self.peek(), Token::InterpEnd) {
                self.advance();
                break;
            }

            // The literal part just consumed ends with this hole's `{`.
            hole_part = self.pos - 1;
            self.interp_holes += 1;
            let expr = match self.parse_expr() {
                Ok(expr) => expr,
                // `"a{,3}"`: a regex quantifier is not an expression. Any
                // other mistake inside a hole is reported where it is.
                Err(e) if self.hole_quantifier(hole_part).is_some() => {
                    let item = crate::error::ErrorItem::from_legacy(e.as_str());
                    let problem = match item.span {
                        Some(span) => format!("{} (column {})", item.message, span.start.column),
                        None => item.message,
                    };
                    return Err(self.interp_brace_error(start, hole_part, problem));
                }
                Err(e) => return Err(e),
            };
            self.interp_holes -= 1;
            exprs.push(expr);
        }

        if exprs.is_empty() {
            self.ev_wrap(cp, SyntaxKind::LiteralExpr);
            Ok(self.mk_expr(
                ExprKind::Literal(Literal::String(
                    parts.into_iter().next().unwrap_or_default(),
                )),
                start,
            ))
        } else {
            self.ev_wrap(cp, SyntaxKind::StringInterpExpr);
            Ok(self.mk_expr(ExprKind::StringInterp { parts, exprs }, start))
        }
    }

    fn parse_jsx_element(&mut self) -> Result<Expr, String> {
        let start = self.pos;
        self.ev_open(SyntaxKind::ElementExpr);
        self.advance(); // consume JsxOpenStart
        let tag = match self.advance() {
            Token::JsxTagName(name) => name,
            other => {
                return Err(self.error_at(
                    self.pos - 1,
                    format!("Expected JSX tag name, got {:?}", other),
                ));
            }
        };

        let mut props = Vec::new();
        loop {
            match self.peek().clone() {
                Token::Gt => {
                    self.advance();
                    break;
                }
                Token::JsxSelfClose => {
                    self.advance();
                    self.ev_close(); // ElementExpr
                    return Ok(self.mk_expr(
                        ExprKind::Element {
                            tag,
                            props,
                            children: Vec::new(),
                        },
                        start,
                    ));
                }
                // An attribute name is a member name, so a keyword is one too
                // (`<video in={2.0} />`), as it is a record key.
                ref tok
                    if matches!(tok, Token::Ident(_))
                        || crate::lexer::keyword_text(tok).is_some() =>
                {
                    let attr_name = match tok {
                        Token::Ident(name) => name.clone(),
                        other => crate::lexer::keyword_text(other)
                            .unwrap_or_default()
                            .to_string(),
                    };
                    self.ev_open(SyntaxKind::JsxAttr);
                    let name_at = self.pos;
                    self.advance();
                    // A bare `<video muted />` is `muted={true}`, as in JSX.
                    if !matches!(self.peek(), Token::Assign) {
                        self.ev_close(); // JsxAttr
                        let value = self.mk_expr(ExprKind::Literal(Literal::Bool(true)), name_at);
                        props.push((attr_name, value));
                        continue;
                    }
                    self.expect(&Token::Assign)?;
                    let value = match self.peek().clone() {
                        Token::String(s) => {
                            let attr_start = self.pos;
                            self.advance();
                            self.mk_expr(ExprKind::Literal(Literal::String(s)), attr_start)
                        }
                        // `id="{id}_box"`: a quoted value interpolates as any
                        // other string does, the same as `id={"{id}_box"}`.
                        // It is not a literal, so not a static value.
                        Token::InterpStart => self.parse_string_interp()?,
                        Token::LBrace => {
                            self.advance();
                            let expr = self.parse_expr()?;
                            self.skip_newlines();
                            self.expect(&Token::RBrace)?;
                            expr
                        }
                        other => {
                            return Err(self.error_at_current(format!(
                                "Expected string or {{expr}} for attribute value, got {:?}",
                                other
                            )));
                        }
                    };
                    self.ev_close(); // JsxAttr
                    props.push((attr_name, value));
                }
                other => {
                    return Err(
                        self.error_at_current(format!("Unexpected token in JSX tag: {:?}", other))
                    );
                }
            }
        }

        let mut children = Vec::new();
        loop {
            match self.peek().clone() {
                Token::JsxCloseStart => {
                    self.advance();
                    match self.advance() {
                        Token::JsxTagName(close_tag) => {
                            if close_tag != tag {
                                return Err(self.error_at(
                                    self.pos - 1,
                                    format!("Mismatched JSX tags: <{}> and </{}>", tag, close_tag),
                                ));
                            }
                        }
                        other => {
                            return Err(self.error_at(
                                self.pos - 1,
                                format!("Expected closing tag name, got {:?}", other),
                            ));
                        }
                    }
                    break;
                }
                Token::JsxText(text) => {
                    self.advance();
                    // Two text runs in a row only happen when a comment line
                    // sat between them. Join them as if the line were not
                    // there: the line breaks around it collapse to one space.
                    if let Some(JsxChild::Text(prev)) = children.last_mut()
                        && matches!(self.tokens[self.pos - 2], Token::JsxText(_))
                    {
                        prev.push(' ');
                        prev.push_str(&text);
                    } else {
                        children.push(JsxChild::Text(text));
                    }
                }
                Token::LBrace if matches!(self.peek_at(1), Token::RBrace) => {
                    // `{}` or `{/* comment */}`: an empty hole is no child.
                    self.advance();
                    self.advance();
                }
                Token::LBrace => {
                    self.advance();
                    let expr = self.parse_expr()?;
                    self.skip_newlines();
                    self.expect(&Token::RBrace)?;
                    children.push(JsxChild::Expr(expr));
                }
                Token::JsxOpenStart => {
                    let nested = self.parse_jsx_element()?;
                    children.push(JsxChild::Expr(nested));
                }
                Token::Eof => {
                    return Err(self.error_at_current(format!("Unclosed JSX element <{}>", tag)));
                }
                other => {
                    return Err(self.error_at_current(format!(
                        "Unexpected token in JSX children: {:?}",
                        other
                    )));
                }
            }
        }

        self.ev_close(); // ElementExpr
        Ok(self.mk_expr(
            ExprKind::Element {
                tag,
                props,
                children,
            },
            start,
        ))
    }

    /// The arguments of a call. An argument written `name: value` is bound by
    /// name rather than by position; every positional argument must come before
    /// the first named one.
    ///
    /// Returns the values and, parallel to them, the written names. The name
    /// vector is left *empty* when nothing was named — the common case, which
    /// every later layer takes as "all positional".
    pub(super) fn parse_arg_list(&mut self) -> Result<(Vec<Expr>, Vec<Option<String>>), String> {
        let mut args = Vec::new();
        let mut arg_names: Vec<Option<String>> = Vec::new();
        self.skip_newlines();
        while !matches!(self.peek(), Token::RParen | Token::Eof) {
            self.expect_element_start("an argument")?;
            if crate::ast::is_spread_call(&arg_names) {
                return Err(self.error_at_current(
                    "An argument after a spread argument: `...args` must be the last argument \
                     of the call"
                        .to_string(),
                ));
            }
            if matches!(self.peek(), Token::DotDotDot) {
                // `f(...args)`: the list or record that supplies the rest of
                // the arguments. Recorded as the last argument, under the
                // name no parameter can have (`ast::SPREAD_ARG`).
                if !arg_names.is_empty() {
                    return Err(self.error_at_current(
                        "A spread argument after a named argument: write the named values \
                         into the record that is spread (`f(...{...args, name: value})`)"
                            .to_string(),
                    ));
                }
                self.ev_open(SyntaxKind::SpreadArg);
                self.advance(); // consume '...'
                let value = self.parse_expr()?;
                self.ev_close(); // SpreadArg
                arg_names.resize(args.len(), None);
                arg_names.push(Some(crate::ast::SPREAD_ARG.to_string()));
                args.push(value);
            } else if self.starts_named_arg() {
                self.ev_open(SyntaxKind::NamedArg);
                let name = self.expect_field_name()?;
                self.expect(&Token::Colon)?;
                let value = self.parse_expr()?;
                self.ev_close(); // NamedArg
                arg_names.resize(args.len(), None);
                arg_names.push(Some(name));
                args.push(value);
            } else {
                if !arg_names.is_empty() {
                    return Err(self.error_at_current(
                        "A positional argument after a named argument: once an argument is \
                         named, every later argument must be named too"
                            .to_string(),
                    ));
                }
                let arg = self.parse_expr()?;
                args.push(arg);
            }
            self.expect_element_separator(&Token::RParen, "arguments")?;
        }
        Ok((args, arg_names))
    }

    /// Whether the cursor is on a `name:` argument label. A name here is what a
    /// record key is — an identifier or any keyword ([`Parser::expect_field_name`])
    /// — so `f(end: 1)` names a parameter called `end`. One token of lookahead
    /// separates it from a positional argument that merely starts with a name.
    fn starts_named_arg(&self) -> bool {
        let is_name = matches!(self.peek(), Token::Ident(_))
            || crate::lexer::keyword_text(self.peek()).is_some();
        is_name && matches!(self.peek_at(1), Token::Colon)
    }
}

/// How an arm's first token reads in "write `when … -> …`": the token
/// itself when it is a literal or a name, else an ellipsis.
fn arm_pattern_text(tok: &Token) -> String {
    match tok {
        Token::Int(n) => n.to_string(),
        Token::Float(f) => f.to_string(),
        Token::Ident(name) => name.clone(),
        Token::String(text) => format!("\"{text}\""),
        _ => crate::lexer::keyword_text(tok).map_or("…".to_string(), str::to_string),
    }
}

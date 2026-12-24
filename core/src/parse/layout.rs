//! Layout: where a body starts and ends by indentation (or by `end`), and the
//! separators between the members of a bracketed list.

use crate::cst::SyntaxKind;
use crate::lexer::Token;
use crate::source_map::ZERO_SPAN;

use super::messages::{missing_block_message, partial_dedent_message};
use super::{Body, Closers, OpenBlock, Parser, Semi, token_desc};

impl Parser {
    // ---- Layout ----
    //
    // Blocks are closed by indentation, and `end` is an optional closer
    // (docs/standard-docs/syntax/indentation.md). The lexer knows nothing of it:
    // tokens carry their position, and the parser measures a body's column
    // where a block opener is followed by a line break. Three things close a
    // block: a line that starts left of the block, a closing bracket or
    // separator of an enclosing construct, and an `end`.

    /// The column `pos` starts at (1-based); 0 past the last token. The
    /// first token of a source read as a host string's is at the margin of
    /// the lines after it (see [`Parser::parse_program`]).
    pub(super) fn column_of(&self, pos: usize) -> u32 {
        match self.first_line_margin {
            Some(margin) if pos == self.first_code => margin,
            _ => self.columns.get(pos).copied().unwrap_or(0),
        }
    }

    pub(super) fn is_first_on_line(&self, pos: usize) -> bool {
        self.first_on_line.get(pos).copied().unwrap_or(false)
    }

    /// Refuse to measure the line `pos` is on when its indentation holds a
    /// tab (see [`Parser::with_tab_indentation`]).
    pub(super) fn no_tab(&self, pos: usize) -> Result<(), String> {
        if !self.tab_line.get(pos).copied().unwrap_or(false) {
            return Ok(());
        }
        let mut first = pos;
        while first > 0 && !self.first_on_line[first] {
            first -= 1;
        }
        Err(self.error_at(
            first,
            "a tab in the indentation of this line: indent with spaces (indentation delimits \
             blocks, and a tab has no fixed width)"
                .to_string(),
        ))
    }

    /// The indent of the line `pos` is on: the *statement indent* of a
    /// construct that starts at `pos`.
    pub(super) fn indent_of(&self, pos: usize) -> u32 {
        self.line_indent.get(pos).copied().unwrap_or(1)
    }

    /// The position of the next token that is not a line break (or `;`).
    pub(super) fn next_code(&self) -> usize {
        let mut i = self.pos;
        while matches!(self.tokens.get(i), Some(Token::Newline)) {
            i += 1;
        }
        i
    }

    pub(super) fn token_at(&self, pos: usize) -> &Token {
        self.tokens.get(pos).unwrap_or(&Token::Eof)
    }

    /// Is the cursor at the end of a line: a line break (not a `;`, which the
    /// lexer also spells [`Token::Newline`]) or the end of the input?
    ///
    /// Where the lexer drops line breaks (a `{…}` hole among an element's
    /// children or attributes), the next token being the first on its line
    /// says the same thing, so a block in a hole is laid out like any other.
    pub(super) fn at_line_break(&self) -> bool {
        match self.peek() {
            Token::Eof => true,
            Token::Newline => {
                let next = self.next_code();
                self.is_first_on_line(next) || matches!(self.token_at(next), Token::Eof)
            }
            _ => self.is_first_on_line(self.pos),
        }
    }

    /// The error for the line that starts at token `t`, right of the column
    /// `block` its block's statements start at.
    pub(super) fn unexpected_indent(&self, t: usize, block: u32) -> String {
        let col = self.column_of(t);
        let mut message = format!(
            "unexpected indent: this line starts at column {col}, and the block it is in \
             starts at column {block}"
        );
        // The one operator that does not continue the line above when it
        // leads a line (see [`Parser::at_binary_op`]).
        if matches!(self.token_at(t), Token::Minus) {
            message.push_str(
                " — a line that starts with `-` is a new statement (a negation), not a \
                 continuation of the line above. To continue the expression, end the line \
                 above with the `-`",
            );
        } else if self.line_above_continues_an_assign(t) {
            message.push_str(
                " — the value after `=` on the line before is one expression; to compute it \
                 in steps, use a `fn` or a `( )` block",
            );
        }
        self.error_at(t, message)
    }

    /// Is the line above `t`'s line the value of a `=` (or `op=`) that ended
    /// the line before it ([`Parser::continue_after_assign`])?
    fn line_above_continues_an_assign(&self, t: usize) -> bool {
        // The last code token before `t`, then the first token of its line.
        let Some(mut above) = (0..t).rev().find(|&i| !matches!(self.tokens[i], Token::Newline))
        else {
            return false;
        };
        while above > 0 && !self.is_first_on_line(above) {
            above -= 1;
        }
        (0..above)
            .rev()
            .find(|&i| !matches!(self.tokens[i], Token::Newline))
            .is_some_and(|i| {
                matches!(
                    self.tokens[i],
                    Token::Assign
                        | Token::PlusAssign
                        | Token::MinusAssign
                        | Token::StarAssign
                        | Token::SlashAssign
                        | Token::PercentAssign
                        | Token::ConcatAssign
                        | Token::CoalesceAssign
                )
            })
    }

    /// Does this token end the body it is found in, whatever its column? A
    /// token no statement starts with: a closing bracket or a separator of
    /// an enclosing construct, or a keyword that closes or continues a
    /// construct.
    pub(super) fn ends_body(tok: &Token) -> bool {
        !Self::can_start_stmt(tok)
            || matches!(
                tok,
                Token::End | Token::Else | Token::ElseIf | Token::Elsif | Token::When
            )
    }

    /// Does the `end` at `t`, the first token of its line, close the
    /// construct that starts at `head`? It does when it sits at that
    /// construct's statement indent (B5). Left of it, it is left for an
    /// enclosing construct, provided one starts at that column; anything
    /// else is an `end` that lines up with nothing, and is reported here,
    /// against the innermost construct, rather than wherever the stray
    /// token would later surface.
    ///
    /// Two more columns line up with a construct that hangs off the middle
    /// of a line: the column of its own keyword, and the column of the line
    /// its last clause (`clause`: an `else`, an `else if`) starts, as in
    ///
    /// ```text
    /// let title = if event == nil then "none"
    ///     else event.title
    ///     end
    /// ```
    fn end_is_ours(&self, t: usize, head: usize, clause: usize) -> Result<bool, String> {
        let col = self.column_of(t);
        let indent = self.indent_of(head);
        if col == indent
            || col == self.column_of(head)
            || (self.is_first_on_line(clause) && col == self.column_of(clause))
        {
            return Ok(true);
        }
        let inner = self.open.iter().rposition(|b| b.head == head);
        if col < indent {
            let outer = &self.open[..inner.unwrap_or(self.open.len())];
            for block in outer.iter().rev() {
                // An `end` cannot close a construct outside the brackets it
                // is written in.
                if self.depth[block.head] < self.depth[t] {
                    break;
                }
                let outer_indent = self.indent_of(block.head);
                if outer_indent == col {
                    return Ok(false);
                }
                if outer_indent < col {
                    break;
                }
            }
        }
        let name = inner.map_or("block", |i| self.open[i].name);
        let line = self.token_spans.get(head).map_or(0, |s| s.start.line);
        let mut msg = format!(
            "`end` at column {col} does not line up with the `{name}` block opened at \
             line {line} (column {indent})"
        );
        // An `end` indented inside an `else if` branch: the old form, where
        // the `if` after `else` was nested and took an `end` of its own.
        if col > indent && matches!(self.token_at(clause), Token::ElseIf) {
            msg.push_str(&format!(
                " — this looks like the old `else if … end end` form, where the `if` after \
                 `else` was nested and took its own `end`: `else if` now continues its `if` \
                 chain, and the whole chain takes one `end` at column {indent}; delete this \
                 `end`, or {} [{}]",
                crate::migrate::RUN_HINT,
                crate::migrate::ELSE_IF_NESTING
            ));
        }
        Err(self.error_at(t, msg))
    }

    /// Is the closing keyword at `t` (`end`, `else`, `else if`, `when`) the
    /// one the body being parsed stops at? On the line the body is on, it
    /// is: an inline `end` closes the innermost open block, and an `else`
    /// binds to the nearest `if`. On a line of its own, its column decides
    /// (B4, B5). False for any other token.
    pub(super) fn closer_is_ours(&self, t: usize, closers: Closers) -> Result<bool, String> {
        let tok = self.token_at(t);
        let inline = !self.is_first_on_line(t);
        let col = self.column_of(t);
        if !inline && self.is_closing_keyword(t) {
            self.no_tab(t)?;
            let (Closers::Own { head, .. } | Closers::Arm { head, .. }) = closers;
            self.no_tab(head)?;
        }
        match (closers, tok) {
            (Closers::Own { head, clause, .. }, Token::End) => {
                if inline { Ok(true) } else { self.end_is_ours(t, head, clause) }
            }
            (Closers::Arm { head, .. }, Token::End) => {
                if inline { Ok(true) } else { self.end_is_ours(t, head, head) }
            }
            (
                Closers::Own { head, or_else: true, .. },
                Token::Else | Token::ElseIf | Token::Elsif,
            ) => Ok(inline || col >= self.indent_of(head)),
            (Closers::Arm { head, arm_col }, Token::When) => match arm_col {
                _ if inline => Ok(true),
                Some(arm) if col == arm => Ok(true),
                Some(arm) if col > arm => {
                    Err(self.unexpected_indent(t, arm))
                }
                Some(arm) => {
                    let indent = self.indent_of(head);
                    if col > indent {
                        return Err(self.error_at(t, partial_dedent_message(col, arm, indent)));
                    }
                    Ok(false)
                }
                None => Ok(col >= self.indent_of(head)),
            },
            // A `match` has no `else` arm; the match says so.
            (Closers::Arm { arm_col, .. }, Token::Else | Token::ElseIf | Token::Elsif) => {
                Ok(inline || arm_col.is_some_and(|arm| col >= arm))
            }
            _ => Ok(false),
        }
    }

    /// Parse the body that follows a block opener (`then`, `else`, `do`, the
    /// `->` of an arm, the header of a `fn`), the cursor just past it.
    ///
    /// - **Code on the opener's line** is a one-line body: statements to the
    ///   end of the line, or to a token that ends a body. It extends as far
    ///   as the expression grammar reaches (B1), so `if c then 1 else 2 + 3`
    ///   is `else (2 + 3)`.
    /// - **A line break** opens a block: the next code line must be indented
    ///   past the indent of the line `clause` is on (the keyword that
    ///   starts this clause: `if`, `else`, `for`, `when`, `fn`, …). Its
    ///   column is the block's; every statement starts at that column, and
    ///   the block ends at the first line left of it.
    ///
    /// The closer is not consumed. When the body stops at a closing keyword
    /// that is this construct's ([`Parser::closer_is_ours`]), the line breaks
    /// in front of it are consumed and the cursor is on it; otherwise the
    /// cursor stays at the end of the body's last statement, so a construct
    /// with no `end` spans exactly its own tokens.
    pub(super) fn parse_body(
        &mut self,
        clause: usize,
        opener: &'static str,
        closers: Closers,
        name: &'static str,
    ) -> Result<Body, String> {
        if !self.layout {
            return self.parse_body_by_end(closers);
        }
        if let Closers::Own { head, .. } = closers {
            self.open.push(OpenBlock { head, name });
        }
        let body = if self.at_line_break() {
            self.parse_block_body(clause, opener, closers)
        } else {
            self.parse_inline_body(opener, closers)
        };
        if matches!(closers, Closers::Own { .. }) {
            self.open.pop();
        }
        body
    }

    /// [`Parser::parse_body`] in the reading of [`Parser::by_end`]:
    /// statements up to the closing keyword, wherever they sit.
    fn parse_body_by_end(&mut self, closers: Closers) -> Result<Body, String> {
        let stops = |tok: &Token| match (closers, tok) {
            (_, Token::End) => true,
            (Closers::Own { or_else, .. }, Token::Else | Token::ElseIf | Token::Elsif) => or_else,
            (Closers::Arm { .. }, Token::When | Token::Else | Token::ElseIf | Token::Elsif) => true,
            _ => false,
        };
        let mut stmts = Vec::new();
        self.skip_newlines();
        self.ev_open(SyntaxKind::Block);
        while Self::can_start_stmt(self.peek()) && !stops(self.peek()) {
            stmts.push(self.parse_stmt()?);
            self.skip_newlines();
        }
        self.ev_close();
        Ok(Body { stmts, semi: None })
    }

    fn parse_block_body(
        &mut self,
        clause: usize,
        opener: &'static str,
        closers: Closers,
    ) -> Result<Body, String> {
        let indent = self.indent_of(clause);
        let first = self.next_code();
        let mut stmts = Vec::new();
        self.no_tab(clause)?;
        if Self::ends_body(self.token_at(first)) {
            // No statements. Legal when the construct is closed right here
            // (`fn noop()` / `end`, `if c then` / `else`); an arm reports
            // its own empty body.
            let ours = self.closer_is_ours(first, closers)?;
            if !ours && !matches!(closers, Closers::Arm { .. }) {
                return Err(self.error_at(first, missing_block_message(opener, indent)));
            }
            if ours {
                self.skip_newlines();
            }
            self.ev_open(SyntaxKind::Block);
            self.ev_close();
            return Ok(Body { stmts, semi: None });
        }
        let block = self.column_of(first);
        if block <= indent {
            if matches!(closers, Closers::Arm { .. }) {
                self.ev_open(SyntaxKind::Block);
                self.ev_close();
                return Ok(Body { stmts, semi: None });
            }
            return Err(self.error_at(first, missing_block_message(opener, indent)));
        }
        self.skip_newlines();
        self.ev_open(SyntaxKind::Block);
        loop {
            let t = self.next_code();
            if Self::ends_body(self.token_at(t)) {
                if self.closer_is_ours(t, closers)? {
                    self.skip_newlines();
                } else if self.is_first_on_line(t) {
                    // A closing keyword that is not ours ends the block like
                    // any other line: by its column.
                    let col = self.column_of(t);
                    if col > indent && col < block && self.is_closing_keyword(t) {
                        return Err(self.error_at(t, partial_dedent_message(col, block, indent)));
                    }
                }
                break;
            }
            if self.is_first_on_line(t) {
                self.no_tab(t)?;
                let col = self.column_of(t);
                if col > block {
                    return Err(self.unexpected_indent(t, block));
                }
                if col < block {
                    if col > indent {
                        return Err(self.error_at(t, partial_dedent_message(col, block, indent)));
                    }
                    break;
                }
            }
            self.skip_newlines();
            stmts.push(self.parse_stmt()?);
        }
        self.ev_close();
        Ok(Body { stmts, semi: None })
    }

    pub(super) fn is_closing_keyword(&self, t: usize) -> bool {
        matches!(
            self.token_at(t),
            Token::End | Token::Else | Token::ElseIf | Token::Elsif | Token::When
        )
    }

    fn parse_inline_body(&mut self, opener: &'static str, closers: Closers) -> Result<Body, String> {
        let mut stmts = Vec::new();
        let mut semi = None;
        self.ev_open(SyntaxKind::Block);
        loop {
            if self.at_line_break() {
                // The body ends with its line. A closing keyword on a later
                // line may still be this construct's (`if a then b` / `else
                // c`, a legacy `end` on its own line).
                let t = self.next_code();
                if Self::ends_body(self.token_at(t)) && self.closer_is_ours(t, closers)? {
                    self.skip_newlines();
                }
                break;
            }
            if matches!(self.peek(), Token::Newline) {
                // A `;`.
                let at = self.pos;
                self.skip_newlines();
                if !stmts.is_empty() && semi.is_none() && !Self::ends_body(self.peek()) {
                    semi = Some((at, opener));
                }
                continue;
            }
            if Self::ends_body(self.peek()) {
                break;
            }
            // A one-line body in a string's `{…}` hole ends with the hole,
            // which no token marks: what follows is the string's next piece
            // (a string token) or its closing quote.
            if self.interp_holes > 0
                && match self.peek() {
                    Token::InterpEnd => true,
                    Token::String(_) => !stmts.is_empty(),
                    _ => false,
                }
            {
                break;
            }
            stmts.push(self.parse_stmt()?);
        }
        self.ev_close();
        Ok(Body { stmts, semi })
    }

    /// Finish a construct whose bodies are parsed: consume its `end` when
    /// the cursor is on one (the bodies leave it there only when it is this
    /// construct's). Without an `end` the construct is closed by its layout,
    /// which a `;` in a one-line body makes ambiguous (B3): `if c then a; b`
    /// could end at the `;` or at the end of the line.
    ///
    /// In the reading of [`Parser::by_end`] the `end` is required: `head` is
    /// where the construct started and `what` names it with its article
    /// (``an `if` expression``), for the error that says so.
    pub(super) fn close_block(
        &mut self,
        head: usize,
        what: &str,
        semi: Semi,
    ) -> Result<(), String> {
        if matches!(self.peek(), Token::End) {
            self.advance();
            return Ok(());
        }
        if !self.layout {
            let start = self.token_spans.get(head).map_or(ZERO_SPAN.start, |s| s.start);
            return Err(self.error_at_current(format!(
                "{what} started at line {} column {} is unclosed; expected `end`",
                start.line, start.column
            )));
        }
        if let Some((at, opener)) = semi {
            return Err(self.error_at(
                at,
                format!(
                    "`;` after a one-line {} is ambiguous; close it with `end` or use an \
                     indented block",
                    // "the `fn` header" names where a block goes; its
                    // one-line body is a "`fn` body".
                    match opener.strip_prefix("the ").and_then(|o| o.strip_suffix(" header")) {
                        Some(keyword) => format!("{keyword} body"),
                        None => opener.to_string(),
                    }
                ),
            ));
        }
        Ok(())
    }

    /// Consume the `,` after a member of a `class` or `enum` body, on the
    /// member's line or leading the next one. False when there is none.
    pub(super) fn member_comma(&mut self) -> bool {
        if !self.layout {
            return false;
        }
        if !matches!(self.token_at(self.next_code()), Token::Comma) {
            return false;
        }
        self.skip_newlines();
        self.advance();
        true
    }

    /// Position the cursor on the next member of a `class` or `enum` body,
    /// or report the end of the body (`false`). `block` is the column the
    /// members sit at when the body is a block under the header, and `None`
    /// when it shares the header's line (`class P x, y end`).
    pub(super) fn next_member(
        &mut self,
        head: usize,
        block: Option<u32>,
        after_comma: bool,
        what: &str,
        closes: &str,
    ) -> Result<bool, String> {
        if !self.layout {
            // The reading of [`Parser::by_end`]: members to the `end`.
            if after_comma {
                self.skip_newlines();
            } else {
                self.expect_element_separator_of(&Token::End, what, Some(closes))?;
            }
            return Ok(!matches!(self.peek(), Token::End | Token::Eof));
        }
        let t = self.next_code();
        let tok = self.token_at(t).clone();
        if matches!(tok, Token::Eof) {
            return Ok(false);
        }
        if matches!(tok, Token::End) {
            let ours = !self.is_first_on_line(t) || self.end_is_ours(t, head, head)?;
            if ours {
                self.skip_newlines();
            }
            return Ok(false);
        }
        if self.is_first_on_line(t) {
            let Some(block) = block else {
                return Ok(false);
            };
            self.no_tab(t)?;
            let col = self.column_of(t);
            let indent = self.indent_of(head);
            if col > block {
                return Err(self.unexpected_indent(t, block));
            }
            if col < block {
                if col > indent {
                    return Err(self.error_at(t, partial_dedent_message(col, block, indent)));
                }
                return Ok(false);
            }
        }
        if !after_comma {
            return Err(self.error_at(
                t,
                format!("Expected ',' between {what}, or {} to close {closes}", token_desc(&Token::End)),
            ));
        }
        self.skip_newlines();
        Ok(true)
    }

    /// The column a `class` / `enum` / `match` body sits at, the cursor just
    /// past the header: `None` when the body shares the header's line.
    /// `member` says whether a token can start a member.
    pub(super) fn member_block(
        &self,
        head: usize,
        opener: &'static str,
        member: fn(&Token) -> bool,
    ) -> Result<Option<u32>, String> {
        if !self.layout || !self.at_line_break() {
            return Ok(None);
        }
        let t = self.next_code();
        let indent = self.indent_of(head);
        let col = self.column_of(t);
        self.no_tab(head)?;
        self.no_tab(t)?;
        if matches!(self.token_at(t), Token::End) {
            // An empty body closed by its `end`; the member loop takes it.
            return Ok(Some(indent + 1));
        }
        // A `when` cannot start a statement, so the arms of a `match` may
        // also sit at the column of the `match` itself, as an `else` sits
        // under its `if`. A class field or an enum variant is a bare name,
        // and has to be indented to be told from the next statement.
        let arms = matches!(self.token_at(t), Token::When);
        if member(self.token_at(t)) && (col > indent || (arms && col == indent)) {
            return Ok(Some(col));
        }
        Err(self.error_at(t, missing_block_message(opener, indent)))
    }

    /// Consume the separator between two elements of a delimited,
    /// comma-separated construct (list, argument list, record, pattern, …).
    ///
    /// Commas are **required**: two adjacent elements with nothing but
    /// whitespace between them is a parse error. Newlines around the comma are
    /// insignificant, and a trailing comma before the closing delimiter is
    /// allowed. See docs/standard-docs/syntax/commas.md.
    ///
    /// `what` names the elements for the error message ("list elements").
    pub(super) fn expect_element_separator(
        &mut self,
        close: &Token,
        what: &str,
    ) -> Result<(), String> {
        self.expect_element_separator_of(close, what, None)
    }

    /// [`Parser::expect_element_separator`] for a construct closed by a
    /// *keyword* rather than a bracket. `closes` names it ("class `Point`") so
    /// the error can say what is missing: a body that runs off the end of its
    /// declaration is a forgotten `end`, and blaming the comma alone never
    /// mentions the word the reader has to type.
    fn expect_element_separator_of(
        &mut self,
        close: &Token,
        what: &str,
        closes: Option<&str>,
    ) -> Result<(), String> {
        self.skip_newlines();
        if matches!(self.peek(), Token::Comma) {
            self.advance();
            self.skip_newlines();
            Ok(())
        } else if self.peek() == close || matches!(self.peek(), Token::Eof) {
            Ok(())
        } else {
            Err(self.error_at_current(match closes {
                Some(closes) => format!(
                    "Expected ',' between {what}, or {} to close {closes}",
                    token_desc(close)
                ),
                None => format!("Expected ',' between {what}"),
            }))
        }
    }

    /// The name of the next member of an `end`-delimited body (a class field,
    /// an enum variant). Same as [`Parser::expect_ident`] but names the two
    /// things that could legally appear here, so `class C … <no end>` says so
    /// instead of "Expected identifier, got Let".
    pub(super) fn expect_member_name(
        &mut self,
        what: &str,
        closes: &str,
    ) -> Result<String, String> {
        if let Token::Ident(_) = self.peek() {
            return self.expect_ident();
        }
        let got = self.peek().clone();
        Err(self.error_at_current(format!(
            "Expected {what} or {} to close {closes}, got {}",
            token_desc(&Token::End),
            token_desc(&got)
        )))
    }

    /// Reject a comma where an element is expected — a leading comma (`[,1]`),
    /// a doubled one (`f(1,,2)`), or a stray one after the separator was already
    /// consumed. Naming the construct beats the bare "Unexpected token: Comma"
    /// that `parse_primary` would otherwise produce.
    pub(super) fn expect_element_start(&mut self, what: &str) -> Result<(), String> {
        if matches!(self.peek(), Token::Comma) {
            return Err(self.error_at_current(format!("Expected {what}, got ','")));
        }
        Ok(())
    }
}

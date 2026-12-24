use crate::ast::*;
use crate::cst::{Checkpoint, Event, EventBuilder, SyntaxKind};
use crate::lexer::Token;
use crate::source_map::{SourceSpan, ZERO_SPAN};

mod expr;
mod layout;
mod messages;
mod stmt;

pub(crate) use messages::{
    at_rebind_removed_message, config_let_removed_message, keyed_state_removed_message, token_desc,
};

/// The word that opens a `class` declaration. Contextual rather than a
/// reserved keyword: making it a hard keyword would break `class` as an
/// ordinary identifier and, more sharply, the JSX attribute `<div class="x">`.
/// Listed in [`crate::lexer::CONTEXTUAL_KEYWORDS`] so editor tooling still
/// highlights it.
pub const CLASS_KEYWORD: &str = "class";

/// The word of the removed `config let` declaration. `config` is an ordinary
/// identifier; the parser looks at it only to say, where `config let` is
/// written, that the form was removed ([`config_let_removed_message`]).
const REMOVED_CONFIG_MODIFIER: &str = "config";
/// The annotation `const(e)`: the `const` keyword read as the name of the
/// builtin, which it is whenever a `(` follows it.
pub const CONST_ANNOTATION: &str = "const";

/// The contextual `key` clause of a `for` header (`for t in tasks key t.id
/// do`), only recognized directly after the iterable so it stays usable as an
/// identifier. Listed in [`crate::lexer::CONTEXTUAL_KEYWORDS`].
pub const KEY_KEYWORD: &str = "key";

/// The keyword a binding statement is written with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LetKeyword {
    Let,
    Var,
    Const,
}

impl LetKeyword {
    fn text(self) -> &'static str {
        match self {
            LetKeyword::Let => "let",
            LetKeyword::Var => "var",
            LetKeyword::Const => "const",
        }
    }
}

/// The contextual keyword that opens a native interface declaration
/// (`native fn name(...)`): a keyword only directly before `fn`.
pub const NATIVE_KEYWORD: &str = "native";

/// The contextual keyword that opens a test block (`test "title" do … end`):
/// a keyword only at the start of a statement, directly before a string.
pub use crate::ast::TEST_KEYWORD;

/// How a token is spelled in a diagnostic: the source text a reader would
/// recognize (`','`, `']'`, `` `end` ``), never the Rust variant name. Parse
/// errors used to leak `Debug` output — "Expected RBracket, got Comma" names
/// two things that appear nowhere in the program.
/// Exhaustive by construction: every arm is listed, so adding a [`Token`]
/// variant is a compile error here rather than a mystery message at runtime.
/// Keywords read best in backticks, punctuation in quotes.
/// The text of a bare import path whose first token is `tokens[start]` —
/// segments (`.`, `..`, a name, a keyword) joined by `/` — and the index of
/// the token after it. Reads `.` and `..` anywhere, which the parser rejects
/// past the start, so a rejected path can be quoted back and collapsed
/// ([`crate::ast::normalized_relative_import`]). `None` when no segment starts
/// there.
pub(crate) fn bare_import_path_text(tokens: &[Token], start: usize) -> Option<(String, usize)> {
    let mut path = String::new();
    let mut i = start;
    loop {
        let segment = match tokens.get(i)? {
            Token::Dot => ".",
            Token::DotDot => "..",
            Token::Ident(name) => name.as_str(),
            tok => crate::lexer::keyword_text(tok)?,
        };
        path.push_str(segment);
        i += 1;
        if !matches!(tokens.get(i), Some(Token::Slash)) {
            return Some((path, i));
        }
        path.push('/');
        i += 1;
    }
}

pub struct Parser {
    tokens: Vec<Token>,
    token_spans: Vec<SourceSpan>,
    pos: usize,
    /// The file's `@module_doc(…)`, once parsed ([`Parser::module_doc`]).
    module_doc: Option<crate::ast::Doc>,
    /// CST event stream, recorded alongside AST construction. The tree built
    /// from it is the authoritative parse artifact (see
    /// [`crate::cst::parse_source`]); read it back with [`Parser::cst_events`]
    /// after `parse_program` succeeds (on error the stream may be unbalanced).
    events: EventBuilder,
    /// Set when a `?.` was consumed immediately before a `[` — the `a?.[i]`
    /// index spelling. The bracket arm of `parse_postfix` takes it back and
    /// wraps the access it just built.
    pending_optional: bool,
    /// Token position just past the most recent arrow lambda
    /// (`fn(x) -> expr`). An `end` found there is the arrow lambda's
    /// block-form habit, and the error says so (see [`Parser::error_hint`]).
    arrow_lambda_end: Option<usize>,
    /// Token position of the latest `end` that directly follows the closing
    /// `end` of a chain written with `else if`. Source from before `else if`
    /// was one token nested the `if` in the `else` and closed both
    /// (`else if … end end`); read as a chain, the second `end` is one too
    /// many, and the error for an unexpected `end` says so (see
    /// [`Parser::error_hint`]).
    else_if_second_end: Option<usize>,
    /// The titles of the test blocks parsed so far, in source order. A
    /// block's position here names its function ([`crate::ast::test_fn_name`]),
    /// and a title written twice is an error.
    test_titles: Vec<String>,
    /// True while [`Parser::parse_program`] is about to parse a statement of
    /// the file's top level — the only place a test block may be written.
    at_top_level: bool,
    /// Whether each token is the first on its line
    /// ([`crate::lexer::first_on_line`]). Layout is measured at these tokens
    /// only.
    first_on_line: Vec<bool>,
    /// For each token, the column of the first token of its line: the
    /// *indent* of the line. A token after a string that spans lines carries
    /// the indent of the line the string began on.
    line_indent: Vec<u32>,
    /// For each token, how many `(`, `[` and `{` are open in front of it. An
    /// `end` on a line of its own can only close a construct that began at
    /// its own depth.
    depth: Vec<u32>,
    /// The constructs whose bodies are being parsed, outermost first. An
    /// `end` on its own line that sits left of the innermost one is checked
    /// against the rest (see [`Parser::end_is_ours`]).
    open: Vec<OpenBlock>,
    /// How many string interpolation holes (`"… {here} …"`) enclose the
    /// cursor.
    interp_holes: usize,
    /// Whether indentation delimits blocks. Off only in the reading of
    /// [`Parser::by_end`].
    layout: bool,
    /// For each token, whether the indentation of its line holds a tab
    /// ([`Parser::with_tab_indentation`]). Empty when the caller did not
    /// say, which reads every line as indented with spaces.
    tab_line: Vec<bool>,
    /// The index of the first token that is not a line break.
    first_code: usize,
    /// Set for the second reading of [`Parser::parse_program`]: the column
    /// the first line is read at.
    first_line_margin: Option<u32>,
    /// For each token, the column it is measured at: its own, unless the
    /// caller said otherwise ([`Parser::with_layout_columns`]).
    columns: Vec<u32>,
}

/// A construct with a body, while that body is being parsed.
#[derive(Debug, Clone, Copy)]
struct OpenBlock {
    /// The token the construct starts at (`if`, `for`, `fn`, `match`, …). The
    /// indent of its line is the construct's *statement indent*: the column
    /// its `end` must sit at, and the column its body must be indented past.
    head: usize,
    /// The keyword a diagnostic names it by.
    name: &'static str,
}

/// Which closing keywords a body may stop at, and whose they are.
#[derive(Debug, Clone, Copy)]
enum Closers {
    /// The body of the construct that starts at `head`: an `end` closes that
    /// construct, and with `or_else` an `else` / `else if` continues it.
    /// `clause` is the keyword the body's own clause starts at (the `if`,
    /// an `else if`, the `else`).
    Own { head: usize, clause: usize, or_else: bool },
    /// The body of a `when … ->` arm of the `match` that starts at `head`:
    /// the next `when` and the `end` belong to the match. `arm_col` is the
    /// column its arms sit at when they are on lines of their own under the
    /// header, and `None` when the first arm shares the header's line.
    Arm { head: usize, arm_col: Option<u32> },
}

/// A `;` that separated two statements of a one-line body: where it is, and
/// the opener of that body. An error when the construct is not closed by an
/// `end` (rule 3 of docs/standard-docs/syntax/indentation.md).
type Semi = Option<(usize, &'static str)>;

/// A parsed body.
struct Body {
    stmts: Vec<Stmt>,
    semi: Semi,
}

impl Parser {
    pub fn new(tokens: Vec<Token>, token_spans: Vec<SourceSpan>) -> Self {
        let first_on_line = crate::lexer::first_on_line(&tokens, &token_spans);
        let first_code = tokens
            .iter()
            .position(|t| !matches!(t, Token::Newline))
            .unwrap_or(tokens.len());
        let columns: Vec<u32> = token_spans.iter().map(|s| s.start.column).collect();
        let line_indent = Self::line_indents(&first_on_line, &columns);
        let mut depth = Vec::with_capacity(tokens.len());
        let mut open = 0u32;
        for tok in tokens.iter() {
            if matches!(tok, Token::RParen | Token::RBracket | Token::RBrace) {
                open = open.saturating_sub(1);
            }
            depth.push(open);
            if matches!(tok, Token::LParen | Token::LBracket | Token::LBrace) {
                open += 1;
            }
        }
        Self {
            tokens,
            token_spans,
            pos: 0,
            module_doc: None,
            events: EventBuilder::new(),
            pending_optional: false,
            arrow_lambda_end: None,
            else_if_second_end: None,
            test_titles: Vec::new(),
            at_top_level: false,
            first_on_line,
            line_indent,
            depth,
            open: Vec::new(),
            interp_holes: 0,
            layout: true,
            tab_line: Vec::new(),
            first_code,
            first_line_margin: None,
            columns,
        }
    }

    /// For each token, the column of the first token of its line.
    fn line_indents(first_on_line: &[bool], columns: &[u32]) -> Vec<u32> {
        let mut indent = 1u32;
        first_on_line
            .iter()
            .zip(columns)
            .map(|(&first, &column)| {
                if first {
                    indent = column;
                }
                indent
            })
            .collect()
    }

    /// Tell the parser the column each token is measured at:
    /// [`crate::lexer::Lexer::token_layout_column`], parallel to the tokens.
    /// It differs from a token's own column only for the first token of a
    /// line that starts with a `/* … */` comment, which is measured where
    /// the comment starts: comments play no part in layout (B15), and
    /// `/* note */ step()` is a line indented to its comment. A parser not
    /// told measures every token where it starts.
    pub fn with_layout_columns(mut self, columns: &[u32]) -> Self {
        if columns.len() == self.tokens.len() {
            self.columns = columns.to_vec();
            self.line_indent = Self::line_indents(&self.first_on_line, &self.columns);
        }
        self
    }

    /// Tell the parser which lines are indented with a tab:
    /// [`crate::lexer::Lexer::token_tab_indented`], parallel to the tokens.
    /// A block is measured in columns and a tab has no agreed width, so a
    /// line whose indentation holds one is an error wherever its column
    /// decides something (B11): the statements of a block, an `end` or an
    /// `else` on a line of its own, the line that opens a block. A line that
    /// only continues a bracket or an expression may hold what it likes.
    pub fn with_tab_indentation(mut self, tab_indented: &[bool]) -> Self {
        let mut on_line = false;
        self.tab_line = (0..self.tokens.len())
            .map(|i| {
                if self.first_on_line[i] {
                    on_line = tab_indented.get(i).copied().unwrap_or(false);
                }
                on_line
            })
            .collect();
        self
    }

    /// Read the source the way it was read before indentation delimited
    /// blocks: every block runs to its `end`, which is required, and columns
    /// mean nothing. For the tools that repair source written that way
    /// whose indentation disagrees with its `end`s (`petal fmt`, which
    /// derives the indentation from the `end`s, and `petal migrate`).
    /// Nothing compiles this parse: for source both readings accept, they are
    /// the same parse (docs/standard-docs/syntax/indentation.md).
    pub fn by_end(mut self) -> Self {
        self.layout = false;
        self
    }

    /// A parser over everything `lexer` read, measuring layout the way the
    /// loader does: [`Parser::with_tab_indentation`] and
    /// [`Parser::with_layout_columns`] from the lexer's tables.
    pub fn from_lexer(lexer: &crate::lexer::Lexer) -> Self {
        Parser::new(lexer.tokens.clone(), lexer.token_spans.clone())
            .with_tab_indentation(&lexer.token_tab_indented)
            .with_layout_columns(&lexer.token_layout_column)
    }

    /// The tokens and their spans, given back when parsing is done.
    pub fn into_tokens(self) -> (Vec<Token>, Vec<SourceSpan>) {
        (self.tokens, self.token_spans)
    }

    /// The CST events recorded so far.
    pub fn cst_events(&self) -> &[Event] {
        self.events.events()
    }

    /// The file's `@module_doc(…)`, after [`Parser::parse_program`]
    /// succeeds: it documents the file and is not one of its statements.
    pub fn module_doc(&self) -> Option<&crate::ast::Doc> {
        self.module_doc.as_ref()
    }

    // ---- CST event recording ----

    fn ev_open(&mut self, kind: SyntaxKind) {
        self.events.open(kind);
    }

    fn ev_close(&mut self) {
        self.events.close();
    }

    fn ev_checkpoint(&self) -> Checkpoint {
        self.events.checkpoint()
    }

    fn ev_wrap(&mut self, cp: Checkpoint, kind: SyntaxKind) {
        self.events.wrap(cp, kind);
    }

    pub fn parse_program(&mut self) -> Result<Vec<Stmt>, String> {
        let first = match self.parse_program_once() {
            Ok(stmts) => return Ok(stmts),
            Err(e) => e,
        };
        // Source held in a host-language string often starts at the opening
        // quote, with every later line indented to the host code:
        //
        //     run("import vec2
        //          let v = vec3(1, 2, 3)
        //          print(v)")
        //
        // Read as written, the second line is an unexpected indent. When
        // every later line sits right of the first, the first line is read
        // as sitting at their margin instead. At most one of the two
        // readings parses: the first line either opens a block (and the
        // lines under it are that block) or does not.
        let Some(margin) = self.hosted_margin() else {
            return Err(first);
        };
        self.restart();
        self.first_line_margin = Some(margin);
        // Everything up to the next line start hangs off the first line.
        for i in self.first_code..self.tokens.len() {
            if i > self.first_code && self.first_on_line[i] {
                break;
            }
            self.line_indent[i] = margin;
        }
        self.parse_program_once().map_err(|second| {
            // Report the reading that got further.
            let line_of = |e: &str| {
                e.rfind("[line ")
                    .and_then(|at| e[at + 6..].split(',').next()?.parse::<u32>().ok())
                    .unwrap_or(0)
            };
            if line_of(&second) > line_of(&first) { second } else { first }
        })
    }

    /// The column the first line is read at when the source looks like a
    /// host-language string that starts at its quote (see
    /// [`Parser::parse_program`]): the leftmost column a later line starts
    /// at, when that is right of the first token's. `None` otherwise.
    fn hosted_margin(&self) -> Option<u32> {
        if !self.layout || self.first_line_margin.is_some() {
            return None;
        }
        let first = *self.columns.get(self.first_code)?;
        let later = (self.first_code + 1..self.tokens.len())
            .filter(|&i| self.first_on_line[i])
            .map(|i| self.columns[i])
            .min()?;
        (later > first).then_some(later)
    }

    /// Back to the first token, for a second reading of the same tokens.
    fn restart(&mut self) {
        self.pos = 0;
        self.module_doc = None;
        self.events = EventBuilder::new();
        self.pending_optional = false;
        self.arrow_lambda_end = None;
        self.else_if_second_end = None;
        self.test_titles.clear();
        self.at_top_level = false;
        self.open.clear();
        self.interp_holes = 0;
    }

    fn parse_program_once(&mut self) -> Result<Vec<Stmt>, String> {
        let mut stmts = Vec::new();
        self.skip_newlines();
        // The first statement's column is the program's left margin, so a
        // snippet indented as a whole (in a host-language string, a Markdown
        // fence, a paste) reads as it would at column 1.
        let margin = self.column_of(self.pos);
        while !self.is_at_end() {
            let stmt_pos = self.pos;
            if self.layout && self.is_first_on_line(stmt_pos) {
                self.no_tab(stmt_pos)?;
                let col = self.column_of(stmt_pos);
                if col > margin {
                    return Err(self.unexpected_indent(stmt_pos, margin));
                }
                if col < margin {
                    return Err(self.error_at(
                        stmt_pos,
                        format!(
                            "this line is indented less than the first line of the program \
                             (column {col}, and the program starts at column {margin}): \
                             top-level statements share one left margin"
                        ),
                    ));
                }
            }
            if self.starts_module_doc() {
                self.parse_module_doc(stmts.is_empty())?;
                self.skip_newlines();
                continue;
            }
            self.at_top_level = true;
            let stmt = self.parse_stmt()?;
            // Imports must come before any other statement: resolution runs
            // strictly ahead of the declaration prescan, and execution order
            // (modules first, importer after) stays obvious.
            if matches!(stmt.kind, StmtKind::Import(_))
                && stmts
                    .iter()
                    .any(|s: &Stmt| !matches!(s.kind, StmtKind::Import(_)))
            {
                return Err(self.error_at(
                    stmt_pos,
                    "import statements must appear before any other statement".to_string(),
                ));
            }
            stmts.push(stmt);
            self.skip_newlines();
        }
        Ok(stmts)
    }

    fn peek(&self) -> &Token {
        if self.pos < self.tokens.len() {
            &self.tokens[self.pos]
        } else {
            &Token::Eof
        }
    }

    /// The token `n` places past the cursor (`peek_at(0)` == [`peek`](Self::peek)).
    fn peek_at(&self, n: usize) -> &Token {
        self.tokens.get(self.pos + n).unwrap_or(&Token::Eof)
    }

    fn advance(&mut self) -> Token {
        let tok = self.tokens[self.pos].clone();
        self.pos += 1;
        self.events.token();
        tok
    }

    fn expect(&mut self, expected: &Token) -> Result<(), String> {
        if self.peek() == expected {
            self.advance();
            Ok(())
        } else {
            let got = self.peek().clone();
            let msg = match (expected, &got) {
                (Token::Arrow, Token::Assign) => {
                    "Expected '->' but got '=' — use '->' for match arms, not '=>'".to_string()
                }
                (Token::RBrace, Token::Eof) => "Missing closing '}'".to_string(),
                (Token::RParen, Token::Eof) => "Missing closing ')'".to_string(),
                (Token::RBracket, Token::Eof) => "Missing closing ']'".to_string(),
                _ => {
                    format!(
                        "Expected {}, got {}",
                        token_desc(expected),
                        token_desc(&got)
                    )
                }
            };
            Err(self.error_at_current(msg))
        }
    }

    /// After the `=` (or `op=`) of a binding or an assignment that ends its
    /// line: the value may start on the next line of code when that line is
    /// indented further than the statement's (docs/standard-docs/syntax/line-continuation.md).
    /// It is one expression, not a block. A next line that is not indented
    /// further is a new statement, so the value is missing.
    fn continue_after_assign(&mut self, stmt_start: usize) -> Result<(), String> {
        if !matches!(self.peek(), Token::Newline | Token::Eof) {
            return Ok(());
        }
        let next = self.next_code();
        if !matches!(self.token_at(next), Token::Eof)
            && self.is_first_on_line(next)
            && self.column_of(next) > self.indent_of(stmt_start)
        {
            self.no_tab(next)?;
            while self.pos < next {
                self.advance();
            }
            return Ok(());
        }
        Err(self.error_at_current(
            "the value after `=` is missing: write it on the same line as the `=`, or on \
             the next line indented further than this one"
                .to_string(),
        ))
    }

    /// The `=` of a declaration is missing (`let x`, `var x`, `state x` with no
    /// initializer). Every declaration form requires one, so name the mistake
    /// instead of the token the generic `expect` stopped on.
    fn expect_initializer(&mut self, keyword: &str, name: &str) -> Result<(), String> {
        if matches!(self.peek(), Token::Assign) {
            return self.expect(&Token::Assign);
        }
        Err(self.error_at_current(format!(
            "`{keyword} {name}` needs an initializer; write `{keyword} {name} = ...`"
        )))
    }

    /// The `=` of a `set` is missing (`set x`). Not a missing initializer —
    /// `set` declares nothing — but a write with nothing to write, so it gets
    /// its own wording. Field and index targets are not re-serialized; only a
    /// plain name is echoed back.
    fn expect_set_value(&mut self, target: &Expr) -> Result<(), String> {
        if matches!(self.peek(), Token::Assign) {
            return self.expect(&Token::Assign);
        }
        let msg = match &target.kind {
            ExprKind::Ident(name) => {
                format!("`set {name}` needs a value; write `set {name} = ...`")
            }
            _ => "`set` needs a value; write `set <target> = ...`".to_string(),
        };
        Err(self.error_at_current(msg))
    }

    fn is_at_end(&self) -> bool {
        matches!(self.peek(), Token::Eof)
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek(), Token::Newline) {
            self.advance();
        }
    }

    /// Is the next token one of `ops`, allowing line breaks in front of it?
    ///
    /// A line that *begins* with a binary operator continues the expression on
    /// the previous line:
    ///
    /// ```text
    /// let total = base
    ///   + bonus
    ///   * multiplier
    /// ```
    ///
    /// None of these operators can begin a statement, so a line break before
    /// one is never a statement boundary — with the single exception of `-`
    /// (unary negation), which is why the leading-operator rule skips it: a
    /// line starting with `-` keeps meaning a fresh negated expression. Break
    /// after the `-` instead (`a -` / `b`), which every operator already
    /// supports.
    ///
    /// Line breaks are consumed only when the operator actually matches, so the
    /// precedence cascade still unwinds to whichever level owns the operator.
    fn at_binary_op(&mut self, ops: &[Token]) -> bool {
        if ops.contains(self.peek()) {
            return true;
        }
        if !matches!(self.peek(), Token::Newline) {
            return false;
        }
        let mut i = self.pos;
        while matches!(self.tokens.get(i), Some(Token::Newline)) {
            i += 1;
        }
        match self.tokens.get(i) {
            Some(tok) if Self::continues_line(tok) && ops.contains(tok) => {
                while self.pos < i {
                    self.advance();
                }
                true
            }
            _ => false,
        }
    }

    /// Operators that may open a continuation line. Everything binary except
    /// `-` (unary negation) and `<` (which also opens a JSX tag).
    fn continues_line(tok: &Token) -> bool {
        matches!(
            tok,
            Token::Plus
                | Token::Star
                | Token::Slash
                | Token::Percent
                | Token::PlusPlus
                | Token::Eq
                | Token::Ne
                | Token::Le
                | Token::Gt
                | Token::Ge
                | Token::And
                | Token::Or
                | Token::DoubleQuestion
                | Token::Pipe
                | Token::Bar
        )
    }

    /// Can this token begin a statement? Tokens that cannot (a closing
    /// delimiter, a separator, a keyword that only ever continues a construct)
    /// end a block instead of being fed to `parse_stmt`: the closing bracket
    /// of a call ends a block lambda written in it, and otherwise the
    /// *enclosing* construct reports what is unfinished. See
    /// [`Parser::ends_body`].
    fn can_start_stmt(tok: &Token) -> bool {
        !matches!(
            tok,
            Token::Eof
                | Token::Comma
                | Token::Colon
                | Token::RParen
                | Token::RBracket
                | Token::RBrace
                | Token::Arrow
                | Token::Then
                | Token::Do
                | Token::In
                | Token::Pipe
                | Token::Bar
        )
    }

    /// Get the span of the token at position - 1 (the last consumed token).
    fn prev_span(&self) -> SourceSpan {
        if self.pos > 0 && self.pos - 1 < self.token_spans.len() {
            self.token_spans[self.pos - 1]
        } else {
            ZERO_SPAN
        }
    }

    /// Create a span from start_pos (token index) to the last consumed token.
    fn span_from(&self, start_pos: usize) -> SourceSpan {
        let (start, file) = if start_pos < self.token_spans.len() {
            let s = self.token_spans[start_pos];
            (s.start, s.file)
        } else {
            (ZERO_SPAN.start, ZERO_SPAN.file)
        };
        let end = self.prev_span().end;
        SourceSpan { start, end, file }
    }

    /// Helper to create an Expr with a span from start_pos to the last consumed token.
    fn mk_expr(&self, kind: ExprKind, start_pos: usize) -> Expr {
        Expr {
            kind,
            span: self.span_from(start_pos),
        }
    }

    /// Helper to create a Stmt with a span from start_pos to the last consumed token.
    fn mk_stmt(&self, kind: StmtKind, start_pos: usize) -> Stmt {
        Stmt {
            kind,
            span: self.span_from(start_pos),
            exported: false,
            test: None,
            doc: None,
        }
    }

    fn expect_ident(&mut self) -> Result<String, String> {
        let pos = self.pos;
        match self.advance() {
            Token::Ident(name) => Ok(name),
            other => {
                let mut msg = format!("Expected an identifier, got {}", token_desc(&other));
                if let Some(note) = self.reserved_word_note(&other) {
                    msg.push_str(" — ");
                    msg.push_str(&note);
                }
                Err(self.error_at(pos, msg))
            }
        }
    }

    /// Read a type name in type position (after `:` or `->`). Accepts a plain
    /// identifier, plus the two type-vocabulary names that lex as keywords
    /// (`nil` → [`Token::Nil`], `enum` → [`Token::Enum`]). Without this, the
    /// documented `nil`/`enum` annotations would hit a hard "Expected identifier"
    /// parse error even though the checker recognizes them (see
    /// docs/internals/type-checker.md §2 grammar).
    /// A member name: an identifier, or any keyword. Used where a *name* is
    /// the only thing that can appear — a record key (`{when: 3}`, `{end: 1}`)
    /// and a field access (`r.when`). No keyword is ambiguous in either spot,
    /// and reserving the whole keyword set as field names is a papercut that
    /// costs a program its most natural word.
    fn expect_field_name(&mut self) -> Result<String, String> {
        if let Some(kw) = crate::lexer::keyword_text(self.peek()) {
            self.advance();
            return Ok(kw.to_string());
        }
        self.expect_ident()
    }

    fn expect_type_name(&mut self) -> Result<String, String> {
        let pos = self.pos;
        let mut name = match self.advance() {
            Token::Ident(name) => name,
            Token::Nil => "nil".to_string(),
            Token::Enum => "enum".to_string(),
            other => {
                return Err(self.error_at(
                    pos,
                    format!("Expected a type name, got {}", token_desc(&other)),
                ));
            }
        };
        // `sh.Circle`: a class or enum another module exports, named through
        // the qualifier its import binds (docs/standard-docs/modules/exporting.md).
        // One qualifier only; the name is kept joined, as written,
        // and resolved against the file's imports by the class table.
        if !name.ends_with('?')
            && matches!(self.peek(), Token::Dot)
            && matches!(self.peek_at(1), Token::Ident(_))
        {
            self.advance(); // '.'
            if let Token::Ident(member) = self.advance() {
                name = format!("{name}.{member}");
            }
        }
        // A type is a single bare name; `list<int>` and friends are not a thing
        // (type-checker.md §1). Nothing valid follows a type name with
        // `<`, so claim the token and say what is actually wrong — otherwise the
        // mistake surfaces as whatever the *next* construct complains about,
        // which differs by position (a missing initializer for `let`/`state`, a
        // missing comma in a param list, and an unclosed JSX element for a
        // return type, since `<int>` lexes as a tag).
        // `int??` lexes as `int` then `??`: one `?` is the whole nullable
        // spelling (docs/standard-docs/language-guide/types.md), and nothing valid
        // follows a type name with `??`, `??=` or `?.`.
        if matches!(
            self.peek(),
            Token::DoubleQuestion | Token::CoalesceAssign | Token::QuestionDot
        ) {
            return Err(self.error_at(
                self.pos,
                format!(
                    "a type takes at most one `?`: write `{}?` for \"a `{}` or nil\" \
                     (see docs/standard-docs/language-guide/types.md#type-annotations)",
                    name.trim_end_matches('?'),
                    name.trim_end_matches('?')
                ),
            ));
        }
        if matches!(self.peek(), Token::Lt | Token::JsxOpenStart) {
            return Err(self.error_at(
                self.pos,
                format!(
                    "parameterized types are not supported; write `{name}` on its own \
                     (see docs/standard-docs/language-guide/types.md#type-annotations)"
                ),
            ));
        }
        Ok(name)
    }
}

/// Parse a hex color string (without its sigil) into (field_name, value) pairs.
/// Supports #rgb, #rgba, #rrggbb, #rrggbbaa formats.
/// Shared with `crate::cst_project` so the CST projection can't drift.
pub(crate) fn parse_color_hex(hex: &str) -> Vec<(&'static str, i64)> {
    let expand = |c: u8| -> i64 {
        let v = if c.is_ascii_digit() {
            c - b'0'
        } else {
            (c.to_ascii_lowercase() - b'a') + 10
        };
        (v as i64) * 17 // e.g. 0xf -> 255, 0x8 -> 136
    };
    let parse2 = |hi: u8, lo: u8| -> i64 {
        let h = if hi.is_ascii_digit() {
            hi - b'0'
        } else {
            (hi.to_ascii_lowercase() - b'a') + 10
        };
        let l = if lo.is_ascii_digit() {
            lo - b'0'
        } else {
            (lo.to_ascii_lowercase() - b'a') + 10
        };
        (h as i64) * 16 + (l as i64)
    };
    let b = hex.as_bytes();
    match b.len() {
        3 => vec![
            ("r", expand(b[0])),
            ("g", expand(b[1])),
            ("b", expand(b[2])),
        ],
        4 => vec![
            ("r", expand(b[0])),
            ("g", expand(b[1])),
            ("b", expand(b[2])),
            ("a", expand(b[3])),
        ],
        6 => vec![
            ("r", parse2(b[0], b[1])),
            ("g", parse2(b[2], b[3])),
            ("b", parse2(b[4], b[5])),
        ],
        8 => vec![
            ("r", parse2(b[0], b[1])),
            ("g", parse2(b[2], b[3])),
            ("b", parse2(b[4], b[5])),
            ("a", parse2(b[6], b[7])),
        ],
        _ => unreachable!("lexer validates hex length"),
    }
}

/// A pattern that opens with an identifier, from its dotted `path` and the
/// field patterns in its parens, if it has any. `Kind.park`, `mod.Kind.park`
/// and anything with parens is a variant, named through its enum; a lone
/// identifier is a binding.
///
/// Shared by the parser and the CST projection, which must agree.
pub(crate) fn pattern_from_path(path: Vec<String>, fields: Option<Vec<Pattern>>) -> Pattern {
    match fields {
        None if path.len() == 1 => Pattern::Variable(path.concat()),
        fields => Pattern::Variant {
            name: path.join("."),
            fields: fields.unwrap_or_default(),
        },
    }
}

/// Rewrite the *root* identifier of a `set` target into an explicit cell read.
///
/// A `set` target is rooted at a `var` by definition, so the read half of a
/// compound `set` is a cell read: `set p.hp -= n` is `set p.hp = get p.hp - n`,
/// where the dereference happens at `p` and the field access applies to the
/// contents. Anything that is not rooted at a plain name is returned unchanged
/// and the write-keyword check reports it.
///
/// Shared with `crate::cst_project` so the CST projection can't drift.
pub(crate) fn cell_get_at_root(expr: Expr) -> Expr {
    let span = expr.span;
    match expr.kind {
        ExprKind::Ident(name) => Expr {
            kind: ExprKind::CellGet(name),
            span,
        },
        ExprKind::FieldAccess { object, field } => Expr {
            kind: ExprKind::FieldAccess {
                object: Box::new(cell_get_at_root(*object)),
                field,
            },
            span,
        },
        ExprKind::IndexAccess { object, index } => Expr {
            kind: ExprKind::IndexAccess {
                object: Box::new(cell_get_at_root(*object)),
                index,
            },
            span,
        },
        other => Expr { kind: other, span },
    }
}

/// Shared with `crate::cst_project` so the CST projection can't drift.
pub(crate) fn expr_to_assign_target(expr: Expr) -> Result<AssignTarget, String> {
    let span = expr.span;
    match expr.kind {
        ExprKind::Ident(name) => Ok(AssignTarget::Name(name)),
        ExprKind::FieldAccess { object, field } => Ok(AssignTarget::Field(object, field)),
        ExprKind::IndexAccess { object, index } => Ok(AssignTarget::Index(object, index)),
        _ => {
            if span.start.line > 0 {
                Err(format!(
                    "Invalid assignment target [line {}, column {}]",
                    span.start.line, span.start.column
                ))
            } else {
                Err("Invalid assignment target".to_string())
            }
        }
    }
}

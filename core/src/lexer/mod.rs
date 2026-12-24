#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    // Literals
    Int(i64),
    Float(f64),
    String(String),
    True,
    False,
    Nil,

    // Identifiers and keywords
    Ident(String),
    Let,
    /// `const NAME = expr` — a `let` whose value must be static (see
    /// `docs/standard-docs/language-guide/index.md`, Constants).
    Const,
    Var,
    Set,
    Get,
    Fn,
    If,
    Else,
    For,
    In,
    While,
    Match,
    Return,
    Break,
    Continue,
    State,
    /// `memo` — a content-keyed cache declaration, `memo(key) name = init`.
    Memo,
    Enum,
    End,
    Then,
    Do,
    /// `elsif` — the old spelling of [`Token::ElseIf`]. It parses to the same
    /// chain; the check warns about it ([`crate::migrate::elsif_warnings`])
    /// and `petal migrate` rewrites it (`elsif-to-else-if`).
    Elsif,
    /// `else if` — `else` and `if` on one line with only spaces or tabs
    /// between them, merged into one token whose span covers both words (its
    /// text is the source as written). It continues an `if` chain exactly as
    /// `elsif` did. `else` at the end of a line with `if` on the next is not
    /// merged: that is an `else` block holding an `if`. See
    /// [`Lexer::read_identifier`].
    ElseIf,
    When,
    Import,
    /// `pub` — the export modifier.
    Pub,
    /// `export` — the deprecated spelling of [`Token::Pub`]. It parses to the
    /// same declarations; `petal lint` reports it (`old-syntax`) and
    /// `petal migrate` rewrites it (`export-to-pub`).
    Export,

    // Operators
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    PlusPlus,       // ++
    Eq,             // ==
    Ne,             // !=
    Lt,             // <
    Le,             // <=
    Gt,             // >
    Ge,             // >=
    And,            // &&
    Or,             // ||
    DoubleQuestion, // ??
    QuestionDot,    // ?. (optional field/index access)
    Bang,           // !
    Assign,         // =
    PlusAssign,     // +=
    MinusAssign,    // -=
    StarAssign,     // *=
    SlashAssign,    // /=
    PercentAssign,  // %=
    ConcatAssign,   // ++=
    CoalesceAssign, // ??=

    // Delimiters
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Dot,
    Colon,
    At,        // @ — reserved for annotations; no expression uses it (parse::at_rebind_removed_message)
    Pipe,      // |>
    Bar,       // | — separates the alternatives of an or-pattern
    Arrow,     // ->
    DotDot,    // ..
    DotDotDot, // ...

    // String interpolation
    InterpStart, // signals start of interpolation expression
    InterpEnd,   // signals end of interpolation expression

    // JSX
    JsxOpenStart,       // `<` that starts an opening tag (immediately followed by ident)
    JsxTagName(String), // tag name identifier
    JsxSelfClose,       // `/>`
    JsxCloseStart,      // `</`
    JsxText(String),    // text content between tags

    // Color literal (:rgb, :rgba, :rrggbb, :rrggbbaa; `#rgb` is the removed
    // spelling, read only by `Lexer::legacy`). The payload is the hex digits,
    // without the sigil.
    Color(String),

    // Special
    Newline,
    Eof,
}

impl Token {
    /// The variant name (`"Let"`, `"Ident"`, …) as printed by the
    /// `show tokens` dumps (docs/internals/cli-json.md). Deliberately an exhaustive match:
    /// adding a `Token` variant fails to compile here instead of silently
    /// going missing from the dumps.
    pub fn kind_name(&self) -> &'static str {
        match self {
            Token::Int(_) => "Int",
            Token::Float(_) => "Float",
            Token::String(_) => "String",
            Token::True => "True",
            Token::False => "False",
            Token::Nil => "Nil",
            Token::Ident(_) => "Ident",
            Token::Let => "Let",
            Token::Const => "Const",
            Token::Var => "Var",
            Token::Set => "Set",
            Token::Get => "Get",
            Token::Fn => "Fn",
            Token::If => "If",
            Token::Else => "Else",
            Token::For => "For",
            Token::In => "In",
            Token::While => "While",
            Token::Match => "Match",
            Token::Return => "Return",
            Token::Break => "Break",
            Token::Continue => "Continue",
            Token::State => "State",
            Token::Memo => "Memo",
            Token::Enum => "Enum",
            Token::End => "End",
            Token::Then => "Then",
            Token::Do => "Do",
            Token::Elsif => "Elsif",
            Token::ElseIf => "ElseIf",
            Token::When => "When",
            Token::Import => "Import",
            Token::Pub => "Pub",
            Token::Export => "Export",
            Token::Plus => "Plus",
            Token::Minus => "Minus",
            Token::Star => "Star",
            Token::Slash => "Slash",
            Token::Percent => "Percent",
            Token::PlusPlus => "PlusPlus",
            Token::Eq => "Eq",
            Token::Ne => "Ne",
            Token::Lt => "Lt",
            Token::Le => "Le",
            Token::Gt => "Gt",
            Token::Ge => "Ge",
            Token::And => "And",
            Token::Or => "Or",
            Token::DoubleQuestion => "DoubleQuestion",
            Token::QuestionDot => "QuestionDot",
            Token::Bang => "Bang",
            Token::Assign => "Assign",
            Token::PlusAssign => "PlusAssign",
            Token::MinusAssign => "MinusAssign",
            Token::StarAssign => "StarAssign",
            Token::SlashAssign => "SlashAssign",
            Token::PercentAssign => "PercentAssign",
            Token::ConcatAssign => "ConcatAssign",
            Token::CoalesceAssign => "CoalesceAssign",
            Token::LParen => "LParen",
            Token::RParen => "RParen",
            Token::LBrace => "LBrace",
            Token::RBrace => "RBrace",
            Token::LBracket => "LBracket",
            Token::RBracket => "RBracket",
            Token::Comma => "Comma",
            Token::Dot => "Dot",
            Token::Colon => "Colon",
            Token::At => "At",
            Token::Pipe => "Pipe",
            Token::Bar => "Bar",
            Token::Arrow => "Arrow",
            Token::DotDot => "DotDot",
            Token::DotDotDot => "DotDotDot",
            Token::InterpStart => "InterpStart",
            Token::InterpEnd => "InterpEnd",
            Token::JsxOpenStart => "JsxOpenStart",
            Token::JsxTagName(_) => "JsxTagName",
            Token::JsxSelfClose => "JsxSelfClose",
            Token::JsxCloseStart => "JsxCloseStart",
            Token::JsxText(_) => "JsxText",
            Token::Color(_) => "Color",
            Token::Newline => "Newline",
            Token::Eof => "Eof",
        }
    }

    /// The carried value of a value-carrying token (`Int`, `Float`, `String`,
    /// `Ident`, `JsxTagName`, `JsxText`, `Color`) as a JSON value, or `None`
    /// for unit tokens. Numbers stay JSON numbers, strings stay JSON strings.
    pub fn value_json(&self) -> Option<serde_json::Value> {
        match self {
            Token::Int(n) => Some((*n).into()),
            Token::Float(f) => Some(serde_json::json!(f)),
            Token::String(s)
            | Token::Ident(s)
            | Token::JsxTagName(s)
            | Token::JsxText(s)
            | Token::Color(s) => Some(s.as_str().into()),
            _ => None,
        }
    }
}

/// Every word the lexer turns into a dedicated [`Token`] variant instead of an
/// [`Token::Ident`]. This is the *authoritative* keyword set of the language;
/// the LSP completion list, the tree-sitter grammar, the vim syntax file and
/// the tree-sitter highlight queries are all checked against it by
/// `core/tests/all/keyword_sync.rs`.
///
/// Keep it in sync with [`keyword_token`] — the unit tests below enforce that.
pub const KEYWORDS: &[&str] = &[
    "break", "const", "continue", "do", "else", "elsif", "end", "enum", "export", "false", "fn",
    "for", "get", "if", "import", "in", "let", "match", "memo", "nil", "pub", "return", "set",
    "state", "then", "true", "var", "when", "while",
];

/// Words the parser treats as keywords but the lexer emits as `Ident`.
///
/// `as` is only a keyword directly after the module name in an `import`, so it
/// stays usable as an ordinary identifier everywhere else. `class` opens a
/// declaration only when a name follows it, which keeps it usable as an
/// ordinary identifier and — the sharper constraint — as the JSX attribute
/// `<div class="…">`. `native` is a keyword only directly
/// before `fn` (`native fn sqrt(x: num) -> float`). `test` opens a test block
/// only at the start of a statement, directly before a string
/// (`test "adds" do … end`). `key` is a keyword only directly after a `for`
/// loop's iterable (`for t in tasks key t.id do`). Downstream tooling
/// (highlighting, completion) should still treat these as keywords.
pub const CONTEXTUAL_KEYWORDS: &[&str] = &["as", "class", "key", "native", "test"];

/// Map an identifier-shaped word to its keyword token, or `None` if it is an
/// ordinary identifier.
///
/// This is the hottest path in the lexer: it must stay a plain `match` (which
/// rustc compiles to a length switch plus memcmp chain), never a hash lookup or
/// a scan over [`KEYWORDS`].
pub fn keyword_token(text: &str) -> Option<Token> {
    Some(match text {
        "let" => Token::Let,
        "const" => Token::Const,
        "var" => Token::Var,
        "set" => Token::Set,
        "get" => Token::Get,
        "fn" => Token::Fn,
        "if" => Token::If,
        "else" => Token::Else,
        "for" => Token::For,
        "in" => Token::In,
        "while" => Token::While,
        "match" => Token::Match,
        "return" => Token::Return,
        "break" => Token::Break,
        "continue" => Token::Continue,
        "state" => Token::State,
        "memo" => Token::Memo,
        "enum" => Token::Enum,
        "end" => Token::End,
        "then" => Token::Then,
        "do" => Token::Do,
        "elsif" => Token::Elsif,
        "when" => Token::When,
        "import" => Token::Import,
        "pub" => Token::Pub,
        "export" => Token::Export,
        "true" => Token::True,
        "false" => Token::False,
        "nil" => Token::Nil,
        _ => return None,
    })
}

/// The source text of a keyword token, or `None` for anything that is not a
/// keyword. The inverse of [`keyword_token`].
///
/// Used by the parser where a *name* is expected and no keyword could mean
/// anything else — a record key (`{when: 3}`) or a field access (`r.when`).
/// Keeping keywords usable there is what stops the keyword set from quietly
/// stealing ordinary field names.
pub fn keyword_text(tok: &Token) -> Option<&'static str> {
    Some(match tok {
        Token::Let => "let",
        Token::Const => "const",
        Token::Var => "var",
        Token::Set => "set",
        Token::Get => "get",
        Token::Fn => "fn",
        Token::If => "if",
        Token::Else => "else",
        Token::For => "for",
        Token::In => "in",
        Token::While => "while",
        Token::Match => "match",
        Token::Return => "return",
        Token::Break => "break",
        Token::Continue => "continue",
        Token::State => "state",
        Token::Memo => "memo",
        Token::Enum => "enum",
        Token::End => "end",
        Token::Then => "then",
        Token::Do => "do",
        Token::Elsif => "elsif",
        Token::When => "when",
        Token::Import => "import",
        Token::Pub => "pub",
        Token::Export => "export",
        Token::True => "true",
        Token::False => "false",
        Token::Nil => "nil",
        _ => return None,
    })
}

/// Whether `tok` can be the last token of an expression or a name: after one,
/// a `:` is a separator (a type annotation, a record field, a named argument,
/// `import m:`), never the start of a `:f80` color literal.
pub fn can_end_operand(tok: &Token) -> bool {
    matches!(
        tok,
        Token::Int(_)
            | Token::Float(_)
            | Token::String(_)
            | Token::True
            | Token::False
            | Token::Nil
            | Token::Ident(_)
            | Token::Color(_)
            | Token::RParen
            | Token::RBracket
            | Token::RBrace
            | Token::InterpEnd
            | Token::End
            | Token::JsxTagName(_)
            | Token::JsxText(_)
            | Token::JsxSelfClose
    )
}

/// The length of the color-shaped hex word `after` (the text after a sigil)
/// starts with: 3, 4, 6 or 8 hex digits and then a character that cannot
/// continue an identifier. `f80)` is 3; `fade_in`, `abcx`, `f80?` and `12345`
/// are `None`: the word goes on, or is not a color's length.
///
/// After `:` this is a color literal (given the token rule of
/// [`Lexer::colon_color_len`]); after `#` it is the removed spelling, which
/// is an error rather than a comment (`Lexer::read_hash`).
pub fn hash_color_len(after: &[char]) -> Option<usize> {
    let digits = after.iter().take_while(|c| c.is_ascii_hexdigit()).count();
    if !matches!(digits, 3 | 4 | 6 | 8) {
        return None;
    }
    if after
        .get(digits)
        .is_some_and(|c| c.is_alphanumeric() || *c == '_' || *c == '?')
    {
        return None;
    }
    Some(digits)
}

/// Lexer mode for JSX disambiguation.
#[derive(Debug, Clone, PartialEq)]
enum LexerMode {
    Normal,
    JsxTag,     // Inside `<tag ...>` — lexing attributes
    JsxContent, // Between `>` and `</` — lexing children
}

use crate::source_map::{ENTRY_FILE, FileId, SourcePosition, SourceSpan};

pub struct Lexer {
    input: Vec<char>,
    pos: usize,
    pub tokens: Vec<Token>,
    pub token_spans: Vec<SourceSpan>,
    /// Leading trivia (whitespace, comments) preceding each token, parallel to
    /// `tokens`. Empty until [`Lexer::tokenize`] finishes and populates it. The
    /// parser ignores this — it exists so source-preserving tooling can round-
    /// trip comments and layout. See `crate::trivia`.
    pub token_leading_trivia: Vec<Vec<crate::trivia::Trivia>>,
    mode_stack: Vec<LexerMode>,
    // Line/column tracking (1-based)
    line: u32,
    col: u32,
    /// File id stamped onto every emitted span. Entry file by default;
    /// the module loader lexes each imported module with its own id so
    /// spans stay file-local. See source_map::FileId.
    file: FileId,
    /// How many string-interpolation holes (`"… {here} …"`) enclose the
    /// cursor. Inside a hole a `\"` is accepted as a string delimiter, because
    /// an editor (or a person) that escapes the quotes of a nested string is
    /// writing the same thing as a bare `"`. See [`Lexer::read_string_inner`].
    interp_depth: usize,
    /// Whether [`Lexer::tokenize`] fills `token_leading_trivia`
    /// ([`Lexer::without_trivia`] turns it off).
    keep_trivia: bool,
    /// The index the innermost `{…}` hole's first token has (0 outside any
    /// hole): no token before it belongs to the hole's expression, so a `:`
    /// there can start a color literal. See [`Lexer::colon_color_len`].
    expr_start: usize,
    /// Every color literal written in the removed `#f80` spelling, in
    /// source order. Only [`Lexer::legacy`] reads one; the language's own
    /// lexer rejects it.
    pub legacy_colors: Vec<LegacyColor>,
    /// Read `#f80` as a color literal, the way source written before `#`
    /// became the comment marker has it ([`Lexer::legacy`]).
    legacy_hash_colors: bool,
    /// Leave `else if` as the two tokens it was before the merge into
    /// [`Token::ElseIf`], so it parses as an `if` nested in an `else`
    /// ([`Lexer::legacy`], [`Lexer::unmerged_else_if`]).
    legacy_else_if: bool,
    /// The offset of every `//` comment that starts a line of element
    /// children, in source order: the deprecated form `petal migrate`
    /// rewrites to `{/* … */}` (`hash-comments`).
    pub jsx_line_comments: Vec<u32>,
    /// Every `\c` escape in a string literal that names no escape (`"\d"`),
    /// with the character after the backslash. The string keeps both
    /// characters, as it always has (regex patterns written in plain strings
    /// rely on it); the check warns about each ([`unknown_escape_message`]).
    pub unknown_escapes: Vec<(SourceSpan, char)>,
    /// Whether each token is the first on its line, parallel to `tokens`
    /// ([`first_on_line`]). The column of such a token is the indentation the
    /// parser measures blocks by. Filled when [`Lexer::tokenize`] finishes.
    pub token_first_on_line: Vec<bool>,
    /// Whether each token is the first on a line whose indentation holds a
    /// tab, parallel to `tokens`. Indentation delimits blocks and a tab has
    /// no agreed width, so the parser rejects such a line wherever it
    /// measures one ([`crate::parse::Parser::with_tab_indentation`]); a tab
    /// in front of a line that only continues a bracket or an expression is
    /// harmless. Filled when [`Lexer::tokenize`] finishes.
    pub token_tab_indented: Vec<bool>,
    /// The column each token is measured at for layout, parallel to
    /// `tokens`: its own, except for the first token of a line that follows
    /// `/* … */` comments, or element text. Comments play no part in
    /// layout, and a line written `/* note */ step()` is indented to its
    /// comment, so such a token is measured at the column of the comment
    /// that starts its line; a `{…}` hole after element text on its line is
    /// measured where the text starts
    /// ([`crate::parse::Parser::with_layout_columns`]). Filled when
    /// [`Lexer::tokenize`] finishes.
    pub token_layout_column: Vec<u32>,
    /// Every `/* … */` comment skipped so far, in source order: the offsets
    /// it starts and ends at, and the column it starts at.
    block_comments: Vec<(u32, u32, u32)>,
    /// The tokens whose line starts with a `/* … */` comment, in order, each
    /// with the offset that line starts at.
    comment_led: Vec<(usize, u32)>,
}

/// Whether each token is the first on its line, from the tokens and their
/// spans: a token is, when the token before it (line breaks aside) ended on
/// an earlier line. A token that follows a string spanning several lines is
/// therefore not first on its line: a line that begins inside a string is
/// not a line start for layout. [`Token::Newline`] and [`Token::Eof`] are
/// never first.
///
/// Element text is the exception. A [`Token::JsxText`] spans the raw text up
/// to the hole or tag that ends it, line break and indentation included, so
/// its end says nothing about where the next token sits. A token after text
/// that began on an earlier line counts as first on its line, which is right
/// for a hole or a tag on a line of its own.
pub fn first_on_line(tokens: &[Token], spans: &[SourceSpan]) -> Vec<bool> {
    let mut out = Vec::with_capacity(tokens.len());
    let mut prev_end_line = 0u32;
    for (tok, span) in tokens.iter().zip(spans) {
        match tok {
            Token::Newline | Token::Eof => out.push(false),
            Token::JsxText(_) => {
                out.push(span.start.line > prev_end_line);
                // Whatever follows is measured against where the text began.
                prev_end_line = span.start.line.max(prev_end_line);
                if span.end.line == span.start.line {
                    prev_end_line = span.end.line;
                }
            }
            _ => {
                out.push(span.start.line > prev_end_line);
                prev_end_line = span.end.line;
            }
        }
    }
    out
}

/// A color literal written `#f80` (now `:f80`): what the `colour-literals`
/// migration of `petal migrate` rewrites and the compiler warns
/// about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LegacyColor {
    /// Index of its [`Token::Color`] in [`Lexer::tokens`].
    pub token: usize,
    /// Whether `:` in place of its `#` lexes as the same color: false when
    /// the token before it can end an expression, where `:` is a separator.
    pub respellable: bool,
}

/// How to write a brace that is not an interpolation hole. Shared by the
/// diagnostics below and the parser's so the tests can assert one phrase.
pub(crate) const LITERAL_BRACE_HELP: &str =
    "write `\\{` for a literal brace, or use a raw string: \"\"\"{\"\"\" (a `\"\"\"…\"\"\"` \
     string keeps braces and backslashes literal, ideal for a regex: \"\"\"\\d{1,2}\"\"\")";

/// The warning for an escape that names nothing (`"\d"`): the string keeps
/// the backslash and the character, which is rarely what was meant outside
/// a regex pattern.
pub fn unknown_escape_message(c: char) -> String {
    format!(
        "unknown escape `\\{c}`: the string keeps the backslash and the `{c}`; write `\\\\{c}` \
         for a backslash, or use a raw string (`\"\"\"\\{c}\"\"\"`, which keeps backslashes, \
         good for a regex); the escapes are `\\n` `\\t` `\\r` `\\0` `\\\\` `\\\"` `\\{{` `\\}}` \
         and `\\u{{hex}}`"
    )
}

/// A warning for each unknown escape in `source`'s string literals
/// ([`unknown_escape_message`]). Empty when it does not lex (the compile
/// reports that).
pub fn escape_warnings(source: &str) -> Vec<crate::diagnostic::Diagnostic> {
    if !source.contains('\\') {
        return Vec::new();
    }
    let mut lexer = Lexer::new(source).without_trivia();
    if lexer.tokenize().is_err() {
        return Vec::new();
    }
    lexer
        .unknown_escapes
        .iter()
        .map(|&(span, c)| crate::diagnostic::Diagnostic::new(span, unknown_escape_message(c)))
        .collect()
}

/// A character the lexer cannot read inside an interpolation hole
/// (`"^\\{?"`, where the `{` was meant literally). Reported at the brace that
/// opened the hole, which is the character to change, with the original
/// complaint and its column kept in the message. Any other error, and one
/// already reported at an enclosing hole's brace, passes through.
fn hole_lex_error(err: String, brace: SourcePosition) -> String {
    let item = crate::error::ErrorItem::from_legacy(err.as_str());
    let Some(span) = item.span else {
        return err;
    };
    if !item.message.starts_with("Unexpected character")
        || item.message.contains("inside an interpolation hole")
    {
        return err;
    }
    format!(
        "{} (column {}) inside an interpolation hole — a `{{` in a double-quoted string opens \
         an interpolation hole; {} [line {}, column {}]",
        item.message, span.start.column, LITERAL_BRACE_HELP, brace.line, brace.column
    )
}

/// A `{` in a double-quoted string that only ever made sense as a literal
/// brace — the hole after it lexed to a lone string constant, or to nothing at
/// all. Reported at the brace, which is the character the author has to change.
fn literal_brace_error(brace: SourcePosition) -> String {
    format!(
        "A `{{` in a double-quoted string opens an interpolation hole; {} [line {}, column {}]",
        LITERAL_BRACE_HELP, brace.line, brace.column
    )
}

/// An interpolation hole with nothing in it (`"{}"`, the placeholder spelling
/// of other languages' `format`). Reported at the brace.
fn empty_hole_error(brace: SourcePosition) -> String {
    format!(
        "Empty interpolation hole `{{}}`: put an expression inside (`\"{{count}} items\"`), or {} [line {}, column {}]",
        LITERAL_BRACE_HELP, brace.line, brace.column
    )
}

/// A string opened inside an interpolation hole that ran off the end of its
/// line. Reported at that string's opening quote.
fn unclosed_hole_string_error(open_quote: SourcePosition) -> String {
    format!(
        "Unterminated string: a string opened inside an interpolation hole must close on the same line; {} [line {}, column {}]",
        LITERAL_BRACE_HELP, open_quote.line, open_quote.column
    )
}

impl Lexer {
    pub fn new(input: &str) -> Self {
        Self::new_in_file(input, ENTRY_FILE)
    }

    /// A lexer whose spans are tagged with `file` (used when lexing an
    /// imported module — line/column stay local to that module's source).
    pub fn new_in_file(input: &str, file: FileId) -> Self {
        Self {
            input: input.chars().collect(),
            pos: 0,
            tokens: Vec::new(),
            token_spans: Vec::new(),
            token_leading_trivia: Vec::new(),
            mode_stack: Vec::new(),
            line: 1,
            col: 1,
            file,
            interp_depth: 0,
            keep_trivia: true,
            expr_start: 0,
            legacy_colors: Vec::new(),
            unknown_escapes: Vec::new(),
            legacy_hash_colors: false,
            legacy_else_if: false,
            jsx_line_comments: Vec::new(),
            token_first_on_line: Vec::new(),
            token_tab_indented: Vec::new(),
            token_layout_column: Vec::new(),
            block_comments: Vec::new(),
            comment_led: Vec::new(),
        }
    }

    /// Lex source the way it was read before the `#` comment and `else if`
    /// changes, for `petal migrate` only
    /// (`crate::migrate::colour_literals::legacy_lex`):
    ///
    /// - A `#` followed directly by a color-shaped hex word
    ///   ([`hash_color_len`]) is a [`Token::Color`] recorded in
    ///   [`Lexer::legacy_colors`], where the language's own lexer reports an
    ///   error. Every other `#` is a comment in both.
    /// - `else if` stays two tokens ([`Lexer::unmerged_else_if`]).
    pub fn legacy(mut self) -> Self {
        self.legacy_hash_colors = true;
        self.legacy_else_if = true;
        self
    }

    /// Leave `else if` as an `else` and an `if`: the reading it had before
    /// the two were merged into [`Token::ElseIf`], in which the `if` is
    /// nested in the `else` block and takes its own `end`
    /// (`else if c then a else b end end`). For the `else-if-nesting`
    /// migration of `petal migrate` only. Everything else lexes as
    /// it does today.
    pub fn unmerged_else_if(mut self) -> Self {
        self.legacy_else_if = true;
        self
    }

    /// Leave `token_leading_trivia` empty: for a caller that reads only the
    /// tokens and their spans (the reload diff), which the trivia never
    /// change. Recovering the trivia costs about as much as the lexing.
    pub fn without_trivia(mut self) -> Self {
        self.keep_trivia = false;
        self
    }

    fn current_mode(&self) -> &LexerMode {
        self.mode_stack.last().unwrap_or(&LexerMode::Normal)
    }

    /// Record current position as a SourcePosition.
    fn current_pos(&self) -> SourcePosition {
        SourcePosition {
            line: self.line,
            column: self.col,
            offset: self.pos as u32,
        }
    }

    /// Push a token whose span runs from `start` to the current position.
    fn push_token(&mut self, token: Token, start: SourcePosition) {
        let end = self.current_pos();
        self.push_token_span(token, start, end);
    }

    /// Push a token with an explicit `[start, end)` span. Used where a token's
    /// span must be stated exactly rather than "start .. cursor" — e.g. the
    /// pieces of an interpolated string, so every character of the source is
    /// covered by exactly one token span (see `crate::trivia`).
    fn push_token_span(&mut self, token: Token, start: SourcePosition, end: SourcePosition) {
        self.tokens.push(token);
        self.token_spans.push(SourceSpan {
            start,
            end,
            file: self.file,
        });
    }

    /// The token stream zipped with the parallel span stream. Tokens and
    /// spans are always pushed together ([`Lexer::push_token_span`]), so
    /// after `tokenize()` this pairs every token with its `[start, end)`
    /// source span.
    pub fn tokens_with_spans(&self) -> impl Iterator<Item = (&Token, &SourceSpan)> {
        self.tokens.iter().zip(self.token_spans.iter())
    }

    /// The position of the single non-newline character immediately before the
    /// cursor. Valid only when the last consumed character was not a newline —
    /// used to recover the position of a closing `}` that
    /// [`Lexer::tokenize_braced_expr`] has just consumed without emitting a
    /// token.
    fn prev_char_pos(&self) -> SourcePosition {
        SourcePosition {
            line: self.line,
            column: self.col - 1,
            offset: self.pos as u32 - 1,
        }
    }

    /// Extend the most recently pushed token's span to the current cursor,
    /// absorbing a trailing delimiter that has no token of its own (e.g. the
    /// `>` closing a JSX end tag, consumed by [`Lexer::expect_char`]) so it is
    /// not left in an inter-token gap. See `crate::trivia`.
    fn extend_last_span_to_cursor(&mut self) {
        let end = self.current_pos();
        if let Some(span) = self.token_spans.last_mut() {
            span.end = end;
        }
    }

    /// Advance position by one character, updating line/column tracking.
    fn advance_char(&mut self) {
        if self.pos < self.input.len() {
            if self.input[self.pos] == '\n' {
                self.line += 1;
                self.col = 1;
            } else {
                self.col += 1;
            }
            self.pos += 1;
        }
    }

    /// Advance position by n characters.
    fn advance_n(&mut self, n: usize) {
        for _ in 0..n {
            self.advance_char();
        }
    }

    pub fn tokenize(&mut self) -> Result<&[Token], String> {
        while self.pos < self.input.len() {
            if *self.current_mode() == LexerMode::JsxContent {
                self.tokenize_jsx_content()?;
                continue;
            }

            self.skip_whitespace_no_newline();
            if self.pos >= self.input.len() {
                break;
            }

            let ch = self.input[self.pos];

            // Skip comments (`#` is handled in `tokenize_one`, so that it is
            // a comment inside a multi-line `{…}` hole too).
            if ch == '/' && self.peek_next() == Some('/') {
                self.skip_line_comment();
                continue;
            }
            if ch == '/' && self.peek_next() == Some('*') {
                self.skip_block_comment()?;
                continue;
            }

            // Handle newlines (top-level only, not inside interpolation)
            match ch {
                // Inside an open tag a line break only separates attributes,
                // so a long tag can put one attribute per line.
                '\n' | '\r' if *self.current_mode() == LexerMode::JsxTag => {
                    self.advance_char();
                }
                '\n' => {
                    let start = self.current_pos();
                    self.advance_char();
                    self.push_token(Token::Newline, start);
                }
                '\r' => {
                    let start = self.current_pos();
                    self.advance_char();
                    if self.pos < self.input.len() && self.input[self.pos] == '\n' {
                        self.advance_char();
                    }
                    self.push_token(Token::Newline, start);
                }
                _ => self.tokenize_one()?,
            }
        }

        let start = self.current_pos();
        self.push_token(Token::Eof, start);

        self.token_first_on_line = first_on_line(&self.tokens, &self.token_spans);
        self.token_tab_indented = self.tab_indented_tokens();
        self.measure_layout_columns();

        // Recover the trivia (whitespace/comments) between tokens from the
        // spans, so downstream tooling can reproduce the original source. This
        // does not affect `tokens`, which the parser consumes unchanged.
        if self.keep_trivia {
            let source: String = self.input.iter().collect();
            self.token_leading_trivia = crate::trivia::leading_trivia(&source, &self.token_spans);
        }

        Ok(&self.tokens)
    }

    /// For each token, whether it is the first on a line whose indentation
    /// holds a tab. Only the whitespace in front of the first token of a line
    /// counts; a tab anywhere else (inside a string, between two tokens, on a
    /// line that holds only a comment) is not indentation.
    fn tab_indented_tokens(&self) -> Vec<bool> {
        let mut out = vec![false; self.tokens.len()];
        for (i, span) in self.token_spans.iter().enumerate() {
            if !self.token_first_on_line[i] {
                continue;
            }
            let mut at = span.start.offset as usize;
            let mut tab = false;
            while at > 0 && matches!(self.input[at - 1], ' ' | '\t') {
                at -= 1;
                tab |= self.input[at] == '\t';
            }
            out[i] = tab && (at == 0 || self.input[at - 1] == '\n');
        }
        out
    }

    /// Fill `token_layout_column`, and extend `token_tab_indented` to the
    /// same lines. A hole or a tag after element text on its line is
    /// measured where that text starts. The first token of a line that starts with `/* … */`
    /// comments is measured at the column of the first of them, and a tab in
    /// front of that comment is a tab in the line's indentation. A comment
    /// that began on an earlier line counts when it started its own line
    /// (`/* two` / `lines */ step()` is indented to its `/*`).
    fn measure_layout_columns(&mut self) {
        self.token_layout_column = self.token_spans.iter().map(|s| s.start.column).collect();
        for i in 0..self.tokens.len() {
            if !self.token_first_on_line[i] {
                continue;
            }
            let mut at = self.token_spans[i].start.offset as usize;
            // Element text ends where the hole or tag after it starts, so
            // that token counts as first on its line even with text in
            // front of it (see [`first_on_line`]). Its line is indented to
            // the text: `some text {if c then` is measured at `some`.
            if i > 0 && matches!(self.tokens[i - 1], Token::JsxText(_)) {
                let mut line_start = at;
                while line_start > 0 && self.input[line_start - 1] != '\n' {
                    line_start -= 1;
                }
                let text_from = (self.token_spans[i - 1].start.offset as usize).max(line_start);
                if let Some(first) = (text_from..at).find(|&k| !self.input[k].is_whitespace())
                    && self.input[line_start..first].iter().all(|c| c.is_whitespace())
                {
                    let back = (at - first) as u32;
                    self.token_layout_column[i] = self.token_spans[i].start.column - back;
                }
                continue;
            }
            if self.block_comments.is_empty() {
                continue;
            }
            let mut column = None;
            let mut tab = false;
            loop {
                while at > 0 && matches!(self.input[at - 1], ' ' | '\t') {
                    at -= 1;
                    tab |= self.input[at] == '\t';
                }
                let Ok(found) = self.block_comments.binary_search_by_key(&(at as u32), |c| c.1)
                else {
                    break;
                };
                let (start, _, col) = self.block_comments[found];
                at = start as usize;
                column = Some(col);
                tab = false;
            }
            if let Some(column) = column
                && (at == 0 || self.input[at - 1] == '\n')
            {
                self.token_layout_column[i] = column;
                self.token_tab_indented[i] = tab;
                self.comment_led.push((i, at as u32));
            }
        }
    }

    /// Where the indentation of the line that token `k` is the first of
    /// ends: the offset of the token, or of the `/* … */` comment that
    /// starts its line.
    pub(crate) fn indentation_end(&self, k: usize) -> usize {
        let at = self.token_spans[k].start.offset as usize;
        let Ok(found) = self.comment_led.binary_search_by_key(&k, |c| c.0) else {
            return at;
        };
        let mut end = self.comment_led[found].1 as usize;
        while end < at && matches!(self.input[end], ' ' | '\t') {
            end += 1;
        }
        end
    }

    /// Tokenize a single token at the current position.
    fn tokenize_one(&mut self) -> Result<(), String> {
        if self.pos >= self.input.len() {
            return Ok(());
        }
        let ch = self.input[self.pos];
        let start = self.current_pos();
        match ch {
            '"' => {
                // `"""` opens a triple-quoted raw string (verbatim, no interpolation).
                if self.peek_next() == Some('"')
                    && self.pos + 2 < self.input.len()
                    && self.input[self.pos + 2] == '"'
                {
                    self.read_raw_string()?
                } else {
                    self.read_string()?
                }
            }
            '(' => {
                self.advance_char();
                self.push_token(Token::LParen, start);
            }
            ')' => {
                self.advance_char();
                self.push_token(Token::RParen, start);
            }
            '{' => {
                self.advance_char();
                self.push_token(Token::LBrace, start);
                if *self.current_mode() == LexerMode::JsxTag {
                    // Attribute value hole `{...}` inside a JSX open tag. Lex it
                    // as a normal braced expression (in Normal mode) so operators
                    // like `>` and `/>` inside the expression aren't mistaken for
                    // the tag's closing/self-closing delimiter.
                    self.mode_stack.push(LexerMode::Normal);
                    self.tokenize_braced_expr(true, true)?;
                    self.mode_stack.pop();
                }
            }
            '}' => {
                self.advance_char();
                self.push_token(Token::RBrace, start);
            }
            '[' => {
                self.advance_char();
                self.push_token(Token::LBracket, start);
            }
            ']' => {
                self.advance_char();
                self.push_token(Token::RBracket, start);
            }
            ',' => {
                self.advance_char();
                self.push_token(Token::Comma, start);
            }
            ':' => {
                if let Some(digits) = self.colon_color_len() {
                    self.advance_char();
                    let hex: String = self.input[self.pos..self.pos + digits].iter().collect();
                    self.advance_n(digits);
                    self.push_token(Token::Color(hex), start);
                } else {
                    self.advance_char();
                    self.push_token(Token::Colon, start);
                }
            }
            '@' => {
                self.advance_char();
                self.push_token(Token::At, start);
            }
            '.' => {
                if self.peek_next() == Some('.') {
                    if self.pos + 2 < self.input.len() && self.input[self.pos + 2] == '.' {
                        self.advance_n(3);
                        self.push_token(Token::DotDotDot, start);
                    } else {
                        self.advance_n(2);
                        self.push_token(Token::DotDot, start);
                    }
                } else if self.peek_next().is_some_and(|c| c.is_ascii_digit()) {
                    // A leading-dot float like `.001` (no integer part).
                    self.read_number()?;
                } else {
                    self.advance_char();
                    self.push_token(Token::Dot, start);
                }
            }
            '+' => {
                if self.peek_next() == Some('+') && self.peek_at(2) == Some('=') {
                    self.advance_n(3);
                    self.push_token(Token::ConcatAssign, start);
                } else if self.peek_next() == Some('+') {
                    self.advance_n(2);
                    self.push_token(Token::PlusPlus, start);
                } else if self.peek_next() == Some('=') {
                    self.advance_n(2);
                    self.push_token(Token::PlusAssign, start);
                } else {
                    self.advance_char();
                    self.push_token(Token::Plus, start);
                }
            }
            '-' => {
                if self.peek_next() == Some('>') {
                    self.advance_n(2);
                    self.push_token(Token::Arrow, start);
                } else if self.peek_next() == Some('=') {
                    self.advance_n(2);
                    self.push_token(Token::MinusAssign, start);
                } else {
                    // `-` is not spacing-aware: whether it negates or subtracts
                    // is decided by the grammar position alone.
                    // See docs/standard-docs/syntax/commas.md.
                    self.advance_char();
                    self.push_token(Token::Minus, start);
                }
            }
            '*' => {
                if self.peek_next() == Some('=') {
                    self.advance_n(2);
                    self.push_token(Token::StarAssign, start);
                } else {
                    self.advance_char();
                    self.push_token(Token::Star, start);
                }
            }
            '/' => {
                if self.peek_next() == Some('>') && *self.current_mode() == LexerMode::JsxTag {
                    // Self-closing JSX tag: `/>`
                    self.advance_n(2);
                    self.push_token(Token::JsxSelfClose, start);
                    self.mode_stack.pop();
                } else if self.peek_next() == Some('=') {
                    self.advance_n(2);
                    self.push_token(Token::SlashAssign, start);
                } else {
                    self.advance_char();
                    self.push_token(Token::Slash, start);
                }
            }
            '%' => {
                if self.peek_next() == Some('=') {
                    self.advance_n(2);
                    self.push_token(Token::PercentAssign, start);
                } else {
                    self.advance_char();
                    self.push_token(Token::Percent, start);
                }
            }
            '=' => {
                if self.peek_next() == Some('=') {
                    self.advance_n(2);
                    self.push_token(Token::Eq, start);
                } else {
                    self.advance_char();
                    self.push_token(Token::Assign, start);
                }
            }
            '!' => {
                if self.peek_next() == Some('=') {
                    self.advance_n(2);
                    self.push_token(Token::Ne, start);
                } else {
                    self.advance_char();
                    self.push_token(Token::Bang, start);
                }
            }
            '<' => {
                if self.peek_next() == Some('=') {
                    self.advance_n(2);
                    self.push_token(Token::Le, start);
                } else if self.peek_next().is_some_and(|c| c.is_ascii_alphabetic()) {
                    // JSX open tag: `<div`
                    self.advance_char();
                    self.push_token(Token::JsxOpenStart, start);
                    self.read_jsx_tag_name()?;
                    self.mode_stack.push(LexerMode::JsxTag);
                } else if self.peek_next() == Some('/') {
                    // JSX close tag: `</div>`
                    self.advance_n(2);
                    self.push_token(Token::JsxCloseStart, start);
                    self.read_jsx_tag_name()?;
                    self.expect_char('>')?;
                    // Fold the `>` into the tag-name span so no delimiter is
                    // left ungoverned by a token (see crate::trivia).
                    self.extend_last_span_to_cursor();
                    self.mode_stack.pop();
                } else {
                    self.advance_char();
                    self.push_token(Token::Lt, start);
                }
            }
            '>' => {
                if self.peek_next() == Some('=') {
                    self.advance_n(2);
                    self.push_token(Token::Ge, start);
                } else if *self.current_mode() == LexerMode::JsxTag {
                    // End of JSX open tag — switch to content mode
                    self.advance_char();
                    self.push_token(Token::Gt, start);
                    self.mode_stack.pop();
                    self.mode_stack.push(LexerMode::JsxContent);
                } else {
                    self.advance_char();
                    self.push_token(Token::Gt, start);
                }
            }
            '&' => {
                if self.peek_next() == Some('&') {
                    self.advance_n(2);
                    self.push_token(Token::And, start);
                } else {
                    return Err(format!(
                        "Unexpected character '&' — Petal has no bitwise operators: call \
                         `bit_and(a, b)` (also `bit_or`, `bit_xor`, `bit_not`, `bit_shl`, \
                         `bit_shr`); for a logical and write `&&` [line {}, column {}]",
                        self.line, self.col
                    ));
                }
            }
            '|' => {
                if self.peek_next() == Some('|') {
                    self.advance_n(2);
                    self.push_token(Token::Or, start);
                } else if self.peek_next() == Some('>') {
                    self.advance_n(2);
                    self.push_token(Token::Pipe, start);
                } else {
                    self.advance_n(1);
                    self.push_token(Token::Bar, start);
                }
            }
            '?' => {
                if self.peek_next() == Some('?') && self.peek_at(2) == Some('=') {
                    self.advance_n(3);
                    self.push_token(Token::CoalesceAssign, start);
                } else if self.peek_next() == Some('?') {
                    self.advance_n(2);
                    self.push_token(Token::DoubleQuestion, start);
                } else if self.peek_next() == Some('.') {
                    self.advance_n(2);
                    self.push_token(Token::QuestionDot, start);
                } else {
                    return Err(format!(
                        "Unexpected character '?' [line {}, column {}]",
                        self.line, self.col
                    ));
                }
            }
            // Inside an interpolation hole, `\"` opens a nested string: a
            // string written inside another string is often escaped by whoever
            // (or whatever) produced the source, and both spellings mean the
            // same thing. See `read_string_inner`.
            '\\' if self.interp_depth > 0 && self.peek_next() == Some('"') => {
                self.read_string_inner(true)?
            }
            '#' => self.read_hash()?,
            c if c.is_ascii_digit() => self.read_number()?,
            c if c.is_alphabetic() || c == '_' => self.read_identifier(),
            ';' => {
                let start = self.current_pos();
                self.advance_char();
                self.push_token(Token::Newline, start);
            }
            _ => {
                let hint = match ch {
                    '^' => " — Petal has no `^` operator: for a bitwise xor call `bit_xor(a, b)`, \
                            for a power call `pow(a, b)`",
                    '~' => " — Petal has no `~` operator: for a bitwise not call `bit_not(a)`",
                    _ => "",
                };
                return Err(format!(
                    "Unexpected character '{}'{} [line {}, column {}]",
                    ch, hint, self.line, self.col
                ));
            }
        }
        Ok(())
    }

    /// The character `n` positions ahead of the current one.
    fn peek_at(&self, n: usize) -> Option<char> {
        self.input.get(self.pos + n).copied()
    }

    fn peek_next(&self) -> Option<char> {
        if self.pos + 1 < self.input.len() {
            Some(self.input[self.pos + 1])
        } else {
            None
        }
    }

    fn skip_whitespace_no_newline(&mut self) {
        while self.pos < self.input.len() {
            let ch = self.input[self.pos];
            if ch == ' ' || ch == '\t' {
                self.advance_char();
            } else {
                break;
            }
        }
    }

    /// Skip a line comment (`# …`, or the deprecated `// …`), the cursor on
    /// its marker: up to, not including, the line break.
    fn skip_line_comment(&mut self) {
        while self.pos < self.input.len() && self.input[self.pos] != '\n' {
            self.advance_char();
        }
    }

    /// Skip a `/* … */` comment, the cursor on its `/`. Block comments do not
    /// nest (as in JS and C), and the line breaks inside one are not
    /// significant: the comment as a whole is trivia, like a `#` comment
    /// without its newline.
    fn skip_block_comment(&mut self) -> Result<(), String> {
        let (line, col) = (self.line, self.col);
        let start = self.pos as u32;
        self.advance_n(2);
        while self.pos < self.input.len() {
            if self.input[self.pos] == '*' && self.peek_next() == Some('/') {
                self.advance_n(2);
                self.block_comments.push((start, self.pos as u32, col));
                return Ok(());
            }
            self.advance_char();
        }
        Err(format!(
            "Unterminated block comment: `/*` has no closing `*/` [line {}, column {}]",
            line, col
        ))
    }

    /// Whether the cursor is the first non-blank character on its line. In
    /// element children a `/*` (or the deprecated `//`) there starts a comment
    /// rather than text.
    fn at_line_start(&self) -> bool {
        self.input[..self.pos]
            .iter()
            .rev()
            .take_while(|&&c| c != '\n')
            .all(|&c| c == ' ' || c == '\t' || c == '\r')
    }

    fn read_string(&mut self) -> Result<(), String> {
        self.read_string_inner(false)
    }

    /// Read a string literal starting at the cursor (which sits on the opening
    /// quote).
    ///
    /// `escaped_quotes` is set when the literal was opened by `\"` rather than
    /// `"` — only possible inside a string-interpolation hole, where a nested
    /// string may reasonably be written either way:
    ///
    /// ```text
    /// "v {if t then "a" else "b" end}"
    /// "v {if t then \"a\" else \"b\" end}"
    /// ```
    ///
    /// In that mode a `\"` closes the literal (as does a bare `"`), so the two
    /// spellings lex identically.
    /// `\u{1F600}`: the cursor on the `u`, `backslash` where the escape
    /// starts. One to six hex digits naming a Unicode scalar value; leaves
    /// the cursor past the `}`.
    fn read_unicode_escape(&mut self, backslash: SourcePosition) -> Result<char, String> {
        self.advance_n(2); // `u{`
        let mut hex = String::new();
        while let Some(&c) = self.input.get(self.pos) {
            if c == '}' || c == '"' || c == '\n' {
                break;
            }
            hex.push(c);
            self.advance_char();
        }
        let bad = |why: &str| {
            format!(
                "Invalid unicode escape `\\u{{{hex}}}`: {why}; write one to six hex digits \
                 naming a code point, e.g. `\\u{{e9}}` for é [line {}, column {}]",
                backslash.line, backslash.column
            )
        };
        if self.input.get(self.pos) != Some(&'}') {
            return Err(bad("it has no closing `}`"));
        }
        self.advance_char();
        if hex.is_empty() || hex.len() > 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(bad("it is not one to six hex digits"));
        }
        let code = u32::from_str_radix(&hex, 16).map_err(|_| bad("it is not hex"))?;
        char::from_u32(code).ok_or_else(|| bad("that is not a Unicode code point"))
    }

    fn read_string_inner(&mut self, escaped_quotes: bool) -> Result<(), String> {
        let open_quote = self.current_pos();
        if escaped_quotes {
            self.advance_char();
        }
        self.advance_char();
        let mut s = String::new();
        let mut has_interp = false;
        // Source position where the current literal part's span begins. It
        // starts just after the opening quote; after each interpolation hole it
        // moves to the closing `}` so the following literal part absorbs that
        // delimiter. This keeps every token span gap-free so the source
        // reconstructs exactly — see `crate::trivia`.
        let mut part_start = self.current_pos();

        while self.pos < self.input.len() {
            let ch = self.input[self.pos];
            if ch == '"' {
                let close_quote = self.current_pos();
                self.advance_char();
                if has_interp {
                    // Trailing literal part runs up to the closing quote; the
                    // quote itself is the InterpEnd token's span.
                    self.push_token_span(Token::String(s), part_start, close_quote);
                    let end = self.current_pos();
                    self.push_token_span(Token::InterpEnd, close_quote, end);
                } else {
                    self.push_token(Token::String(s), open_quote);
                }
                return Ok(());
            }
            if ch == '\\' {
                if escaped_quotes && self.peek_next() == Some('"') {
                    // `\"` closes a literal that was opened with `\"`.
                    let close_quote = self.current_pos();
                    self.advance_n(2);
                    if has_interp {
                        self.push_token_span(Token::String(s), part_start, close_quote);
                        let end = self.current_pos();
                        self.push_token_span(Token::InterpEnd, close_quote, end);
                    } else {
                        self.push_token(Token::String(s), open_quote);
                    }
                    return Ok(());
                }
                let backslash = self.current_pos();
                self.advance_char();
                if self.pos >= self.input.len() {
                    return Err(format!(
                        "Unterminated string escape [line {}, column {}]",
                        self.line, self.col
                    ));
                }
                match self.input[self.pos] {
                    'n' => s.push('\n'),
                    't' => s.push('\t'),
                    'r' => s.push('\r'),
                    '0' => s.push('\0'),
                    '\\' => s.push('\\'),
                    '"' => s.push('"'),
                    '{' => s.push('{'),
                    '}' => s.push('}'),
                    'u' if self.peek_next() == Some('{') => {
                        s.push(self.read_unicode_escape(backslash)?);
                        continue;
                    }
                    other => {
                        s.push('\\');
                        s.push(other);
                        let file = self.file;
                        let mut end = self.current_pos();
                        end.column += 1;
                        end.offset += 1;
                        self.unknown_escapes
                            .push((SourceSpan { start: backslash, end, file }, other));
                    }
                }
                self.advance_char();
                continue;
            }
            if ch == '\n' && self.interp_depth > 0 {
                // A string opened inside an interpolation hole must close on
                // the same line. Without this the literal runs on until the
                // next `"` anywhere in the file, inverting quote parity for
                // everything after it and blaming some innocent character
                // hundreds of lines later.
                return Err(unclosed_hole_string_error(open_quote));
            }
            if ch == '{' {
                // Start of interpolation.
                let brace = self.current_pos();
                // A hole that opens with a bare `"` is almost always a literal
                // brace the author meant to write (`"{"`), not an expression —
                // see the mis-lex check below. A triple quote really is a raw
                // string and is left alone.
                let hole_opens_with_quote = self.peek_next() == Some('"')
                    && !(self.input.get(self.pos + 2) == Some(&'"')
                        && self.input.get(self.pos + 3) == Some(&'"'));
                if !has_interp {
                    has_interp = true;
                    // InterpStart's span is exactly the opening quote.
                    self.push_token_span(Token::InterpStart, open_quote, part_start);
                }
                // Emit the literal part accumulated so far, spanning from its
                // start through and including this opening `{`.
                self.advance_char();
                let after_brace = self.current_pos();
                self.push_token_span(Token::String(s), part_start, after_brace);
                s = String::new();

                let mark = self.tokens.len();
                // The hole is code even in a quoted attribute
                // (`id="{n > 1}"`): lex it in Normal mode so its `>` or `/>`
                // is not taken for the end of the open tag.
                self.mode_stack.push(LexerMode::Normal);
                let braced = self.tokenize_braced_expr(false, false);
                self.mode_stack.pop();
                if hole_opens_with_quote {
                    // Two shapes give the mistake away: the quote that follows
                    // the brace never closed on this line (nothing was pushed),
                    // or the whole hole lexed to a single string constant — as
                    // `"{" ++ name ++ "}"` does, silently, today.
                    let mis_lexed = match &braced {
                        Err(_) => self.tokens.len() == mark,
                        Ok(()) => {
                            self.tokens.len() == mark + 1
                                && matches!(self.tokens[mark], Token::String(_))
                        }
                    };
                    if mis_lexed {
                        return Err(literal_brace_error(brace));
                    }
                }
                braced.map_err(|e| hole_lex_error(e, brace))?;
                // `"{}"` — a hole with nothing in it. It used to lex to no
                // tokens at all, so the parser took the *next* literal part as
                // the hole's expression: `"{} items"` printed " items" with no
                // diagnostic. It is never meaningful; say what was meant.
                if self.tokens.len() == mark {
                    return Err(empty_hole_error(brace));
                }
                // The next literal part absorbs the closing `}` just consumed,
                // so no delimiter is left in an inter-token gap.
                part_start = self.prev_char_pos();
                continue;
            }
            s.push(ch);
            self.advance_char();
        }
        Err(format!(
            "Unterminated string [line {}, column {}]",
            open_quote.line, open_quote.column
        ))
    }

    /// Read a triple-quoted raw string: `"""..."""`. Everything between the
    /// delimiters is captured verbatim — `{`/`}` are literal (no interpolation),
    /// backslashes are not treated as escapes, and raw newlines are allowed.
    /// Useful for embedding source code, e.g. `Program.parse("""...""")`.
    fn read_raw_string(&mut self) -> Result<(), String> {
        let start = self.current_pos();
        self.advance_n(3);
        let mut s = String::new();

        while self.pos < self.input.len() {
            if self.input[self.pos] == '"'
                && self.pos + 2 < self.input.len()
                && self.input[self.pos + 1] == '"'
                && self.input[self.pos + 2] == '"'
            {
                self.advance_n(3);
                self.push_token(Token::String(s), start);
                return Ok(());
            }
            s.push(self.input[self.pos]);
            self.advance_char();
        }
        Err(format!(
            "Unterminated raw string [line {}, column {}]",
            start.line, start.column
        ))
    }

    fn read_number(&mut self) -> Result<(), String> {
        let start_pos = self.current_pos();
        let start = self.pos;
        let mut is_float = false;

        while self.pos < self.input.len() && self.input[self.pos].is_ascii_digit() {
            self.advance_char();
        }

        // Leave the dot for ranges and method calls; consume it only when a digit follows.
        if self.pos + 1 < self.input.len()
            && self.input[self.pos] == '.'
            && self.input[self.pos + 1].is_ascii_digit()
        {
            is_float = true;
            self.advance_char();
            while self.pos < self.input.len() && self.input[self.pos].is_ascii_digit() {
                self.advance_char();
            }
        }

        // Exponent: `1e9`, `1.5e-3`, `2E+4`. Only consumed when at least one
        // digit follows (optionally after a sign), so `1.method()` and an
        // identifier that merely starts with `e` are untouched.
        if self.pos < self.input.len() && matches!(self.input[self.pos], 'e' | 'E') {
            let mut ahead = self.pos + 1;
            if ahead < self.input.len() && matches!(self.input[ahead], '+' | '-') {
                ahead += 1;
            }
            if ahead < self.input.len() && self.input[ahead].is_ascii_digit() {
                is_float = true;
                self.advance_n(ahead - self.pos);
                while self.pos < self.input.len() && self.input[self.pos].is_ascii_digit() {
                    self.advance_char();
                }
            }
        }

        let text: String = self.input[start..self.pos].iter().collect();
        if is_float {
            let f: f64 = text.parse().map_err(|e| format!("Invalid float: {}", e))?;
            self.push_token(Token::Float(f), start_pos);
        } else {
            let n: i64 = text
                .parse()
                .map_err(|e| format!("Invalid integer: {}", e))?;
            self.push_token(Token::Int(n), start_pos);
        }
        Ok(())
    }

    /// With the cursor on a `:`, the number of hex digits after it when the
    /// `:` starts a color literal (`:f80`), or `None` when it is a separator.
    ///
    /// It is a color when it is followed directly by 3, 4, 6 or 8 hex digits
    /// and then a non-identifier character, **and** the token before it cannot
    /// end an expression or a name ([`can_end_operand`]). So `{x:100}`,
    /// `f(a:fff)` and `let c:add` keep their separator, while `{tint: :000}`,
    /// `f(:f80)`, `= :fff` and `when :fff ->` are colors. The rule reads
    /// tokens, never whitespace (docs/standard-docs/syntax/indentation.md).
    fn colon_color_len(&self) -> Option<usize> {
        // `:fade_in`, `:abcx`, `:f80?` are not colors: the word goes on.
        let digits = hash_color_len(&self.input[self.pos + 1..])?;
        if !self.at_value_start() {
            return None;
        }
        Some(digits)
    }

    /// Whether the token before the cursor cannot end an expression or a
    /// name, so a `:` here can start a color literal.
    fn at_value_start(&self) -> bool {
        self.tokens.len() <= self.expr_start || !self.tokens.last().is_some_and(can_end_operand)
    }

    /// A `#`: a line comment, which runs to the end of the line (`#!` on the
    /// first line, a shebang, is one too).
    ///
    /// Transitional: `#f80` was the color literal until 2026-11-12, so a `#`
    /// followed directly by a color-shaped hex word ([`hash_color_len`]) is
    /// an error rather than a comment: an unmigrated `a ?? #fff` must not
    /// turn into `a ??` and a comment (docs/standard-docs/syntax/indentation.md).
    /// [`Lexer::legacy`] reads it as the color it was, for the migration.
    fn read_hash(&mut self) -> Result<(), String> {
        let Some(digits) = hash_color_len(&self.input[self.pos + 1..]) else {
            self.skip_line_comment();
            return Ok(());
        };
        let start = self.current_pos();
        let hex: String = self.input[self.pos + 1..self.pos + 1 + digits].iter().collect();
        if !self.legacy_hash_colors {
            return Err(format!(
                "`#{hex}` is no longer a color literal; write `:{hex}` (or `# {hex}` for a \
                 comment); {} [{}] [line {}, column {}]",
                crate::migrate::RUN_HINT,
                crate::migrate::COLOUR_LITERALS,
                start.line,
                start.column
            ));
        }
        self.legacy_colors.push(LegacyColor {
            token: self.tokens.len(),
            respellable: self.at_value_start(),
        });
        self.advance_n(1 + digits);
        self.push_token(Token::Color(hex), start);
        Ok(())
    }

    /// Tokenize an expression inside braces (already past the opening `{`).
    /// Tracks brace depth and stops at the matching `}`.
    /// - `emit_close`: whether to emit `RBrace` for the final `}`
    /// - `skip_newlines`: whether to silently skip newline characters
    fn tokenize_braced_expr(
        &mut self,
        emit_close: bool,
        skip_newlines: bool,
    ) -> Result<(), String> {
        // Every braced hole — string interpolation and both JSX forms — accepts
        // `\"` as a string delimiter, so the escaped and bare spellings of a
        // nested literal lex identically. See `read_string_inner`.
        self.interp_depth += 1;
        // The hole's first token starts an expression whatever was pushed
        // before it (the string piece in front of an interpolation hole).
        let outer_start = std::mem::replace(&mut self.expr_start, self.tokens.len());
        let result = self.tokenize_braced_expr_inner(emit_close, skip_newlines);
        self.expr_start = outer_start;
        self.interp_depth -= 1;
        result
    }

    fn tokenize_braced_expr_inner(
        &mut self,
        emit_close: bool,
        skip_newlines: bool,
    ) -> Result<(), String> {
        let mut depth = 1;
        while self.pos < self.input.len() && depth > 0 {
            // An element opened inside the hole (`{f(<b>text</b>)}`) puts
            // content mode on top once its open tag ends: its children are
            // text and nested holes, lexed as in any other element, until
            // its close tag pops back to the hole.
            if *self.current_mode() == LexerMode::JsxContent {
                self.tokenize_jsx_content()?;
                continue;
            }
            self.skip_whitespace_no_newline();
            if self.pos >= self.input.len() {
                break;
            }
            let ch = self.input[self.pos];
            if ch == '}' {
                depth -= 1;
                if depth == 0 {
                    if emit_close {
                        let start = self.current_pos();
                        self.advance_char();
                        self.push_token(Token::RBrace, start);
                    } else {
                        self.advance_char();
                    }
                    break;
                }
                let start = self.current_pos();
                self.advance_char();
                self.push_token(Token::RBrace, start);
            } else if ch == '{' {
                depth += 1;
                let start = self.current_pos();
                self.advance_char();
                self.push_token(Token::LBrace, start);
            } else if ch == '/' && self.peek_next() == Some('*') {
                // `{/* … */}` is how a comment goes inline in element
                // children; a hole may hold nothing but one.
                self.skip_block_comment()?;
            } else if skip_newlines && (ch == '\n' || ch == '\r') {
                self.advance_char();
                if ch == '\r' && self.pos < self.input.len() && self.input[self.pos] == '\n' {
                    self.advance_char();
                }
            } else {
                self.tokenize_one()?;
            }
        }
        if depth > 0 {
            return Err(format!(
                "Unterminated braced expression [line {}, column {}]",
                self.line, self.col
            ));
        }
        Ok(())
    }

    fn expect_char(&mut self, expected: char) -> Result<(), String> {
        if self.pos < self.input.len() && self.input[self.pos] == expected {
            self.advance_char();
            Ok(())
        } else {
            Err(format!(
                "Expected '{}' [line {}, column {}]",
                expected, self.line, self.col
            ))
        }
    }

    fn read_jsx_tag_name(&mut self) -> Result<(), String> {
        let start = self.current_pos();
        let text_start = self.pos;
        while self.pos < self.input.len() {
            let ch = self.input[self.pos];
            if ch.is_alphanumeric() || ch == '_' || ch == '-' {
                self.advance_char();
            } else {
                break;
            }
        }
        if self.pos == text_start {
            return Err(format!(
                "Expected tag name [line {}, column {}]",
                self.line, self.col
            ));
        }
        let name: String = self.input[text_start..self.pos].iter().collect();
        self.push_token(Token::JsxTagName(name), start);
        Ok(())
    }

    fn tokenize_jsx_content(&mut self) -> Result<(), String> {
        let mut text = String::new();
        // Where this run of raw text began. The JsxText token's collapsed value
        // differs from the raw source, so the token carries a span covering the
        // raw text (`[run_start, cursor)`); reconstruction replays those bytes
        // verbatim while the parser sees the collapsed value. See `crate::trivia`.
        let run_start = self.current_pos();
        while self.pos < self.input.len() {
            let ch = self.input[self.pos];
            match ch {
                '<' => {
                    // Flush accumulated text
                    self.flush_jsx_text(&mut text, run_start);

                    if self.peek_next() == Some('/') {
                        // Closing tag: `</div>`
                        let start = self.current_pos();
                        self.advance_n(2);
                        self.push_token(Token::JsxCloseStart, start);
                        self.read_jsx_tag_name()?;
                        self.expect_char('>')?;
                        // Fold the `>` into the tag-name span (see crate::trivia).
                        self.extend_last_span_to_cursor();
                        self.mode_stack.pop(); // pop JsxContent
                        return Ok(());
                    } else if self.peek_next().is_some_and(|c| c.is_ascii_alphabetic()) {
                        // Nested open tag
                        let start = self.current_pos();
                        self.advance_char();
                        self.push_token(Token::JsxOpenStart, start);
                        self.read_jsx_tag_name()?;
                        // Push JsxTag on top of JsxContent (content stays)
                        self.mode_stack.push(LexerMode::JsxTag);
                        return Ok(());
                    } else {
                        text.push(ch);
                        self.advance_char();
                    }
                }
                '/' if matches!(self.peek_next(), Some('/') | Some('*'))
                    && self.at_line_start() =>
                {
                    // A line in element children that starts with `//` or
                    // `/*` is a comment, as it is everywhere else in Petal.
                    // Text that really starts that way is written `{"//"}`.
                    // The comment is trivia between two text runs; the parser
                    // joins the runs back up (see `parse_jsx_element`).
                    // A `#` line is not a comment here ("# of items" is
                    // text), and the `//` form is deprecated for
                    // `{/* … */}` (`petal migrate`, hash-comments).
                    self.flush_jsx_text(&mut text, run_start);
                    if self.peek_next() == Some('/') {
                        self.jsx_line_comments.push(self.pos as u32);
                        self.skip_line_comment();
                    } else {
                        self.skip_block_comment()?;
                    }
                    return Ok(());
                }
                '{' => {
                    // Expression hole
                    self.flush_jsx_text(&mut text, run_start);
                    let start = self.current_pos();
                    self.advance_char();
                    self.push_token(Token::LBrace, start);
                    // The hole is code, not content: lex it in Normal mode so
                    // an element nested in it gets its own content mode on
                    // top (see `tokenize_braced_expr_inner`).
                    self.mode_stack.push(LexerMode::Normal);
                    let result = self.tokenize_braced_expr(true, true);
                    self.mode_stack.pop();
                    result?;
                    return Ok(());
                }
                _ => {
                    text.push(ch);
                    self.advance_char();
                }
            }
        }
        // Flush remaining text
        self.flush_jsx_text(&mut text, run_start);
        Ok(())
    }

    fn flush_jsx_text(&mut self, text: &mut String, run_start: SourcePosition) {
        // Trim and collapse whitespace
        let trimmed = collapse_jsx_whitespace(text);
        if !trimmed.is_empty() {
            // Span the raw text consumed since `run_start`, not the collapsed
            // value — so reconstruction replays the original bytes exactly.
            let end = self.current_pos();
            self.push_token_span(Token::JsxText(trimmed), run_start, end);
        }
        text.clear();
    }

    fn read_identifier(&mut self) {
        let start = self.current_pos();
        let text_start = self.pos;
        while self.pos < self.input.len() {
            let ch = self.input[self.pos];
            // A single trailing `?` stays part of a predicate identifier
            // (`is_valid?`), but a `??` is the coalescing operator — stop before
            // it so `foo??bar` splits into `foo`, `??`, `bar`. A `?.` is the
            // optional-access operator for the same reason: without this,
            // `rec?.missing` lexed as the identifier `rec?` and failed with
            // "Undefined variable: rec?" instead of reading the field.
            if ch == '?' && matches!(self.peek_next(), Some('?') | Some('.')) {
                break;
            }
            if ch.is_alphanumeric() || ch == '_' || ch == '?' {
                self.advance_char();
            } else {
                break;
            }
        }

        let text: String = self.input[text_start..self.pos].iter().collect();
        let mut token = keyword_token(&text).unwrap_or(Token::Ident(text));
        if token == Token::Else && self.merges_else_if() {
            // `else if`: one token spanning both words, as written.
            while self.input[self.pos] != 'i' {
                self.advance_char();
            }
            self.advance_char();
            self.advance_char();
            token = Token::ElseIf;
        }
        self.push_token(token, start);
    }

    /// Whether the `else` just read (the cursor is after it) and an `if`
    /// later on its line are one [`Token::ElseIf`]: only spaces and tabs lie
    /// between the two words (no line break, no comment), and `if` is the
    /// whole word. A field named `else` (`r.else`) is never merged.
    fn merges_else_if(&self) -> bool {
        if self.legacy_else_if
            || matches!(self.tokens.last(), Some(Token::Dot | Token::QuestionDot))
        {
            return false;
        }
        let rest = &self.input[self.pos..];
        let blanks = rest.iter().take_while(|c| matches!(c, ' ' | '\t')).count();
        blanks > 0
            && rest.get(blanks) == Some(&'i')
            && rest.get(blanks + 1) == Some(&'f')
            && !rest
                .get(blanks + 2)
                .is_some_and(|c| c.is_alphanumeric() || *c == '_' || *c == '?')
    }
}

/// Collapse JSX whitespace the way React does:
/// - Text on a single line is kept as it is.
/// - Otherwise each line loses the whitespace at its line breaks (the start
///   of every line but the first, the end of every line but the last), blank
///   lines are dropped, and the lines that are left join with a single space.
///
/// So whitespace that touches a line break goes, and whitespace beside a
/// `{hole}` or a nested tag on the same line stays: `Hi {name}` keeps its
/// space even when the text runs over several lines.
fn collapse_jsx_whitespace(s: &str) -> String {
    if !s.contains('\n') && !s.contains('\r') {
        return s.to_string();
    }
    let lines: Vec<&str> = s
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let last = lines.len() - 1;
    let mut kept: Vec<&str> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let mut line = *line;
        if i > 0 {
            line = line.trim_start();
        }
        if i < last {
            line = line.trim_end();
        }
        if !line.is_empty() {
            kept.push(line);
        }
    }
    kept.join(" ")
}

#[cfg(test)]
mod tests;

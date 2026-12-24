//! How tokens are spelled in diagnostics, and the parser's error-message
//! helpers.

use crate::lexer::Token;
use crate::source_map::{SourceSpan, ZERO_SPAN};

use super::Parser;

pub(crate) fn token_desc(tok: &Token) -> String {
    // A word the reader typed.
    let kw = |s: &str| format!("`{s}`");
    // Punctuation the reader typed.
    let op = |s: &str| format!("'{s}'");
    match tok {
        Token::Int(n) => kw(&n.to_string()),
        Token::Float(f) => kw(&f.to_string()),
        Token::String(_) => "a string literal".to_string(),
        Token::Ident(name) | Token::JsxTagName(name) => kw(name),
        Token::JsxText(_) => "text".to_string(),
        Token::Color(hex) => kw(&format!(":{hex}")),
        Token::Newline => "a line break".to_string(),
        Token::Eof => "end of input".to_string(),
        Token::InterpStart | Token::InterpEnd => "a string interpolation".to_string(),
        Token::ElseIf => kw("else if"),
        Token::Plus => op("+"),
        Token::Minus => op("-"),
        Token::Star => op("*"),
        Token::Slash => op("/"),
        Token::Percent => op("%"),
        Token::PlusPlus => op("++"),
        Token::Eq => op("=="),
        Token::Ne => op("!="),
        Token::Lt => op("<"),
        Token::Le => op("<="),
        Token::Gt => op(">"),
        Token::Ge => op(">="),
        Token::And => op("&&"),
        Token::Or => op("||"),
        Token::DoubleQuestion => op("??"),
        Token::Bang => op("!"),
        Token::Assign => op("="),
        Token::PlusAssign => op("+="),
        Token::MinusAssign => op("-="),
        Token::StarAssign => op("*="),
        Token::SlashAssign => op("/="),
        Token::PercentAssign => op("%="),
        Token::ConcatAssign => op("++="),
        Token::CoalesceAssign => op("??="),
        Token::LParen => op("("),
        Token::RParen => op(")"),
        Token::LBrace => op("{"),
        Token::RBrace => op("}"),
        Token::LBracket => op("["),
        Token::RBracket => op("]"),
        Token::Comma => op(","),
        Token::Dot => op("."),
        Token::QuestionDot => op("?."),
        Token::Colon => op(":"),
        Token::At => op("@"),
        Token::Pipe => op("|>"),
        Token::Bar => op("|"),
        Token::Arrow => op("->"),
        Token::DotDot => op(".."),
        Token::DotDotDot => op("..."),
        Token::JsxOpenStart => op("<"),
        Token::JsxSelfClose => op("/>"),
        Token::JsxCloseStart => op("</"),
        // Every other token is a keyword the lexer spells.
        _ => match crate::lexer::keyword_text(tok) {
            Some(word) => kw(word),
            None => format!("{tok:?}"),
        },
    }
}

impl Parser {
    /// Get the span of the current token (the one at self.pos).
    pub(super) fn current_span(&self) -> SourceSpan {
        if self.pos < self.token_spans.len() {
            self.token_spans[self.pos]
        } else {
            ZERO_SPAN
        }
    }

    /// Format an error message with the current token's source position.
    pub(super) fn error_at_current(&self, msg: String) -> String {
        let msg = self.with_hint(self.pos, msg);
        let span = self.current_span();
        if span.start.line > 0 {
            format!(
                "{} [line {}, column {}]",
                msg, span.start.line, span.start.column
            )
        } else {
            msg
        }
    }

    /// A fix for the habits from other languages that surface as a parse error
    /// somewhere near, but not naming, the actual mistake: `a and b`, `not a`,
    /// and an `end` after an arrow lambda's expression body. `pos` is the
    /// token the error is reported at.
    fn error_hint(&self, pos: usize) -> Option<String> {
        let tok = |i: usize| self.tokens.get(i);
        let fixed = |s: &str| Some(s.to_string());
        match tok(pos) {
            Some(Token::Ident(w)) if w == "and" => {
                return fixed("Petal spells logical and as `&&`");
            }
            Some(Token::Ident(w)) if w == "or" => {
                return fixed("Petal spells logical or as `||`");
            }
            Some(Token::Ident(w)) if w == "not" => {
                return fixed("Petal spells logical not as `!`");
            }
            Some(Token::DotDot) => {
                return fixed(
                    "Petal has no `..` range operator; write `range(0, n)` (the end is \
                     excluded), e.g. `for i in range(0, n) do`",
                );
            }
            Some(Token::Bar) => {
                return fixed(
                    "Petal has no `|` operator outside a `match` pattern; for a bitwise or \
                     call `bit_or(a, b)`, for a logical or write `||`",
                );
            }
            _ => {}
        }
        let prev = pos.checked_sub(1).and_then(tok);
        match (prev, tok(pos)) {
            (Some(Token::Lt), Some(Token::Lt)) => {
                return fixed(
                    "Petal has no `<<` operator; shift with `bit_shl(a, n)` (and `bit_shr(a, n)` \
                     for `>>`)",
                );
            }
            (Some(Token::Gt), Some(Token::Gt)) => {
                return fixed(
                    "Petal has no `>>` operator; shift with `bit_shr(a, n)` (and `bit_shl(a, n)` \
                     for `<<`)",
                );
            }
            (Some(Token::For), Some(Token::LBracket | Token::LBrace)) => {
                return fixed(
                    "a `for` binds one name, and takes no pattern: write `for p in pairs do` and \
                     take the item apart in the body with `match p` / `when [a, b] -> …`, or \
                     index it: `p[0]`, `p[1]` (`p.name` for a record)",
                );
            }
            (Some(Token::Let | Token::Var), Some(Token::LBracket | Token::LBrace)) => {
                return fixed(
                    "a `let` binds one name, and takes no pattern: take the value apart with \
                     `match p` / `when [a, b] -> …`, or index it: `let a = p[0]` (`p.name` for \
                     a record)",
                );
            }
            _ => {}
        }
        if let Some(prev) = pos.checked_sub(1)
            && let Some(Token::Ident(w)) = tok(prev)
        {
            match w.as_str() {
                "not" => return fixed("Petal spells logical not as `!`"),
                "and" => return fixed("Petal spells logical and as `&&`"),
                "or" => return fixed("Petal spells logical or as `||`"),
                _ => {}
            }
        }
        if matches!(tok(pos), Some(Token::End))
            && let Some(end) = self.arrow_lambda_end
            && end <= pos
            && (end..pos).all(|i| matches!(tok(i), Some(Token::Newline)))
        {
            return fixed(
                "an arrow lambda (`fn(x) -> expr`) takes no `end`; \
                 drop the `end`, or write the block form `fn(x) expr end`",
            );
        }
        // An `end` too many after a chain written with `else if`: the shape
        // source from before the `else if` token has, where the `if` was
        // nested in the `else` and each took an `end`.
        if matches!(tok(pos), Some(Token::End))
            && let Some(second) = self.else_if_second_end
            && second <= pos
        {
            let line = self.token_spans.get(second).map_or(0, |s| s.start.line);
            return Some(format!(
                "`else if` continues its `if` chain, and the whole chain takes one `end`: \
                 if the `end` at line {line} closed an `if` nested in an `else` \
                 (`else if … end end`, the old form), delete it, or {} [{}]",
                crate::migrate::RUN_HINT,
                crate::migrate::ELSE_IF_NESTING
            ));
        }
        None
    }

    /// A message that replaces the parser's own at `pos`, for a mistake whose
    /// generic error would lead with something misleading: an assignment as
    /// an arrow lambda's body (`fn(x) -> total += x`) otherwise reads as
    /// "Expected ',' between arguments", which sends the reader after a comma.
    fn replacement_message(&self, pos: usize) -> Option<String> {
        let tok = |i: usize| self.tokens.get(i);
        let prev = pos.checked_sub(1).and_then(tok);
        if matches!((prev, tok(pos)), (Some(Token::Arrow), Some(Token::Set))) {
            return Some(arrow_lambda_assignment_hint());
        }
        if matches!(
            tok(pos),
            Some(
                Token::Assign
                    | Token::PlusAssign
                    | Token::MinusAssign
                    | Token::StarAssign
                    | Token::SlashAssign
                    | Token::PercentAssign
                    | Token::ConcatAssign
                    | Token::CoalesceAssign
            )
        ) && self.arrow_lambda_end == Some(pos)
        {
            return Some(arrow_lambda_assignment_hint());
        }
        None
    }

    fn with_hint(&self, pos: usize, msg: String) -> String {
        if let Some(replaced) = self.replacement_message(pos) {
            return replaced;
        }
        match self.error_hint(pos) {
            Some(hint) => format!("{msg} — {hint}"),
            None => msg,
        }
    }

    /// Format an error at a specific token position.
    pub(super) fn error_at(&self, pos: usize, msg: String) -> String {
        let msg = self.with_hint(pos, msg);
        if pos < self.token_spans.len() {
            let span = self.token_spans[pos];
            if span.start.line > 0 {
                format!(
                    "{} [line {}, column {}]",
                    msg, span.start.line, span.start.column
                )
            } else {
                msg
            }
        } else {
            msg
        }
    }

    /// When `tok` (just consumed by [`Parser::expect_ident`]) is a keyword in
    /// the place of a name — `let when = …`, `fn f(end)`, `for when in …` —
    /// say that the word is reserved and suggest a rename. Only when the token
    /// after it is one a name is followed by, so a keyword that is merely in
    /// the wrong place (`for in xs`) is not told to rename itself.
    pub(super) fn reserved_word_note(&self, tok: &Token) -> Option<String> {
        let kw = crate::lexer::keyword_text(tok)?;
        if !matches!(
            self.peek(),
            Token::Assign
                | Token::Comma
                | Token::RParen
                | Token::RBracket
                | Token::RBrace
                | Token::Colon
                | Token::LParen
                | Token::In
                | Token::Newline
                | Token::Eof
        ) {
            return None;
        }
        let (role, examples) = match kw {
            "when" => (" (it starts a `match` arm)", "`at` or `when_`".to_string()),
            "end" => (" (it closes a block)", "`end_time` or `end_`".to_string()),
            "in" => (" (it is the `in` of a `for` loop)", "`inside` or `in_`".to_string()),
            "match" => (" (it starts a `match`)", "`found` or `match_`".to_string()),
            "state" => (" (it declares a state)", "`current` or `state_`".to_string()),
            _ => ("", format!("`{kw}_`")),
        };
        Some(format!(
            "`{kw}` is a reserved word{role}, so it cannot be used as a name; rename it, \
             e.g. {examples} (as a record field it is fine: `r.{kw}`, `{{{kw}: …}}`)"
        ))
    }
}

/// A line that starts between its block's column and the enclosing one's.
pub(super) fn partial_dedent_message(col: u32, block: u32, indent: u32) -> String {
    format!(
        "this line is indented less than its block, but more than the enclosing one: it \
         starts at column {col}, between column {indent} and the block's column {block}"
    )
}

/// The hint for an assignment written as the body of an arrow lambda
/// (`fn(x) -> total += x`, `fn(x) -> set total += x`): the body is one
/// expression, and an assignment is a statement.
fn arrow_lambda_assignment_hint() -> String {
    "An assignment cannot be the body of an arrow lambda: `fn(x) -> expr` takes one \
     expression, and an assignment is a statement. Write the block form \
     `fn(x) set total += x end`, with `var total = 0` declared outside, or use a `for` \
     loop (or `sum(xs)`)"
        .to_string()
}

/// A line under a `match` header that does not start with `when`.
pub(super) fn match_arm_without_when_message(got: &str) -> String {
    format!("Match arms start with `when`: write `when {got} -> …`")
}

/// A block opener followed by a line break and no indented line.
pub(super) fn missing_block_message(opener: &str, indent: u32) -> String {
    format!(
        "expected an indented block after {opener}: the next line must start right of \
         column {indent}, or the body goes on the same line"
    )
}

/// The error for `state(key) name = init`, the absolute keyed form of
/// `state`, removed on 2026-11-13 (deprecated 2026-10-22). It names what
/// replaces it and the tool that still reads it.
pub(crate) fn keyed_state_removed_message() -> String {
    format!(
        "`state(key)` was removed: a keyed slot ignored the call path, so it was a shared \
         global hidden in a function. Write one of: a keyed loop (`for t in xs key t.id do`, \
         with a plain `state` in its body) for per-item state; a top-level `state var` \
         holding a `Map()` (`set m[k] = v`) for state shared on purpose; `memo(key) name = \
         init` for a cache whose initializer reads only its key; or plain `state` (kept per \
         call path) for per-instance state. To rewrite the uses that can be rewritten \
         safely, {} [state-key-deprecated]",
        crate::migrate::RUN_HINT
    )
}

/// The parse error for the removed `config let` declaration (lifecycle
/// Phase 6, 2026-12-04): a setting is `let X = tunable(v)`, and
/// `petal migrate` (`config-let-deprecated`) rewrites the old form.
/// `name` is the declared name, when there is one.
pub(crate) fn config_let_removed_message(name: Option<&str>) -> String {
    let name = name.unwrap_or("X");
    format!(
        "`config let` was removed; write `let {name} = tunable(v)` (`petal migrate` \
         rewrites it)"
    )
}

/// The parse error for an `@` where an expression starts. `@` is reserved
/// for declaration annotations (docs/standard-docs/syntax/annotations.md); its old
/// meaning, the rebind operator (`f(@x)` for `x = f(x)`), was removed on
/// 2026-11-09 and `petal migrate` (`at-rebind`) rewrites it. `name`
/// is the identifier after the `@`, when there is one.
pub(crate) fn at_rebind_removed_message(name: Option<&str>) -> String {
    match name {
        Some(x) if crate::ast::ANNOTATION_NAMES.contains(&x) => format!(
            "`@` annotates a declaration and goes before `let` (`@{x} let NAME = …`). Inside \
             an expression, write the call: `{x}(…)`"
        ),
        Some(x) if crate::ast::COMPILE_TIME_ANNOTATIONS.contains(&x) => format!(
            "`@{x}` is not an expression: it documents a declaration and goes before it \
             (`@doc(\"…\") fn f()`, `@doc(\"…\") let NAME = …`)"
        ),
        Some(x) => format!(
            "`@{x}` is not an expression: `@` only annotates a declaration (`@tunable let \
             NAME = …`), and the `@` rebind operator was removed. Write `{x} = f({x})` \
             instead of `f(@{x})`; {}",
            crate::migrate::RUN_HINT
        ),
        None => format!(
            "`@` is not an expression (the old `f(@x)` rebind operator was removed: write \
             `x = f(x)`; {})",
            crate::migrate::RUN_HINT
        ),
    }
}

/// The error for `@` with no declaration after it (`@const` at the end of a
/// file, `@tunable 4`).
pub(super) const ANNOTATION_NEEDS_DECL: &str =
    "an annotation must be followed by a declaration (`let`, `pub let`)";

/// The error for `@` with only compile-time annotations (`@doc`) and no
/// declaration after it.
pub(super) const DOC_NEEDS_DECL: &str = "an annotation must be followed by a declaration (`fn`, `let`, \
     `var`, `state`, `memo`, `native fn`, `class` or `enum`)";

/// The error for a `@module_doc` anywhere but the top of a file.
pub(super) const MODULE_DOC_PLACEMENT: &str =
    "`@module_doc` goes at the top of the file, before imports";

/// The error for a value annotation `@name` on a function, class or enum
/// declaration (`what`), which takes only `@doc` (F1 in
/// docs/standard-docs/syntax/annotations.md).
pub(super) fn annotation_on_decl_message(name: &str, what: &str) -> String {
    if crate::ast::ANNOTATION_NAMES.contains(&name) {
        format!("`@{name}` annotates a `let`; {what} takes only `@doc`.")
    } else {
        format!("`@{name}` is not an annotation; {what} takes only `@doc`.")
    }
}

/// A parse error at `span`, in the parser's `[line N, column M]` form.
pub(super) fn error_at_span(span: SourceSpan, msg: String) -> String {
    if span.start.line > 0 {
        format!("{msg} [line {}, column {}]", span.start.line, span.start.column)
    } else {
        msg
    }
}

/// A token as it is written, for quoting code back in an error message.
pub(super) fn token_source_text(tok: &Token) -> String {
    match tok {
        Token::Ident(n) => n.clone(),
        Token::Int(n) => n.to_string(),
        Token::Float(x) => x.to_string(),
        Token::String(s) => format!("\"{s}\""),
        other => {
            if let Some(kw) = crate::lexer::keyword_text(other) {
                return kw.to_string();
            }
            let d = token_desc(other);
            d.trim_matches(|c| c == '\'' || c == '`').to_string()
        }
    }
}

/// The source text of a literal token, for an error message.
pub(super) fn literal_token_text(tok: &Token) -> Option<String> {
    Some(match tok {
        Token::Int(n) => n.to_string(),
        Token::Float(f) => format!("{f:?}"),
        Token::String(s) => format!("{s:?}"),
        Token::True => "true".to_string(),
        Token::False => "false".to_string(),
        Token::Nil => "nil".to_string(),
        _ => return None,
    })
}

use super::*;

fn tokenize(src: &str) -> Vec<Token> {
    let mut lexer = Lexer::new(src);
    lexer.tokenize().expect("tokenize failed");
    lexer
        .tokens
        .into_iter()
        .filter(|t| !matches!(t, Token::Newline | Token::Eof))
        .collect()
}

/// `?` is both a predicate-identifier suffix (`is_valid?`) and the head of
/// two operators, so the identifier scanner has to stop before `??` and
/// before `?.`. Without the `?.` case `rec?.missing` lexed as the single
/// identifier `rec?` and died with "Undefined variable: rec?".
#[test]
fn question_splits_from_identifiers_for_both_operators() {
    assert_eq!(
        tokenize("rec?.missing"),
        vec![
            Token::Ident("rec".into()),
            Token::QuestionDot,
            Token::Ident("missing".into()),
        ]
    );
    assert_eq!(
        tokenize("rows?.[0]"),
        vec![
            Token::Ident("rows".into()),
            Token::QuestionDot,
            Token::LBracket,
            Token::Int(0),
            Token::RBracket,
        ]
    );
    // A predicate name keeps its `?`, including right before a `??`.
    assert_eq!(tokenize("ok?"), vec![Token::Ident("ok?".into())]);
    assert_eq!(
        tokenize("ok? ?? 1"),
        vec![
            Token::Ident("ok?".into()),
            Token::DoubleQuestion,
            Token::Int(1),
        ]
    );
    assert_eq!(
        tokenize("a??b"),
        vec![
            Token::Ident("a".into()),
            Token::DoubleQuestion,
            Token::Ident("b".into()),
        ]
    );
}

// ---- KEYWORDS / keyword_token agreement -------------------------------
//
// `KEYWORDS` is a hand-written const sitting next to a hand-written
// `match`. A const that can drift from the match it documents would be no
// better than the five drifted lists `core/tests/all/keyword_sync.rs` exists to
// police, so these two tests pin them together in both directions.

#[test]
fn keywords_const_agrees_with_keyword_token() {
    for kw in KEYWORDS {
        assert!(
            keyword_token(kw).is_some(),
            "KEYWORDS lists `{kw}` but keyword_token() does not recognize it"
        );
    }
    for kw in CONTEXTUAL_KEYWORDS {
        assert!(
            keyword_token(kw).is_none(),
            "`{kw}` is documented as contextual but the lexer hard-keywords it"
        );
    }
    // Also lexes as a plain identifier end-to-end.
    for kw in CONTEXTUAL_KEYWORDS {
        assert_eq!(tokenize(kw), vec![Token::Ident((*kw).to_string())]);
    }
}

/// The reverse direction: scrape the arms of `keyword_token` out of
/// lexer/mod.rs and assert the set matches `KEYWORDS` exactly. Deliberately
/// line-agnostic so rustfmt may reflow the match however it likes.
#[test]
fn keyword_token_arms_match_keywords_const() {
    let src = include_str!("mod.rs");
    let body_start = src
        .find("pub fn keyword_token")
        .expect("keyword_token not found in lexer/mod.rs");
    let body = &src[body_start..];
    let body_end = body.find("\n}").expect("keyword_token body not terminated");
    let body = &body[..body_end];

    // Arms look like `"let" => Token::Let,`. Splitting on `"` makes every
    // odd-indexed chunk a string literal; keep it when the text that
    // follows starts the `=> Token::` arrow.
    let mut scraped = std::collections::BTreeSet::new();
    let parts: Vec<&str> = body.split('"').collect();
    for i in (1..parts.len()).step_by(2) {
        let after = parts.get(i + 1).copied().unwrap_or("");
        if after.trim_start().starts_with("=> Token::") {
            scraped.insert(parts[i].to_string());
        }
    }

    let expected: std::collections::BTreeSet<String> =
        KEYWORDS.iter().map(|s| s.to_string()).collect();
    assert!(
        scraped.len() > 20,
        "scraper found only {} arms — it has stopped working, not the code",
        scraped.len()
    );
    assert_eq!(scraped, expected);
}

#[test]
fn lex_integer_literal() {
    assert_eq!(tokenize("42"), vec![Token::Int(42)]);
}

#[test]
fn lex_float_literal() {
    assert_eq!(tokenize("3.25"), vec![Token::Float(3.25)]);
}

#[test]
fn lex_float_without_leading_zero() {
    assert_eq!(tokenize(".001"), vec![Token::Float(0.001)]);
    assert_eq!(tokenize(".5"), vec![Token::Float(0.5)]);
    // Leading-dot float inside an expression
    assert_eq!(
        tokenize("x + .5"),
        vec![Token::Ident("x".into()), Token::Plus, Token::Float(0.5)]
    );
    // A bare dot (method access / range) must still lex as before
    assert_eq!(
        tokenize("a.b"),
        vec![
            Token::Ident("a".into()),
            Token::Dot,
            Token::Ident("b".into())
        ]
    );
    assert_eq!(
        tokenize("1..3"),
        vec![Token::Int(1), Token::DotDot, Token::Int(3)]
    );
}

#[test]
fn lex_string_literal() {
    assert_eq!(tokenize(r#""hello""#), vec![Token::String("hello".into())]);
}

#[test]
fn lex_keywords() {
    let tokens = tokenize(
        "let var set fn if else for in while match return break continue state enum end then do elsif when",
    );
    assert_eq!(
        tokens,
        vec![
            Token::Let,
            Token::Var,
            Token::Set,
            Token::Fn,
            Token::If,
            Token::Else,
            Token::For,
            Token::In,
            Token::While,
            Token::Match,
            Token::Return,
            Token::Break,
            Token::Continue,
            Token::State,
            Token::Enum,
            Token::End,
            Token::Then,
            Token::Do,
            Token::Elsif,
            Token::When,
        ]
    );
}

#[test]
fn lex_operators() {
    let tokens = tokenize("+ - * / % ++ == != < <= > >= && || !");
    assert_eq!(
        tokens,
        vec![
            Token::Plus,
            Token::Minus,
            Token::Star,
            Token::Slash,
            Token::Percent,
            Token::PlusPlus,
            Token::Eq,
            Token::Ne,
            Token::Lt,
            Token::Le,
            Token::Gt,
            Token::Ge,
            Token::And,
            Token::Or,
            Token::Bang,
        ]
    );
}

#[test]
fn lex_compound_assignment() {
    let tokens = tokenize("+= -= *= /= %= ++= ??=");
    assert_eq!(
        tokens,
        vec![
            Token::PlusAssign,
            Token::MinusAssign,
            Token::StarAssign,
            Token::SlashAssign,
            Token::PercentAssign,
            Token::ConcatAssign,
            Token::CoalesceAssign,
        ]
    );
}

#[test]
fn lex_delimiters() {
    let tokens = tokenize("( ) { } [ ] , . :");
    assert_eq!(
        tokens,
        vec![
            Token::LParen,
            Token::RParen,
            Token::LBrace,
            Token::RBrace,
            Token::LBracket,
            Token::RBracket,
            Token::Comma,
            Token::Dot,
            Token::Colon,
        ]
    );
}

#[test]
fn lex_arrow_and_pipe() {
    let tokens = tokenize("-> |>");
    assert_eq!(tokens, vec![Token::Arrow, Token::Pipe]);
}

#[test]
fn lex_bar() {
    let tokens = tokenize("a | b || c |> d");
    assert_eq!(
        tokens,
        vec![
            Token::Ident("a".into()),
            Token::Bar,
            Token::Ident("b".into()),
            Token::Or,
            Token::Ident("c".into()),
            Token::Pipe,
            Token::Ident("d".into()),
        ]
    );
}

#[test]
fn lex_identifier() {
    assert_eq!(tokenize("foo_bar"), vec![Token::Ident("foo_bar".into())]);
}

#[test]
fn lex_skips_comments() {
    let tokens = tokenize("42 // this is a comment\n7");
    assert_eq!(tokens, vec![Token::Int(42), Token::Int(7)]);
}

#[test]
fn lex_skips_block_comments() {
    let tokens = tokenize("42 /* one */ + /* two\nlines */ 7");
    assert_eq!(tokens, vec![Token::Int(42), Token::Plus, Token::Int(7)]);
    // The line break inside a block comment is not a `Newline` token.
    let mut lexer = Lexer::new("1 /*\n*/ 2");
    lexer.tokenize().unwrap();
    assert!(!lexer.tokens.contains(&Token::Newline));
}

#[test]
fn lex_comment_lines_in_element_children() {
    let tokens = tokenize("<g>\n  // c\n  hi\n  /* d */\n  {/* e */}</g>");
    assert_eq!(
        tokens,
        vec![
            Token::JsxOpenStart,
            Token::JsxTagName("g".into()),
            Token::Gt,
            Token::JsxText("hi".into()),
            Token::LBrace,
            Token::RBrace,
            Token::JsxCloseStart,
            Token::JsxTagName("g".into()),
        ]
    );
    // Not first on its line: still text.
    let tokens = tokenize("<g>a // b</g>");
    assert!(tokens.contains(&Token::JsxText("a // b".into())));
}

#[test]
fn lex_string_interp() {
    let tokens = tokenize(r#""hello {name}""#);
    assert_eq!(
        tokens,
        vec![
            Token::InterpStart,
            Token::String("hello ".into()),
            Token::Ident("name".into()),
            Token::String(String::new()),
            Token::InterpEnd,
        ]
    );
}

#[test]
fn lex_booleans_and_nil() {
    let tokens = tokenize("true false nil");
    assert_eq!(tokens, vec![Token::True, Token::False, Token::Nil]);
}

#[test]
fn collapse_jsx_whitespace_single_line() {
    assert_eq!(collapse_jsx_whitespace("hello world"), "hello world");
}

#[test]
fn collapse_jsx_whitespace_multiline() {
    assert_eq!(
        collapse_jsx_whitespace("\n  hello\n  world\n"),
        "hello world"
    );
    // Only whitespace at a line break goes: the text's outer edges stay.
    assert_eq!(
        collapse_jsx_whitespace("  hello\n  world  "),
        "  hello world  "
    );
}

#[test]
fn collapse_jsx_whitespace_keeps_space_beside_a_hole() {
    // `<p>\n  Hi {name}\n</p>`: the text before the hole keeps its space.
    assert_eq!(collapse_jsx_whitespace("\n  Hi "), "Hi ");
    // ...and so does text after a nested tag.
    assert_eq!(collapse_jsx_whitespace(" text\n"), " text");
    assert_eq!(collapse_jsx_whitespace("\n  \n  "), "");
    assert_eq!(collapse_jsx_whitespace("a\r\n  b"), "a b");
}

#[test]
fn lex_jsx_open_tag_across_lines() {
    let tokens = tokenize("<div\n  a=\"x\"\n  b={1}\n/>");
    assert_eq!(
        tokens,
        vec![
            Token::JsxOpenStart,
            Token::JsxTagName("div".into()),
            Token::Ident("a".into()),
            Token::Assign,
            Token::String("x".into()),
            Token::Ident("b".into()),
            Token::Assign,
            Token::LBrace,
            Token::Int(1),
            Token::RBrace,
            Token::JsxSelfClose,
        ]
    );
}

#[test]
fn collapse_jsx_whitespace_blank_lines() {
    assert_eq!(collapse_jsx_whitespace("a\n\n\nb"), "a b");
}

#[test]
fn lex_jsx_attr_expr_with_gt() {
    // `>` inside a JSX attribute expression `{...}` is a comparison
    // operator, not the tag's closing delimiter.
    let tokens = tokenize("<div expr={x > 1}/>");
    assert_eq!(
        tokens,
        vec![
            Token::JsxOpenStart,
            Token::JsxTagName("div".into()),
            Token::Ident("expr".into()),
            Token::Assign,
            Token::LBrace,
            Token::Ident("x".into()),
            Token::Gt,
            Token::Int(1),
            Token::RBrace,
            Token::JsxSelfClose,
        ]
    );
}

#[test]
fn lex_jsx_attr_expr_with_self_close_inside() {
    // A `/>` sequence inside a JSX attribute expression must not be
    // mistaken for the tag's self-close.
    let tokens = tokenize("<div expr={6 / 2 > 1}/>");
    assert_eq!(
        tokens,
        vec![
            Token::JsxOpenStart,
            Token::JsxTagName("div".into()),
            Token::Ident("expr".into()),
            Token::Assign,
            Token::LBrace,
            Token::Int(6),
            Token::Slash,
            Token::Int(2),
            Token::Gt,
            Token::Int(1),
            Token::RBrace,
            Token::JsxSelfClose,
        ]
    );
}
// ---- numeric literals -------------------------------------------------

#[test]
fn lexes_scientific_notation() {
    assert_eq!(tokenize("1e9"), vec![Token::Float(1e9)]);
    assert_eq!(tokenize("1.0e9"), vec![Token::Float(1e9)]);
    assert_eq!(tokenize("1.5e-3"), vec![Token::Float(1.5e-3)]);
    assert_eq!(tokenize("2E+4"), vec![Token::Float(2e4)]);
    assert_eq!(tokenize(".5e2"), vec![Token::Float(50.0)]);
}

#[test]
fn exponent_needs_a_digit_to_be_one() {
    // `e` with nothing numeric after it is an identifier, not an exponent.
    assert_eq!(
        tokenize("1 e"),
        vec![Token::Int(1), Token::Ident("e".into())]
    );
    assert_eq!(
        tokenize("1.method"),
        vec![Token::Int(1), Token::Dot, Token::Ident("method".into())]
    );
}

// ---- keyword_text -----------------------------------------------------

#[test]
fn keyword_text_inverts_keyword_token() {
    for kw in KEYWORDS {
        let tok = keyword_token(kw).expect("keyword");
        assert_eq!(keyword_text(&tok), Some(*kw));
    }
    assert_eq!(keyword_text(&Token::Ident("when".into())), None);
    assert_eq!(keyword_text(&Token::Plus), None);
}

// ---- escaped quotes inside an interpolation hole ----------------------

#[test]
fn escaped_quotes_open_a_string_inside_a_hole() {
    let escaped = tokenize(r#""v {if t then \"a\" else \"b\" end}""#);
    let bare = tokenize(r#""v {if t then "a" else "b" end}""#);
    assert_eq!(escaped, bare);
}

#[test]
fn a_backslash_outside_a_hole_is_still_an_error() {
    let mut lexer = Lexer::new("let x = \\");
    assert!(lexer.tokenize().is_err());
}

#[test]
fn escaped_quotes_work_in_a_jsx_hole() {
    let escaped = tokenize(r#"<t>{b ?? \"q\"}</t>"#);
    let bare = tokenize(r#"<t>{b ?? "q"}</t>"#);
    assert_eq!(escaped, bare);
}

// ---- `:f80` color literals (docs/standard-docs/syntax/indentation.md) --------

fn colors(src: &str) -> Vec<String> {
    tokenize(src)
        .into_iter()
        .filter_map(|t| match t {
            Token::Color(hex) => Some(hex),
            _ => None,
        })
        .collect()
}

#[test]
fn a_colon_after_a_value_or_a_name_stays_a_separator() {
    for src in [
        "{x:100}",
        "f(a:fff)",
        "let c:add = 1",
        "{x:100, y:abc}",
        "fn f(a:fade) a end",
        "import ui:add",
        "{\"k\":fff}",
        "xs[0]:fff",
        "f():abc",
        "{a: {}:fff}",
        "{nil:000}",
        "{end:000}",
        ":fff:000",
    ] {
        let toks = tokenize(src);
        let n = colors(src).len();
        assert_eq!(n, usize::from(src == ":fff:000"), "{src}: {toks:?}");
        assert!(toks.contains(&Token::Colon), "{src}: {toks:?}");
    }
}

#[test]
fn a_colon_where_a_value_starts_is_a_color() {
    for (src, want) in [
        ("{tint: :000}", vec!["000"]),
        ("{tint::000}", vec!["000"]),
        ("f(:f80)", vec!["f80"]),
        ("let c = :fff", vec!["fff"]),
        ("match c\n  when :fff -> 1\nend", vec!["fff"]),
        ("draw(r, color: :ff8800aa)", vec!["ff8800aa"]),
        ("[:abc, :ABCD, :a1b2c3]", vec!["abc", "ABCD", "a1b2c3"]),
        ("if c then :111 else :222 end", vec!["111", "222"]),
        ("return :fade", vec!["fade"]),
        ("a ?? :add", vec!["add"]),
        ("x == :bad", vec!["bad"]),
        (":fff", vec!["fff"]),
        ("x =\n  :fff", vec!["fff"]),
        ("\"{:f80}\"", vec!["f80"]),
        ("<rect fill=:f80 stroke={:000} />", vec!["f80", "000"]),
        ("f(:fff.r)", vec!["fff"]),
    ] {
        assert_eq!(colors(src), want, "{src}: {:?}", tokenize(src));
    }
}

#[test]
fn a_colon_color_needs_3_4_6_or_8_hex_digits_and_a_word_end() {
    for src in [
        "import m: add_one",
        "{a: :ff}",
        "{a: :fffff}",
        "{a: :fffffff}",
        "{a: :fffffffff}",
        "{a: :fade_in}",
        "{a: :abcx}",
        "{a: :xyz}",
        "{a: :fff?}",
    ] {
        assert!(colors(src).is_empty(), "{src}: {:?}", tokenize(src));
    }
}

#[test]
fn the_legacy_lexer_reads_both_color_spellings_as_the_same_token() {
    let mut legacy = Lexer::new("let c = #F80a").legacy();
    let mut both = tokenize("let c = :F80a");
    both.push(Token::Eof);
    assert_eq!(both, legacy.tokenize().unwrap().to_vec());
    assert_eq!(legacy.legacy_colors.len(), 1);
    let mut lexer = Lexer::new("x = :ff8800");
    lexer.tokenize().unwrap();
    let span = lexer.token_spans[2];
    assert_eq!((span.start.column, span.end.column), (5, 12));
}

// ---- `else if` ----------------------------------------------------------

#[test]
fn else_if_on_one_line_is_one_token_spanning_both_words() {
    assert_eq!(
        tokenize("if a then 1 else if b then 2 end"),
        vec![
            Token::If,
            Token::Ident("a".into()),
            Token::Then,
            Token::Int(1),
            Token::ElseIf,
            Token::Ident("b".into()),
            Token::Then,
            Token::Int(2),
            Token::End,
        ]
    );
    // Its text is the source as written: any run of spaces and tabs.
    let mut lexer = Lexer::new("else \t  if x");
    lexer.tokenize().unwrap();
    assert_eq!(lexer.tokens[0], Token::ElseIf);
    let span = lexer.token_spans[0];
    assert_eq!((span.start.offset, span.end.offset), (0, 10));
    assert_eq!((lexer.token_spans[1].start.line, lexer.token_spans[1].start.column), (1, 12));
    // `elsif` is its old spelling, a token of its own.
    assert_eq!(tokenize("elsif"), vec![Token::Elsif]);
}

#[test]
fn else_and_if_are_merged_only_across_blanks() {
    // A line break: an `else` block that holds an `if`.
    assert_eq!(tokenize("else\nif"), vec![Token::Else, Token::If]);
    assert_eq!(tokenize("else  \n  if"), vec![Token::Else, Token::If]);
    // A comment between them.
    assert_eq!(tokenize("else /* c */ if"), vec![Token::Else, Token::If]);
    assert_eq!(tokenize("else # c\nif"), vec![Token::Else, Token::If]);
    // `if` must be the whole word.
    assert_eq!(tokenize("else iffy"), vec![Token::Else, Token::Ident("iffy".into())]);
    assert_eq!(tokenize("else if_ok"), vec![Token::Else, Token::Ident("if_ok".into())]);
    assert_eq!(tokenize("else if?"), vec![Token::Else, Token::Ident("if?".into())]);
    assert_eq!(tokenize("else if("), vec![Token::ElseIf, Token::LParen]);
    assert_eq!(tokenize("else if"), vec![Token::ElseIf]);
    // A field named `else` is a name.
    assert_eq!(
        tokenize("r.else if"),
        vec![Token::Ident("r".into()), Token::Dot, Token::Else, Token::If]
    );
    // The other order is two keywords.
    assert_eq!(tokenize("if else"), vec![Token::If, Token::Else]);
}

#[test]
fn the_legacy_lexer_leaves_else_if_as_two_tokens() {
    for mut lexer in [Lexer::new("else if x").legacy(), Lexer::new("else if x").unmerged_else_if()] {
        assert_eq!(
            lexer.tokenize().unwrap().to_vec(),
            vec![Token::Else, Token::If, Token::Ident("x".into()), Token::Eof]
        );
    }
    // Only the legacy mode reads a `#` color; `unmerged_else_if` lexes
    // everything else as the language does.
    assert!(Lexer::new("let c = #f80").unmerged_else_if().tokenize().is_err());
}

// ---- `#` comments ------------------------------------------------------

#[test]
fn hash_starts_a_line_comment() {
    assert_eq!(
        tokenize("# header\nlet x = 1 # one\n#\n#no space\nx"),
        tokenize("\nlet x = 1\n\n\nx")
    );
    // Both markers are comments; `//` is the deprecated one.
    assert_eq!(tokenize("let x = 1 // one # two"), tokenize("let x = 1"));
    assert_eq!(tokenize("let x = 1 # one // two"), tokenize("let x = 1"));
}

#[test]
fn a_shebang_line_is_a_comment() {
    assert_eq!(tokenize("#!/usr/bin/env petal run\nprint(1)"), tokenize("\nprint(1)"));
}

#[test]
fn hash_in_a_string_is_text() {
    assert_eq!(
        tokenize("let css = \"#ff8800\" # orange"),
        vec![
            Token::Let,
            Token::Ident("css".into()),
            Token::Assign,
            Token::String("#ff8800".into()),
        ]
    );
    assert_eq!(tokenize("\"\"\"\n#define K 1\n\"\"\""), vec![Token::String("\n#define K 1\n".into())]);
}

#[test]
fn hash_then_a_color_shaped_word_is_an_error_not_a_comment() {
    for src in ["let c = a ?? #fff", "#f80a", "x = #FF8800\n", "#12345678 trailing", "f(#abc)"] {
        let err = tokenize_err(src);
        assert!(err.contains("is no longer a color literal"), "{src}: {err}");
        assert!(err.contains("petal migrate"), "{src}: {err}");
    }
    let err = tokenize_err("let a = 1\n  x = #f80");
    assert!(err.contains("`#f80`") && err.contains("write `:f80` (or `# f80` for a comment)"), "{err}");
    assert!(err.contains("[line 2, column 7]"), "{err}");
    // Not color-shaped: the word goes on, or has no color's length.
    for src in ["#fade_in the title", "#ab", "#12345", "#abcdefg", "#fffx", "# fff", "#f80?", "#-fff"] {
        assert_eq!(tokenize(src), vec![], "{src}");
    }
}

#[test]
fn hash_is_a_comment_in_a_tag_and_in_a_multi_line_hole_but_text_in_children() {
    // In an open tag, between attributes.
    assert_eq!(
        tokenize("<rect # the box\n  w={1} />"),
        tokenize("<rect\n  w={1} />")
    );
    // In a hole of element children.
    assert_eq!(
        tokenize("<col>{\n  # pick one\n  a\n}</col>"),
        tokenize("<col>{\n\n  a\n}</col>")
    );
    // A children line that starts with `#` is text.
    assert_eq!(
        tokenize("<p>\n  # of items\n</p>"),
        vec![
            Token::JsxOpenStart,
            Token::JsxTagName("p".into()),
            Token::Gt,
            Token::JsxText("# of items".into()),
            Token::JsxCloseStart,
            Token::JsxTagName("p".into()),
        ]
    );
    assert_eq!(tokenize("<p>#fff</p>")[3], Token::JsxText("#fff".into()));
}

#[test]
fn a_slash_comment_line_in_children_is_recorded() {
    let mut lexer = Lexer::new("<p>\n  // note\n  text // not one\n</p> // nor this\n");
    lexer.tokenize().unwrap();
    assert_eq!(lexer.jsx_line_comments, vec![6]);
}

#[test]
fn a_line_is_measured_at_the_comment_or_text_that_starts_it() {
    let columns = |src: &str| {
        let mut lexer = Lexer::new(src);
        lexer.tokenize().unwrap();
        let mut out = Vec::new();
        for (i, tok) in lexer.tokens.iter().enumerate() {
            if lexer.token_first_on_line[i] {
                out.push((format!("{tok:?}"), lexer.token_layout_column[i], lexer.token_tab_indented[i]));
            }
        }
        out
    };
    let ident = |name: &str| format!("{:?}", Token::Ident(name.to_string()));
    // A token is measured where it starts…
    assert_eq!(columns("a\n  b\n"), [(ident("a"), 1, false), (ident("b"), 3, false)]);
    // …unless `/* … */` comments start its line, on it or above it.
    assert_eq!(
        columns("  /* x */ /* y */ a\n /* two\nlines */ b\nc /* not\n leading */ d\n"),
        [(ident("a"), 3, false), (ident("b"), 2, false), (ident("c"), 1, false), (ident("d"), 13, false)]
    );
    // A tab in front of the comment is a tab in the indentation; one
    // between the comment and the token is not.
    assert_eq!(
        columns("\t/* x */ a\n  /* y */\tb\n"),
        [(ident("a"), 2, true), (ident("b"), 3, false)]
    );
    // A hole after element text on its line is measured at the text.
    let holes = columns("<p>\n    some text {x}\n  {y}\n</p>\n");
    let braces: Vec<u32> = holes
        .iter()
        .filter(|(tok, _, _)| *tok == format!("{:?}", Token::LBrace))
        .map(|(_, column, _)| *column)
        .collect();
    assert_eq!(braces, [5, 3]);
}

#[test]
fn hash_comments_are_line_comment_trivia() {
    let src = "# a\nlet x = 1 # b\n";
    let mut lexer = Lexer::new(src);
    lexer.tokenize().unwrap();
    let comments: Vec<&str> = lexer
        .token_leading_trivia
        .iter()
        .flatten()
        .filter(|t| t.kind == crate::trivia::TriviaKind::LineComment)
        .map(|t| t.text.as_str())
        .collect();
    assert_eq!(comments, vec!["# a", "# b"]);
    assert_eq!(crate::trivia::reconstruct(src, &lexer.token_spans), src);
}

// ---- a literal `{` in a double-quoted string --------------------------

fn tokenize_err(src: &str) -> String {
    let mut lexer = Lexer::new(src);
    lexer
        .tokenize()
        .expect_err("expected the lexer to reject this")
}

/// The reported bug: a bare-brace literal near the top of a file made every
/// later non-ASCII character in a string blow up. The blame must land on
/// the brace's own line, and nothing downstream may be touched.
#[test]
fn a_bare_brace_string_is_rejected_at_the_brace() {
    let err = tokenize_err("let open = \"{\"\nprint(\"mid · dot\")\n");
    assert!(err.contains("[line 1, column 13]"), "{err}");
    assert!(err.contains("interpolation hole"), "{err}");
    assert!(err.contains(r#""""{""""#), "{err}");
}

/// The one-line spelling used to lex *silently* into an interpolation of
/// the constant string `" ++ name ++ "`.
#[test]
fn a_bare_brace_between_concatenations_is_rejected() {
    let err = tokenize_err(r#"let tok = "{" ++ name ++ "}""#);
    assert!(err.contains("[line 1, column 12]"), "{err}");
    assert!(err.contains("interpolation hole"), "{err}");
}

/// The two spellings the diagnostic recommends must both still work, and
/// must not disturb the non-ASCII characters that used to be blamed.
#[test]
fn the_suggested_literal_brace_spellings_still_lex() {
    assert_eq!(
        tokenize(r#""a\{b}c""#),
        vec![Token::String("a{b}c".to_string())]
    );
    assert_eq!(tokenize(r#""""{""""#), vec![Token::String("{".to_string())]);
    assert_eq!(
        tokenize("\"a\\{b}c\"\n\"mid · dot\"\n\"dash — here\"\n\"arrow ↑ up\"")
            .into_iter()
            .filter(|t| matches!(t, Token::String(_)))
            .count(),
        4
    );
}

/// A hole whose *first* token is a string but which goes on to do something
/// is a real interpolation, not a mis-lexed brace.
#[test]
fn a_hole_that_starts_with_a_string_but_computes_is_kept() {
    let toks = tokenize(r#""{"pre" ++ x}""#);
    assert!(toks.contains(&Token::PlusPlus), "{toks:?}");
}

/// A string opened inside a hole may not run past the end of its line —
/// that runaway is what inverted quote parity for the rest of the file.
#[test]
fn a_string_inside_a_hole_may_not_cross_a_newline() {
    let err = tokenize_err("\"{ x ++ \"y\nz\" }\"");
    assert!(err.contains("must close on the same line"), "{err}");
    assert!(err.contains("[line 1, column 9]"), "{err}");
}

/// An unrelated error inside a hole that opens with a string must still be
/// reported as itself, not swallowed by the literal-brace diagnostic.
#[test]
fn a_real_error_after_a_nested_string_is_not_masked() {
    let err = tokenize_err(r#""{"a" ++ &}""#);
    assert!(err.contains("Unexpected character '&'"), "{err}");
}

fn string_token(src: &str) -> String {
    match tokenize(src).into_iter().find(|t| matches!(t, Token::String(_))) {
        Some(Token::String(s)) => s,
        other => panic!("no string token in {src:?}: {other:?}"),
    }
}

#[test]
fn escapes_r_0_and_unicode() {
    assert_eq!(string_token(r#""a\rb""#), "a\rb");
    assert_eq!(string_token(r#""\0""#), "\0");
    assert_eq!(string_token(r#""\u{e9}\u{1F600}x""#), "é😀x");
    assert_eq!(string_token(r#""\u{D}""#), "\r");
}

#[test]
fn an_unknown_escape_is_kept_and_recorded() {
    let mut lexer = Lexer::new(r#"let p = "\d+\q""#);
    lexer.tokenize().unwrap();
    assert!(lexer.tokens.contains(&Token::String("\\d+\\q".to_string())));
    let found: Vec<(u32, char)> =
        lexer.unknown_escapes.iter().map(|(span, c)| (span.start.column, *c)).collect();
    assert_eq!(found, [(10, 'd'), (13, 'q')]);
}

#[test]
fn a_bad_unicode_escape_is_an_error() {
    let err = tokenize_err(r#""\u{zz}""#);
    assert!(err.contains("Invalid unicode escape `\\u{zz}`"), "{err}");
    let err = tokenize_err(r#""\u{d""#);
    assert!(err.contains("no closing `}`"), "{err}");
    let err = tokenize_err(r#""\u{D800}""#);
    assert!(err.contains("not a Unicode code point"), "{err}");
    let err = tokenize_err(r#""\u{1234567}""#);
    assert!(err.contains("one to six hex digits"), "{err}");
}

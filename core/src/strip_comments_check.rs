//! Proof that stripping comments from the embedded Petal sources is safe.
//!
//! A wasm build embeds the bundled packages and the std prelude with their
//! whole-line comments blanked (`core/build_support/strip_comments.rs`,
//! applied by `core/build.rs`). That rule works on lines, not tokens, so this
//! test lexes every embedded file before and after stripping and requires the
//! same tokens at the same line and column — a `//` line inside a multi-line
//! string, say, would change a token and fail here rather than in a browser.
//! The same goes for `strip_docs`, which must remove exactly the doc
//! annotations' tokens.

#[path = "../build_support/strip_comments.rs"]
mod strip_comments;

use crate::lexer::Lexer;

/// Every embedded `.ptl`: `(label, source)`.
fn embedded_sources() -> Vec<(String, &'static str)> {
    let mut out = vec![
        (
            "prelude/std.ptl".to_string(),
            include_str!("../prelude/std.ptl"),
        ),
    ];
    for package in crate::bundled::BUNDLED_PACKAGES {
        for (path, source) in package.sources() {
            out.push((format!("{}/{path}", package.name), source));
        }
    }
    out
}

/// Tokens with their start and end line/column. Byte offsets move when
/// comments go, so they are left out, and so is a newline token's start
/// column: it starts where its line's text ends, which is where a blanked
/// comment used to end.
fn lex(label: &str, source: &str) -> Vec<(crate::lexer::Token, [u32; 4])> {
    let mut lexer = Lexer::new(source);
    lexer
        .tokenize()
        .unwrap_or_else(|e| panic!("{label} does not lex: {e}"));
    lexer
        .tokens
        .into_iter()
        .zip(lexer.token_spans)
        .map(|(t, s)| {
            let start_column = if t == crate::lexer::Token::Newline {
                0
            } else {
                s.start.column
            };
            (t, [s.start.line, start_column, s.end.line, s.end.column])
        })
        .collect()
}

#[test]
fn stripped_embedded_sources_lex_to_the_same_tokens_at_the_same_positions() {
    let sources = embedded_sources();
    assert!(
        sources.len() > 10,
        "found only {} embedded sources",
        sources.len()
    );
    for (label, source) in sources {
        let stripped = strip_comments::strip_comments(source);
        assert_eq!(
            source.split('\n').count(),
            stripped.split('\n').count(),
            "{label}: stripping changed the line count"
        );
        assert_eq!(
            lex(&label, source),
            lex(&label, &stripped),
            "{label}: stripping comments changed its tokens or their positions"
        );
    }
}

#[test]
fn strip_blanks_comment_lines_and_keeps_everything_else() {
    let src = "// header\nlet x = 1 // trailing\n    // indented\n\nfn f() end   \n";
    assert_eq!(
        strip_comments::strip_comments(src),
        "\nlet x = 1 // trailing\n\n\nfn f() end\n"
    );
}

#[test]
fn strip_keeps_the_lines_of_a_raw_string_verbatim() {
    let src = "# note\n@doc(\"\"\"Body.  \n\"\"\", example: \"\"\"\n  f(1)   # 2  \n  # done\n\"\"\")\nfn f(x) x end  \n";
    assert_eq!(
        strip_comments::strip_comments(src),
        "\n@doc(\"\"\"Body.  \n\"\"\", example: \"\"\"\n  f(1)   # 2  \n  # done\n\"\"\")\nfn f(x) x end\n"
    );
}

/// The tokens of `lex` outside `@doc(…)` / `@module_doc(…)`, newlines left
/// out: a blanked annotation leaves its line breaks behind.
fn without_docs(tokens: Vec<(crate::lexer::Token, [u32; 4])>) -> Vec<(crate::lexer::Token, [u32; 4])> {
    use crate::lexer::Token;
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let is_doc = tokens[i].0 == Token::At
            && matches!(tokens.get(i + 1), Some((Token::Ident(name), _)) if name == "doc" || name == "module_doc")
            && matches!(tokens.get(i + 2), Some((Token::LParen, _)));
        if is_doc {
            i += 3;
            let mut depth = 1;
            while depth > 0 {
                match tokens[i].0 {
                    Token::LParen => depth += 1,
                    Token::RParen => depth -= 1,
                    _ => {}
                }
                i += 1;
            }
            continue;
        }
        if tokens[i].0 != Token::Newline {
            out.push(tokens[i].clone());
        }
        i += 1;
    }
    out
}

#[test]
fn embedded_sources_without_docs_keep_every_other_token_in_place() {
    for (label, source) in embedded_sources() {
        let stripped = strip_comments::strip_docs(&strip_comments::strip_comments(source));
        assert_eq!(source.split('\n').count(), stripped.split('\n').count(), "{label}: line count");
        assert!(!stripped.contains("@doc(") && !stripped.contains("@module_doc("), "{label}: a doc is left");
        let drop_end = |mut t: Vec<_>| {
            // Eof sits after the last text, which moved if that was a comment.
            t.pop();
            t
        };
        assert_eq!(
            drop_end(without_docs(lex(&label, source))),
            drop_end(without_docs(lex(&label, &stripped))),
            "{label}: stripping docs changed another token or its position"
        );
        let parse = |text: &str| {
            crate::cst::parse_source(text, crate::source_map::FileId(0))
                .unwrap_or_else(|e| panic!("{label} does not parse: {e}"))
                .1
                .len()
        };
        assert_eq!(parse(source), parse(&stripped), "{label}: statement count");
    }
}

#[test]
fn strip_docs_pads_code_on_the_annotation_line_and_skips_strings() {
    let src = "@doc(\"\"\"A ) b\n# x\n\"\"\", example: \"f(\\\"(\")\nfn f() end\n@doc(\"d\") let x = \"@doc(\"\n";
    let want = format!("\n\n\nfn f() end\n{}let x = \"@doc(\"\n", " ".repeat(10));
    assert_eq!(strip_comments::strip_docs(src), want);
    assert_eq!(strip_comments::strip_docs("@doc(\"open\""), "@doc(\"open\"");
}

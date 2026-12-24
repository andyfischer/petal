//! Comment and doc stripping for the Petal sources embedded in a wasm build.
//!
//! Shared by `core/build.rs` (which applies it to every embedded `.ptl` when
//! the target is wasm32) and by a test in the crate (`src/strip_comments_check.rs`),
//! which lexes every embedded file before and after stripping and requires the
//! same tokens at the same line and column. Keep this file free of anything
//! but `std` so both can include it with `#[path]`.
//!
//! The rule is deliberately conservative:
//!
//! - a line whose first non-blank characters are `# ` (or a lone `#`, or the
//!   deprecated `//`) becomes an empty line;
//! - every other line loses its trailing whitespace and is otherwise kept;
//! - except that a line inside, opening or closing a `"""` raw string is kept
//!   verbatim (a `@doc` example's `# …` lines are string content).
//!
//! Lines are never removed, so every token keeps its line number, and nothing
//! before a token on its line changes, so it keeps its column too: error
//! positions inside an embedded module read the same as in the repository
//! file. A comment after code on the same line is left alone (telling it
//! apart from a `#` inside a string needs the real lexer). A `#` directly
//! followed by text is left alone too: that is what a `#define` line of a
//! GLSL raw string looks like. Raw strings are found by counting `"""` on
//! each line, which a `"""` inside an ordinary string or a trailing comment
//! can fool, and a line inside a multi-line `"…"` string that starts with
//! `# ` is still blanked — which is why the check test lexes the result
//! rather than trusting this rule.
//!
//! [`strip_docs`] then blanks the `@doc(…)` and `@module_doc(…)` annotations,
//! more than half of the embedded text. Only tools read them (`petal package doc`,
//! the LSP), and `fn_info(f).doc`, which is `nil` for a bundled function in
//! such a build. Positions are kept the same way: lines stay, and code after
//! an annotation on its line is padded to its column.

/// `source` with its whole-line `# ` (and `//`) comments blanked and trailing whitespace
/// trimmed. Line count and every token's line and column are unchanged.
///
/// A line that starts inside a `"""` raw string, or that opens or closes
/// one, is kept verbatim: a `@doc` example is a raw string whose lines are
/// often the example's own `# …` comments, and its trailing whitespace is
/// part of the string.
pub fn strip_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len() / 2);
    let mut lines = source.split('\n').peekable();
    let mut in_raw_string = false;
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        let hash = trimmed
            .strip_prefix('#')
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace));
        let triple_quotes = line.matches("\"\"\"").count();
        if in_raw_string || triple_quotes > 0 {
            out.push_str(line);
            in_raw_string ^= triple_quotes % 2 == 1;
        } else if !(hash || trimmed.starts_with("//")) {
            out.push_str(line.trim_end());
        }
        if lines.peek().is_some() {
            out.push('\n');
        }
    }
    out
}

/// `source` with every `@doc(…)` and `@module_doc(…)` blanked. Line count and
/// every other token's line and column are unchanged. Text this cannot follow
/// (an annotation that never closes) is returned as it is.
pub fn strip_docs(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let mut out = String::with_capacity(source.len());
    let mut i = 0;
    while i < chars.len() {
        let opens = ["@doc(", "@module_doc("].into_iter().find(|word| starts_with(&chars, i, word));
        if let Some(word) = opens {
            let mut at = i + word.len();
            let mut depth = 1;
            while depth > 0 {
                match chars.get(at) {
                    None => return source.to_string(),
                    Some('(') => depth += 1,
                    Some(')') => depth -= 1,
                    _ => {}
                }
                at = skip_lexeme(&chars, at);
            }
            out.extend(chars[i..at].iter().map(|&c| if c == '\n' { '\n' } else { ' ' }));
            // Spaces only matter before code on the annotation's last line.
            i = at;
            let rest = chars[i..].iter().take_while(|&&c| c != '\n');
            if rest.clone().all(|c| c.is_whitespace()) {
                i += rest.count();
                out.truncate(out.trim_end_matches(' ').len());
            }
        } else {
            let next = skip_lexeme(&chars, i);
            out.extend(&chars[i..next]);
            i = next;
        }
    }
    // The annotation's inner lines are runs of spaces now.
    let mut in_raw_string = false;
    let lines: Vec<&str> = out
        .split('\n')
        .map(|line| {
            let keep = in_raw_string;
            in_raw_string ^= line.matches("\"\"\"").count() % 2 == 1;
            if !keep && line.trim().is_empty() { "" } else { line }
        })
        .collect();
    lines.join("\n")
}

fn starts_with(chars: &[char], at: usize, word: &str) -> bool {
    word.chars().enumerate().all(|(k, c)| chars.get(at + k) == Some(&c))
}

/// The index after the string, raw string or comment that starts at `at`, or
/// after the one character there.
fn skip_lexeme(chars: &[char], at: usize) -> usize {
    let end = chars.len();
    if starts_with(chars, at, "\"\"\"") {
        return (at + 3..end).find(|&k| starts_with(chars, k, "\"\"\"")).map_or(end, |k| k + 3);
    }
    match chars.get(at) {
        Some('"') => {
            let mut k = at + 1;
            while k < end && chars[k] != '"' {
                k += if chars[k] == '\\' { 2 } else { 1 };
            }
            (k + 1).min(end)
        }
        Some('#') if chars.get(at + 1).is_none_or(|c| c.is_whitespace()) => {
            (at..end).find(|&k| chars[k] == '\n').unwrap_or(end)
        }
        _ => at + 1,
    }
}

//! Migrations — the declaration keywords `const` and `config` become
//! annotation functions (docs/tasks/lifecycle-annotation-functions-refactor.md).
//!
//! ```text
//! const COSTS = map(TILES, cost)       =>   let COSTS = const(map(TILES, cost))
//! pub const ART = "../art"             =>   pub let ART = const("../art")
//! config let SPEED = 4.0               =>   let SPEED = tunable(4.0)
//! pub config let G = tunable(9.8, 0)   =>   pub let G = tunable(9.8, 0)
//! ```
//!
//! - **`const-decl-deprecated`**: `const X = e` → `let X = const(e)`. The
//!   wrapper always goes on, literals included, so no check is lost (open
//!   question 3 of the plan).
//! - **`config-let-deprecated`**: `config let X = v` → `let X = tunable(v)`,
//!   or only the `config` dropped when `v` is already a `tunable(…)` call.
//!
//! Since Phase 5 of the plan the compiler warns about `const X = e`
//! ([`deprecated_lifecycle_decls`], pointing at `petal migrate-old-code`; a
//! `petal-lint-ignore` naming the rule silences the warning and keeps the
//! migration off the site).
//!
//! `config let` was removed from the parser on 2026-12-04 (Phase 6): its
//! parse error names `petal migrate-old-code`, and this module keeps the
//! only reading of it. [`config_heads`] finds each `config` + `let` with the
//! lexer, and [`config_heads_as_let`] respells the pair as `let` padded with
//! spaces, every offset unchanged, so the file parses and the declaration is
//! the `let` the rewrite edits. The migrations' parse ([`super::reparse`])
//! and the compile gates read the file that way. A
//! `petal-lint-ignore config-let-deprecated` still keeps the migration off a
//! site, which then stays a parse error.
//!
//! Two things `export-to-pub` ([`super::export_to_pub`]) never needed:
//!
//! - **a closing `)`** after the initializer, which may end lines below the
//!   keyword (a multi-line table);
//! - **re-padding trailing comments.** The rewrite grows a line (`const X =`
//!   → `let X = const(`…`)` is five columns longer) or shrinks it
//!   (`config let X = tunable(…)` loses seven). A trailing comment keeps its
//!   column, and when a line's code would reach it, the whole aligned group
//!   (adjacent lines whose comments share a column, as `petal fmt` groups
//!   them) moves right together to one space past the longest code. Untouched
//!   lines of the group are padded too.

use std::collections::{BTreeMap, HashMap};

use crate::ast::{Expr, ExprVisitor, Stmt, StmtKind, walk_stmt};
use crate::lexer::{Lexer, Token};
use crate::lint::Fix;
use crate::rewrite::Splice;
use crate::static_value::tunable_args;

use super::CONST_DECL_DEPRECATED;

/// The modifier of the removed `config let`. An ordinary identifier to the
/// language; only this module reads it as the old form.
const CONFIG_KEYWORD: &str = "config";

/// One removed `config let` head in a source: char offsets of `config` and
/// of the end of its `let`.
#[derive(Clone, Copy)]
struct ConfigHead {
    config: usize,
    let_end: usize,
}

/// Every `config let` head in `source`: a `config` identifier token followed
/// on the same line by `let`, with only spaces or tabs between. A `config`
/// in a string or a comment is not a token, and `let config = …` is not a
/// head. A source that does not lex has none.
fn config_heads(source: &str) -> Vec<ConfigHead> {
    if !source.contains(CONFIG_KEYWORD) {
        return Vec::new();
    }
    let mut lexer = Lexer::new(source).without_trivia();
    if lexer.tokenize().is_err() {
        return Vec::new();
    }
    let chars: Vec<char> = source.chars().collect();
    let toks: Vec<(&Token, usize, usize)> = lexer
        .tokens_with_spans()
        .map(|(t, s)| (t, s.start.offset as usize, s.end.offset as usize))
        .collect();
    toks.windows(2)
        .filter_map(|w| match (w[0].0, w[1].0) {
            (Token::Ident(word), Token::Let)
                if word == CONFIG_KEYWORD
                    && chars
                        .get(w[0].2..w[1].1)
                        .is_some_and(|gap| !gap.is_empty() && gap.iter().all(|c| matches!(c, ' ' | '\t'))) =>
            {
                Some(ConfigHead {
                    config: w[0].1,
                    let_end: w[1].2,
                })
            }
            _ => None,
        })
        .collect()
}

/// `source` with each removed `config let` respelled `let` and padded with
/// spaces to the same length (`config let X` reads `let        X`): every
/// offset unchanged, and each declaration a `let` whose statement starts
/// where its `config` did. Not the same program (the binding is no longer a
/// setting); what the migrations plan against and the compile gates compile
/// on the original's side. A source with no head comes back as it is.
pub(super) fn config_heads_as_let(source: &str) -> String {
    let heads = config_heads(source);
    if heads.is_empty() {
        return source.to_string();
    }
    let mut chars: Vec<char> = source.chars().collect();
    for h in heads {
        for (i, c) in chars[h.config..h.let_end].iter_mut().enumerate() {
            *c = "let".chars().nth(i).unwrap_or(' ');
        }
    }
    chars.into_iter().collect()
}

/// Whether `source` still holds a `config let`.
pub(super) fn has_config_heads(source: &str) -> bool {
    !config_heads(source).is_empty()
}

/// Which rewrite a site takes.
enum Kind {
    Const,
    Config { already_tunable: bool },
}

/// One declaration to rewrite: where it is reported and its code edits
/// (keyword and wrapper, before any comment padding).
struct Site {
    kind: Kind,
    anchor: usize,
    name: String,
    edits: Vec<Splice>,
}

/// Plan `const-decl-deprecated` over the top-level `stmts`, parsed from
/// `chars` ([`super::reparse`]).
pub(super) fn plan_const_fixes(stmts: &[Stmt], chars: &[char]) -> Result<Vec<Fix>, String> {
    let decls: Vec<&Stmt> = stmts
        .iter()
        .filter(|s| matches!(s.kind, StmtKind::Let { is_const: true, .. }))
        .collect();
    plan_decl_fixes(&decls, chars, true)
}

/// Plan `config-let-deprecated` over `source`: each `config let` the lexer
/// finds ([`config_heads`]), at any depth, on the parse that reads it as a
/// `let` ([`super::reparse`]).
pub(super) fn plan_config_fixes(source: &str) -> Result<Vec<Fix>, String> {
    let heads = config_heads(source);
    if heads.is_empty() {
        return Ok(Vec::new());
    }
    let (chars, stmts) = super::reparse(source)?;
    // The `let` statements a head opens: its `config` sits between the
    // statement's start (which may be `pub` or an annotation) and its value.
    struct Lets<'a> {
        heads: &'a [ConfigHead],
        found: Vec<Stmt>,
    }
    impl ExprVisitor for Lets<'_> {
        fn visit_stmt(&mut self, s: &Stmt) {
            if let StmtKind::Let { value, .. } = &s.kind {
                let (start, end) = (s.span.start.offset as usize, value.span.start.offset as usize);
                if self.heads.iter().any(|h| (start..end).contains(&h.config)) {
                    self.found.push(s.clone());
                }
            }
            walk_stmt(self, s);
        }
    }
    let mut lets = Lets {
        heads: &heads,
        found: Vec::new(),
    };
    for s in &stmts {
        lets.visit_stmt(s);
    }
    let decls: Vec<&Stmt> = lets.found.iter().collect();
    plan_decl_fixes(&decls, &chars, false)
}

/// Plan the rewrites of one rule over the declarations `decls`, from
/// `chars`: `const-decl-deprecated` when `consts`, else
/// `config-let-deprecated`. A site whose keyword is not where the statement
/// says it is (which the parser does not produce) is reported without a fix.
///
/// The two rules are planned one after the other, each over the text the
/// one before left: a comment group holding both kinds of line is
/// re-padded by each in turn.
fn plan_decl_fixes(decls: &[&Stmt], chars: &[char], consts: bool) -> Result<Vec<Fix>, String> {
    let mut sites = Vec::new();
    let mut out = Vec::new();
    for &stmt in decls {
        let StmtKind::Let { name, value, .. } = &stmt.kind else {
            continue;
        };
        match plan_site(stmt, name, value, consts, chars) {
            Some(site) => sites.push(site),
            None => out.push(Fix {
                anchor: stmt.span.start.offset as usize,
                message: message(consts, false, name),
                splices: Vec::new(),
            }),
        }
    }

    let source: String = chars.iter().collect();
    let mut padding = plan_comment_padding(&source, chars, &sites)?;
    for (i, site) in sites.into_iter().enumerate() {
        let mut splices = site.edits;
        splices.extend(padding.remove(&i).unwrap_or_default());
        let already = matches!(site.kind, Kind::Config { already_tunable: true });
        out.push(Fix {
            anchor: site.anchor,
            message: message(consts, already, &site.name),
            splices,
        });
    }
    out.sort_by_key(|f| f.anchor);
    Ok(out)
}

fn message(is_const: bool, already_tunable: bool, name: &str) -> String {
    if is_const {
        format!("`const {name} = e` is deprecated; write `let {name} = const(e)`")
    } else if already_tunable {
        format!("`config let` was removed; `tunable(…)` already makes `{name}` a setting: drop `config`")
    } else {
        format!("`config let {name} = v` was removed; write `let {name} = tunable(v)`")
    }
}

/// The code edits for one `const` or `config let` statement.
fn plan_site(stmt: &Stmt, name: &str, value: &Expr, is_const: bool, chars: &[char]) -> Option<Site> {
    if crate::ast::is_annotation_call(value) {
        return plan_annotated_site(stmt, name, value, is_const, chars);
    }
    let start = stmt.span.start.offset as usize;
    let mut at = start;
    if stmt.exported {
        // `pub` or `export`, then the space before the keyword.
        at = skip_word(chars, at)?;
        at = skip_blanks(chars, at)?;
    }
    // The initializer as written: from the first char after the `=` to the
    // end of the statement. The value's own span leaves out grouping parens
    // (`(a) ++ b` starts at `a`), so it cannot give the edges.
    let eq = at + chars[at..].iter().position(|c| *c == '=')?;
    let mut value_start = eq + 1;
    while value_start < chars.len() && chars[value_start].is_whitespace() {
        value_start += 1;
    }
    let value_end = stmt.span.end.offset as usize;
    if value_end > chars.len()
        || value_start >= value_end
        || value_start > value.span.start.offset as usize
    {
        return None;
    }
    let mut edits = Vec::new();
    let kind = if is_const {
        if !word_at(chars, at, "const") {
            return None;
        }
        edits.push(Splice {
            start: at,
            end: at + "const".len(),
            text: "let".to_string(),
        });
        edits.push(insert(value_start, "const("));
        edits.push(insert(value_end, ")"));
        Kind::Const
    } else {
        if !word_at(chars, at, CONFIG_KEYWORD) {
            return None;
        }
        // `config` and the blanks after it, so `let` takes its place.
        let after = skip_blanks(chars, at + CONFIG_KEYWORD.len())?;
        if !word_at(chars, after, "let") {
            return None;
        }
        edits.push(Splice {
            start: at,
            end: after,
            text: String::new(),
        });
        let already_tunable = tunable_args(value).is_some();
        if !already_tunable {
            edits.push(insert(value_start, "tunable("));
            edits.push(insert(value_end, ")"));
        }
        Kind::Config { already_tunable }
    };
    Some(Site {
        kind,
        anchor: start,
        name: name.to_string(),
        edits,
    })
}

/// [`plan_site`] for a declaration written with `@` annotations
/// (docs/proposals/annotation-syntax.md): `@tunable const X = 4` is
/// `const X = tunable(4)`, so the rewrite keeps it in the `@` form and adds
/// the annotation outermost, `@const @tunable let X = 4`, rather than
/// wrapping the value (which would put `const(…)` innermost). The keyword is
/// found in the token stream, past the annotations.
fn plan_annotated_site(stmt: &Stmt, name: &str, value: &Expr, is_const: bool, chars: &[char]) -> Option<Site> {
    let start = stmt.span.start.offset as usize;
    let source: String = chars.iter().collect();
    let mut lexer = crate::lexer::Lexer::new(&source);
    lexer.tokenize().ok()?;
    let tokens: Vec<(&Token, usize)> = lexer
        .tokens_with_spans()
        .map(|(t, span)| (t, span.start.offset as usize))
        .skip_while(|(_, at)| *at < start)
        .take_while(|(_, at)| *at < value.span.start.offset as usize)
        .collect();
    let keyword = tokens.iter().enumerate().find_map(|(i, (t, at))| {
        let next = tokens.get(i + 1).map(|(t, _)| *t);
        // The name of an `@const` annotation is a `const` token as well.
        if i > 0 && matches!(tokens[i - 1].0, Token::At) {
            return None;
        }
        match t {
            Token::Const if is_const && !matches!(next, Some(Token::LParen)) => Some(*at),
            Token::Ident(w) if !is_const && w == CONFIG_KEYWORD && matches!(next, Some(Token::Let)) => {
                Some(*at)
            }
            _ => None,
        }
    })?;
    let mut edits = Vec::new();
    let kind = if is_const {
        edits.push(insert(start, "@const "));
        edits.push(Splice {
            start: keyword,
            end: keyword + "const".len(),
            text: "let".to_string(),
        });
        Kind::Const
    } else {
        let after = skip_blanks(chars, keyword + CONFIG_KEYWORD.len())?;
        let already_tunable = tunable_args(value).is_some();
        if !already_tunable {
            edits.push(insert(start, "@tunable "));
        }
        edits.push(Splice {
            start: keyword,
            end: after,
            text: String::new(),
        });
        Kind::Config { already_tunable }
    };
    Some(Site {
        kind,
        anchor: start,
        name: name.to_string(),
        edits,
    })
}

fn insert(at: usize, text: &str) -> Splice {
    Splice {
        start: at,
        end: at,
        text: text.to_string(),
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Is the whole word at `at` exactly `word`?
fn word_at(chars: &[char], at: usize, word: &str) -> bool {
    let end = at + word.chars().count();
    end <= chars.len()
        && chars[at..end].iter().copied().eq(word.chars())
        && chars.get(end).is_none_or(|c| !is_word_char(*c))
}

/// The offset just past the word at `at`, if there is one.
fn skip_word(chars: &[char], at: usize) -> Option<usize> {
    let mut i = at;
    while i < chars.len() && is_word_char(chars[i]) {
        i += 1;
    }
    (i > at).then_some(i)
}

/// The offset past the spaces and tabs at `at`; at least one is required.
fn skip_blanks(chars: &[char], at: usize) -> Option<usize> {
    let mut i = at;
    while i < chars.len() && matches!(chars[i], ' ' | '\t') {
        i += 1;
    }
    (i > at).then_some(i)
}

/// Comment re-padding: per site index, the splices that keep trailing
/// comments aligned once every site's edits are applied. A line's padding
/// goes with the site that edits that line; an untouched line in a moved
/// group goes with the group's first site.
fn plan_comment_padding(
    source: &str,
    chars: &[char],
    sites: &[Site],
) -> Result<HashMap<usize, Vec<Splice>>, String> {
    let comments = crate::fmt::trailing_comments(source)?;
    let lines = crate::line_index::LineIndex::from_chars(chars);
    let line_of = |offset: usize| lines.line_of(offset);

    // Per 0-based line: the net growth from every edit on it, and the first
    // site that edits it.
    let mut growth: BTreeMap<usize, isize> = BTreeMap::new();
    let mut owner: HashMap<usize, usize> = HashMap::new();
    for (i, site) in sites.iter().enumerate() {
        for e in &site.edits {
            let line = line_of(e.start);
            *growth.entry(line).or_default() +=
                e.text.chars().count() as isize - (e.end - e.start) as isize;
            owner.entry(line).or_insert(i);
        }
    }

    let mut out: HashMap<usize, Vec<Splice>> = HashMap::new();
    let col = |line: usize| comments.get(line).copied().flatten();
    let mut done_to = 0usize;
    for (&line, _) in growth.iter() {
        if line < done_to || col(line).is_none() {
            continue;
        }
        let (_, group_col) = col(line).unwrap();
        let in_group = |l: usize| col(l).is_some_and(|(_, c)| c == group_col);
        let mut first = line;
        while first > 0 && in_group(first - 1) {
            first -= 1;
        }
        let mut last = line;
        while last + 1 < comments.len() && in_group(last + 1) {
            last += 1;
        }
        done_to = last + 1;
        let grown = |l: usize| growth.get(&l).copied().unwrap_or(0);
        // The comments keep their column unless code would reach it; then
        // the group moves to one space past the longest line.
        let target = (first..=last)
            .map(|l| (col(l).unwrap().0 as isize + grown(l) + 1) as usize)
            .max()
            .unwrap_or(group_col)
            .max(group_col);
        let group_owner = (first..=last).find_map(|l| owner.get(&l).copied());
        for l in first..=last {
            let (code_end, comment_col) = col(l).unwrap();
            let new_end = (code_end as isize + grown(l)) as usize;
            if (comment_col as isize + grown(l)) as usize == target {
                continue;
            }
            let Some(site) = owner.get(&l).copied().or(group_owner) else {
                continue;
            };
            let base = lines.line_start(l);
            out.entry(site).or_default().push(Splice {
                start: base + code_end,
                end: base + comment_col,
                text: " ".repeat(target - new_end),
            });
        }
    }
    // Splices of one fix in source order; padding after an insert at the
    // same offset (the `)` at the end of the code) keeps that order.
    for splices in out.values_mut() {
        splices.sort_by_key(|s| s.start);
    }
    Ok(out)
}

/// The compiler's deprecation warning for the `const` keyword (Phase 5): one
/// per top-level `const X = e`, worded as the migration words it, pointing at
/// `petal migrate-old-code`, and tagged `[const-decl-deprecated]`. Silenced
/// with `// petal-lint-ignore const-decl-deprecated` on the line before or
/// trailing on the line (or `petal-lint-ignore-file`), which keeps the
/// migration off it too.
///
/// Only top-level statements, as the migration: a nested `const` is already
/// an error (`misplaced_const_decls`).
pub(crate) fn deprecated_lifecycle_decls(stmts: &[Stmt], source: &str) -> Vec<crate::diagnostic::Diagnostic> {
    let mut out = Vec::new();
    let mut ignores = None;
    for stmt in stmts {
        let StmtKind::Let {
            name,
            value,
            is_const: true,
            ..
        } = &stmt.kind
        else {
            continue;
        };
        let rule = CONST_DECL_DEPRECATED;
        // A file whose comments do not scan is reported in full.
        let ignores = ignores.get_or_insert_with(|| crate::lint::Ignores::scan(source).ok());
        let line = (stmt.span.start.line as usize).saturating_sub(1);
        if ignores.as_ref().is_some_and(|i| i.suppresses(rule, line)) {
            continue;
        }
        // The caret goes under `const X =`, not under a long table.
        let mut head = stmt.span;
        if value.span.file == stmt.span.file && value.span.start.offset > stmt.span.start.offset {
            head.end = value.span.start;
        }
        out.push(crate::diagnostic::Diagnostic::new(
            head,
            format!("{}; {} [{rule}]", message(true, false, name), super::RUN_HINT),
        ));
    }
    out
}

/// Rewrite every `const` declaration and `config let` in `source` into the
/// annotation form, exactly as the two migrations plan it, with no compile
/// gate and no `petal-lint-ignore`: the library entry for a sweep and for the
/// fixture tests. `petal migrate-old-code` goes through
/// [`super::migrate_source`].
pub fn migrate_lifecycle_keywords(source: &str) -> Result<String, String> {
    let (chars, stmts) = super::reparse(source)?;
    let text = super::apply_fixes(&chars, &plan_const_fixes(&stmts, &chars)?);
    let chars: Vec<char> = text.chars().collect();
    Ok(super::apply_fixes(&chars, &plan_config_fixes(&text)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn migrate(src: &str) -> String {
        let out = migrate_lifecycle_keywords(src).expect("migrate");
        // The fix of a fixed file is empty.
        assert_eq!(
            migrate_lifecycle_keywords(&out).expect("re-migrate"),
            out,
            "not a fixed point"
        );
        let (_tree, stmts) = crate::rewrite::parse_ast(&out).expect("fixed file parses");
        let chars: Vec<char> = out.chars().collect();
        assert!(plan_const_fixes(&stmts, &chars).unwrap().is_empty(), "{out}");
        assert!(plan_config_fixes(&out).unwrap().is_empty(), "{out}");
        out
    }

    #[test]
    fn const_scalar() {
        assert_eq!(migrate("const N = 4\n"), "let N = const(4)\n");
        assert_eq!(migrate("pub const ART = \"../art\"\n"), "pub let ART = const(\"../art\")\n");
        assert_eq!(migrate("export const N = -1\n"), "export let N = const(-1)\n");
    }

    #[test]
    fn const_computed() {
        assert_eq!(
            migrate("const COSTS = map(TILES, fn(t) -> t.cost)\n"),
            "let COSTS = const(map(TILES, fn(t) -> t.cost))\n"
        );
        assert_eq!(migrate("const S = A + B * 2\n"), "let S = const(A + B * 2)\n");
        // Grouping parens at either edge belong to the initializer.
        assert_eq!(migrate("const S = (A) ++ B\n"), "let S = const((A) ++ B)\n");
        assert_eq!(migrate("const S = (A + B) * 2\n"), "let S = const((A + B) * 2)\n");
        assert_eq!(migrate("config let S = (1)\n"), "let S = tunable((1))\n");
        assert_eq!(
            migrate("const S = A * (B + 1) // s\n"),
            "let S = const(A * (B + 1)) // s\n"
        );
    }

    #[test]
    fn const_record_and_list() {
        assert_eq!(
            migrate("const P = {x: 1, y: [2, 3]}\n"),
            "let P = const({x: 1, y: [2, 3]})\n"
        );
        assert_eq!(migrate("const L = [1, 2, 3]\n"), "let L = const([1, 2, 3])\n");
    }

    #[test]
    fn const_multi_line() {
        let src = "const PALETTE = [\n  :101418, :ff2e88,\n]\nprint(PALETTE)\n";
        assert_eq!(
            migrate(src),
            "let PALETTE = const([\n  :101418, :ff2e88,\n])\nprint(PALETTE)\n"
        );
        let src = "const T = {\n  a: 1, // one\n  b: 2,\n} // table\n";
        assert_eq!(migrate(src), "let T = const({\n  a: 1, // one\n  b: 2,\n}) // table\n");
    }

    #[test]
    fn const_typed() {
        assert_eq!(migrate("const N: int = 4\n"), "let N: int = const(4)\n");
        assert_eq!(
            migrate("pub const XS: list = [1, 2]\n"),
            "pub let XS: list = const([1, 2])\n"
        );
    }

    #[test]
    fn config_scalar_record_list() {
        assert_eq!(migrate("config let SPEED = 4.0\n"), "let SPEED = tunable(4.0)\n");
        assert_eq!(
            migrate("pub config let START = \"title\"\n"),
            "pub let START = tunable(\"title\")\n"
        );
        assert_eq!(
            migrate("config let C = {r: 1, g: 0.5}\n"),
            "let C = tunable({r: 1, g: 0.5})\n"
        );
        assert_eq!(migrate("config let L = [1, 2]\n"), "let L = tunable([1, 2])\n");
        assert_eq!(migrate("config let N: float = 2.5\n"), "let N: float = tunable(2.5)\n");
    }

    #[test]
    fn config_multi_line() {
        let src = "config let BLOOM = {\n  amount: 0.4,\n  radius: 3,\n}\n";
        assert_eq!(
            migrate(src),
            "let BLOOM = tunable({\n  amount: 0.4,\n  radius: 3,\n})\n"
        );
    }

    #[test]
    fn config_already_tunable_drops_config_only() {
        assert_eq!(
            migrate("pub config let G = tunable(9.8, 0, 20)\n"),
            "pub let G = tunable(9.8, 0, 20)\n"
        );
        assert_eq!(
            migrate("config let M = tunable(\"a\", options: [\"a\", \"b\"])\n"),
            "let M = tunable(\"a\", options: [\"a\", \"b\"])\n"
        );
    }

    #[test]
    fn a_lone_trailing_comment_keeps_its_column() {
        // Room in front of the comment: it stays put.
        assert_eq!(
            migrate("const N = 4            // four\n"),
            "let N = const(4)       // four\n"
        );
        // No room: one space past the code.
        assert_eq!(migrate("const N = 4 // four\n"), "let N = const(4) // four\n");
        // Shrinking: padded to stay where it was.
        assert_eq!(
            migrate("config let G = tunable(1) // g\n"),
            "let G = tunable(1)        // g\n"
        );
    }

    #[test]
    fn an_aligned_group_moves_together() {
        // A table: the code reaches the column, so the group moves right as
        // one, untouched lines included, to one space past the longest code.
        let src = "config let A = 1   // a\n\
                   config let BB = 22 // b\n\
                   let CCC = 3        // c, untouched\n";
        assert_eq!(
            migrate(src),
            "let A = tunable(1)   // a\n\
             let BB = tunable(22) // b\n\
             let CCC = 3          // c, untouched\n"
        );
        // Fits in the slack: nothing else moves.
        let src = "const A = 1           // a\n\
                   let BBBBBB = 2        // b\n";
        assert_eq!(
            migrate(src),
            "let A = const(1)      // a\n\
             let BBBBBB = 2        // b\n"
        );
        // A shrinking line in a group keeps the column with its neighbours.
        let src = "config let G = tunable(1) // g\n\
                   let HHHHHHHHHHHHHHHHH = 2 // h\n";
        assert_eq!(
            migrate(src),
            "let G = tunable(1)        // g\n\
             let HHHHHHHHHHHHHHHHH = 2 // h\n"
        );
    }

    #[test]
    fn an_annotated_declaration_gets_the_annotation_outermost() {
        // `@tunable const X = 4` is `const X = tunable(4)`: the rewrite must
        // mean `const(tunable(4))`, so it adds `@const` in front rather than
        // wrapping the value.
        assert_eq!(migrate("@tunable const X = 4\n"), "@const @tunable let X = 4\n");
        assert_eq!(migrate("@rigid\npub const G = 9.8\n"), "@const @rigid\npub let G = 9.8\n");
        assert_eq!(migrate("@rigid config let G = 9.8\n"), "@tunable @rigid let G = 9.8\n");
        assert_eq!(migrate("@tunable(0, 9) config let N = 4\n"), "@tunable(0, 9) let N = 4\n");
    }

    #[test]
    fn an_at_const_annotation_is_not_the_const_keyword() {
        // The `const` of an `@const` annotation is a `const` token too; the
        // keyword the rewrite turns into `let` is the declaration's.
        assert_eq!(migrate("@const const X = 4\n"), "@const @const let X = 4\n");
        assert_eq!(migrate("@const\nconst X = [1]\n"), "@const @const\nlet X = [1]\n");
        assert_eq!(migrate("@const @tunable pub const X = 4\n"), "@const @const @tunable pub let X = 4\n");
    }

    #[test]
    fn strings_and_annotations_are_not_declarations() {
        // `const` inside a string, a `const(…)` call and a `config` name are
        // left alone.
        let src = "let S = \"const X = 1\"\nlet T = const([1])\nlet config = 2\n";
        assert_eq!(migrate(src), src);
    }

    #[test]
    fn a_rewritten_file_compiles_to_the_same_constants() {
        let src = "const BASE = 10\n\
                   pub const TABLE = map([1, 2], fn(x) -> x * BASE) // computed\n\
                   config let SPEED = 4.0\n\
                   print(TABLE, SPEED)\n";
        let out = migrate(src);
        // `config let` no longer parses: the original as the old compiler
        // read it, a `let`.
        let original = config_heads_as_let(src);
        let opts = crate::lint::LintOptions::default();
        crate::lint::compiles(&original, &opts).expect("original compiles");
        crate::lint::compiles(&out, &opts).expect("rewrite compiles");
        assert_eq!(
            crate::static_value::static_values(&original).unwrap(),
            crate::static_value::static_values(&out).unwrap()
        );
    }

    #[test]
    fn nested_and_annotated_heads_and_a_name_called_config() {
        // A `config let` in a function body was legal (a DM preference
        // there); it is rewritten like a top-level one.
        assert_eq!(
            migrate("fn f()\n  config let k = 2\n  k\nend\nprint(f())\n"),
            "fn f()\n  let k = tunable(2)\n  k\nend\nprint(f())\n"
        );
        // `config` as a name, next to a head.
        assert_eq!(
            migrate("let config = {w: 1}\nconfig let W = config.w\nfn config2() 1 end\n"),
            "let config = {w: 1}\nlet W = tunable(config.w)\nfn config2() 1 end\n"
        );
        // Only spaces between `config` and `let`: a line break is no head.
        assert!(config_heads("print(config)\nlet x = 1\n").is_empty());
    }

    #[test]
    fn the_heads_read_as_let_with_every_offset_unchanged() {
        let src = "config let A = 1\npub config  let B = tunable(2)\n@rigid config let C = 3\n";
        let read = config_heads_as_let(src);
        assert_eq!(read, "let        A = 1\npub let         B = tunable(2)\n@rigid let        C = 3\n");
        assert_eq!(read.chars().count(), src.chars().count());
        crate::rewrite::parse_ast(&read).expect("reads as today's syntax");
        assert!(has_config_heads(src) && !has_config_heads(&read));
    }

    #[test]
    fn the_compiler_warns_about_const_and_config_let_does_not_parse() {
        let src = "const N = 4\n// petal-lint-ignore const-decl-deprecated\nconst QUIET = 1\nlet OK = tunable(1)\nlet K = const(2)\nprint(N + QUIET + OK + K)\n";
        let mut env = crate::env::Env::new();
        let pid = env.load_program(src).expect("load");
        let found: Vec<(u32, String)> = env
            .get_program(pid)
            .unwrap()
            .warnings
            .iter()
            .map(|d| (d.span.start.line, d.message.clone()))
            .collect();
        assert_eq!(
            found,
            [(
                1,
                "`const N = e` is deprecated; write `let N = const(e)`; run `petal migrate-old-code` \
                 [const-decl-deprecated]"
                    .to_string()
            )]
        );
        let err = crate::env::Env::new()
            .load_program("config let SPEED = 2.5\nprint(SPEED)\n")
            .expect_err("config let no longer parses");
        assert!(
            err.contains(
                "`config let` was removed; write `let SPEED = tunable(v)` (`petal migrate-old-code` \
                 rewrites it)"
            ),
            "{err}"
        );
    }
}

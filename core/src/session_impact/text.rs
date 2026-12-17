//! Levels 1 and 2: what changed in each file, as text and as syntax.
//!
//! The syntax level is [`crate::source_diff`] as hot reload uses it, plus
//! the two things the later levels need from it: the regions of each side's
//! text the edit wrote (the seeds of the dataflow walk) and the name of the
//! declaration every edit is inside of.

use crate::cold_sort::ColdSort;
use std::path::{Path, PathBuf};

use crate::ast::Literal;
use crate::source_diff::{
    self, ConstructEdit as Edit, ConstructKind, SourceChange, TopConstruct,
};
use crate::source_map::FileId;

use super::{Caveat, ConstructEdit, Ctx, FileImpact, Hunk, Level, LiteralWrite, ValueEdit, module_of};

/// A stretch of one side's text the session wrote, as char offsets (the
/// unit spans count in).
#[derive(Debug, Clone, Copy)]
pub(crate) enum Region {
    Span(u32, u32),
    /// The whole file: an added or removed file, or one whose change could
    /// not be classified.
    Whole,
}

/// One changed file, with what the later levels read of it.
pub(crate) struct ChangedFile {
    pub report: FileImpact,
    pub abs: PathBuf,
    pub is_ptl: bool,
    pub is_manifest: bool,
    /// Regions written, in the base's text and in the session's.
    pub base_regions: Vec<Region>,
    pub session_regions: Vec<Region>,
    /// Every declaration of each side (`path::name`), for a whole-file change.
    pub base_decls: Vec<String>,
    pub session_decls: Vec<String>,
    /// The literals the session set.
    pub literals: Vec<LiteralWrite>,
}

pub(crate) fn changed_file(ctx: &Ctx, abs: &Path, caveats: &mut Vec<Caveat>) -> ChangedFile {
    let rel = ctx.rel(abs);
    let base = ctx.base.read_bytes(abs).ok();
    let session = ctx.session.read_bytes(abs).ok();
    let name = abs.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let is_ptl = name.ends_with(".ptl");
    let is_manifest = name == crate::package::MANIFEST_FILE || name == "petal.lock";
    let opaque = !is_ptl && !is_manifest;

    let status = match (&base, &session) {
        (None, Some(_)) => "added",
        (Some(_), None) => "removed",
        (Some(a), Some(b)) if a == b => "unchanged",
        (None, None) => "unchanged",
        _ => "modified",
    };
    let base_text = base.as_deref().map(|b| std::str::from_utf8(b).map(str::to_string));
    let session_text = session.as_deref().map(|b| std::str::from_utf8(b).map(str::to_string));
    let binary = matches!(base_text, Some(Err(_))) || matches!(session_text, Some(Err(_)));
    let base_text: Option<String> = base_text.and_then(Result::ok);
    let session_text: Option<String> = session_text.and_then(Result::ok);

    let hunks = if binary {
        Vec::new()
    } else {
        line_hunks(base_text.as_deref().unwrap_or(""), session_text.as_deref().unwrap_or(""))
    };

    let mut out = ChangedFile {
        report: FileImpact {
            path: rel.clone(),
            status,
            opaque,
            binary,
            hunks,
            change: None,
            values: Vec::new(),
            constructs: Vec::new(),
            full_reason: None,
            reordered: false,
        },
        abs: abs.to_path_buf(),
        is_ptl,
        is_manifest,
        base_regions: Vec::new(),
        session_regions: Vec::new(),
        base_decls: Vec::new(),
        session_decls: Vec::new(),
        literals: Vec::new(),
    };

    if status == "unchanged" {
        return out;
    }
    if opaque {
        caveats.push(Caveat {
            kind: "opaque_file",
            at: Some(rel.clone()),
            decl: None,
            note: format!(
                "{rel} is not a Petal source; nothing here analyzes it, but a running program that reads it sees the session's version"
            ),
        });
        return out;
    }
    if is_manifest {
        caveats.push(Caveat {
            kind: "manifest",
            at: Some(rel.clone()),
            decl: None,
            note: format!(
                "{rel} changed: what imports resolve to may differ; the IR level compares the result, but the dataflow walk is seeded only from source edits"
            ),
        });
        return out;
    }
    if ctx.opts.level < Level::Syntax || !is_ptl || binary {
        return out;
    }

    let module = module_of(&rel).to_string();
    let base_cons = base_text.as_deref().map(|t| source_diff::top_level_constructs(t, FileId(0)));
    let session_cons = session_text.as_deref().map(|t| source_diff::top_level_constructs(t, FileId(0)));
    out.base_decls = decl_names(&module, base_cons.as_ref());
    out.session_decls = decl_names(&module, session_cons.as_ref());

    match (&base_text, &session_text) {
        (None, Some(_)) => {
            out.report.change = Some("added");
            out.session_regions.push(Region::Whole);
            out.report.constructs = whole_file_constructs(&module, session_cons.as_ref(), "added", session_text.as_deref());
        }
        (Some(_), None) => {
            out.report.change = Some("removed");
            out.base_regions.push(Region::Whole);
            out.report.constructs = whole_file_constructs(&module, base_cons.as_ref(), "removed", base_text.as_deref());
        }
        (Some(old), Some(new)) => {
            let diff = source_diff::diff_source(old, new, FileId(0));
            out.report.change = Some(diff.change.label());
            out.report.reordered = diff.reordered;
            let base_list: &[TopConstruct] = match &base_cons {
                Some(Ok(v)) => v,
                _ => &[],
            };
            match diff.change {
                SourceChange::None => {}
                SourceChange::Values(values) => {
                    for v in values {
                        let decl = decl_at(&module, base_list, v.construct_span.start.offset);
                        let at = v
                            .path
                            .clone()
                            .unwrap_or_else(|| format!("line {}", v.old_span.start.line));
                        out.literals.push(LiteralWrite {
                            decl: decl.clone(),
                            at,
                            old: literal_json(&v.old),
                            new: literal_json(&v.new),
                        });
                        out.report.values.push(ValueEdit {
                            path: v.path.clone(),
                            decl,
                            old: literal_json(&v.old),
                            new: literal_json(&v.new),
                            config: v.config,
                            line: v.new_span.start.line,
                        });
                        out.base_regions.push(Region::Span(v.old_span.start.offset, v.old_span.end.offset));
                        out.session_regions.push(Region::Span(v.new_span.start.offset, v.new_span.end.offset));
                    }
                }
                SourceChange::Constructs(cs) => {
                    for c in cs {
                        let decl = construct_decl(&module, c.kind, c.name.as_deref());
                        let (edit, line) = match c.edit {
                            Edit::Added => ("added", c.span.start.line),
                            Edit::Removed => ("removed", c.span.start.line),
                            Edit::Changed => ("changed", c.span.start.line),
                        };
                        match c.edit {
                            Edit::Added => out.session_regions.push(span_region(c.span)),
                            Edit::Removed => out.base_regions.push(span_region(c.span)),
                            Edit::Changed => {
                                out.session_regions.push(span_region(c.span));
                                if let Some(old) = c.old_span {
                                    out.base_regions.push(span_region(old));
                                }
                            }
                        }
                        out.report.constructs.push(ConstructEdit {
                            kind: kind_label(c.kind),
                            name: c.name.clone(),
                            decl,
                            edit,
                            line,
                        });
                    }
                }
                SourceChange::Full(why) => {
                    out.base_regions.push(Region::Whole);
                    out.session_regions.push(Region::Whole);
                    caveats.push(Caveat {
                        kind: "unparsed",
                        at: Some(rel.clone()),
                        decl: None,
                        note: format!("{rel}: {why}; the whole file is treated as written"),
                    });
                    out.report.full_reason = Some(why);
                }
            }
        }
        (None, None) => {}
    }
    out
}

fn span_region(s: crate::source_map::SourceSpan) -> Region {
    Region::Span(s.start.offset, s.end.offset)
}

/// Every declaration of one side, `path::name`.
fn decl_names(module: &str, cons: Option<&Result<Vec<TopConstruct>, String>>) -> Vec<String> {
    match cons {
        Some(Ok(list)) => {
            let mut v: Vec<String> = list
                .iter()
                .map(|c| construct_decl(module, c.kind, c.name.as_deref()))
                .collect();
            v.cold_sort();
            v.dedup();
            v
        }
        _ => vec![format!("{module}::<top-level>")],
    }
}

fn whole_file_constructs(
    module: &str,
    cons: Option<&Result<Vec<TopConstruct>, String>>,
    edit: &'static str,
    _text: Option<&str>,
) -> Vec<ConstructEdit> {
    match cons {
        Some(Ok(list)) => list
            .iter()
            .map(|c| ConstructEdit {
                kind: kind_label(c.kind),
                name: c.name.clone(),
                decl: construct_decl(module, c.kind, c.name.as_deref()),
                edit,
                line: c.span.start.line,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The id of the declaration a construct makes: `path::name`, or
/// `path::<top-level>` for a statement that declares nothing (every such
/// statement of a file shares it: they have no name that survives an edit).
/// An import is `path::import name`, so it never collides with a binding.
pub(crate) fn construct_decl(module: &str, kind: ConstructKind, name: Option<&str>) -> String {
    match (kind, name) {
        (ConstructKind::Import, Some(n)) => format!("{module}::import {n}"),
        (_, Some(n)) => format!("{module}::{n}"),
        _ => format!("{module}::<top-level>"),
    }
}

/// The declaration holding char offset `at`, among `list` (one side's
/// constructs, in source order).
pub(crate) fn decl_at(module: &str, list: &[TopConstruct], at: u32) -> String {
    list.iter()
        .find(|c| c.span.start.offset <= at && at < c.span.end.offset.max(c.span.start.offset + 1))
        .map(|c| construct_decl(module, c.kind, c.name.as_deref()))
        .unwrap_or_else(|| format!("{module}::<top-level>"))
}

pub(crate) fn kind_label(k: ConstructKind) -> &'static str {
    match k {
        ConstructKind::Function => "fn",
        ConstructKind::Let => "let",
        ConstructKind::TunableLet => "tunable let",
        ConstructKind::Const => "const",
        ConstructKind::Var => "var",
        ConstructKind::State => "state",
        ConstructKind::Memo => "memo",
        ConstructKind::Enum => "enum",
        ConstructKind::Class => "class",
        ConstructKind::Import => "import",
        ConstructKind::Statement => "statement",
    }
}

pub(crate) fn literal_json(l: &Literal) -> serde_json::Value {
    match l {
        Literal::Nil => serde_json::Value::Null,
        Literal::Bool(b) => serde_json::json!(b),
        Literal::Int(n) => serde_json::json!(n),
        Literal::Float(f) => serde_json::json!(f),
        Literal::String(s) => serde_json::json!(s),
    }
}

// ---------------------------------------------------------------------------
// Line diff
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Op {
    Same(usize, usize),
    Del(usize),
    Ins(usize),
}

/// The largest middle (after the common head and tail are trimmed) the
/// quadratic LCS is run on; past it the middle is one replacement.
const LCS_CELLS: usize = 4_000_000;

/// The edit script between two line lists: common head and tail trimmed,
/// an LCS over the rest.
fn line_ops(a: &[&str], b: &[&str]) -> Vec<Op> {
    let mut head = 0;
    while head < a.len() && head < b.len() && a[head] == b[head] {
        head += 1;
    }
    let mut tail = 0;
    while tail < a.len() - head && tail < b.len() - head && a[a.len() - 1 - tail] == b[b.len() - 1 - tail] {
        tail += 1;
    }
    let (am, bm) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    let mut ops: Vec<Op> = (0..head).map(|i| Op::Same(i, i)).collect();
    if am.len().saturating_mul(bm.len()) > LCS_CELLS {
        ops.extend((0..am.len()).map(|i| Op::Del(head + i)));
        ops.extend((0..bm.len()).map(|j| Op::Ins(head + j)));
    } else {
        let (n, m) = (am.len(), bm.len());
        // lcs[i][j] = LCS of am[i..] and bm[j..].
        let mut lcs = vec![0u32; (n + 1) * (m + 1)];
        let at = |i: usize, j: usize| i * (m + 1) + j;
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                lcs[at(i, j)] = if am[i] == bm[j] {
                    lcs[at(i + 1, j + 1)] + 1
                } else {
                    lcs[at(i + 1, j)].max(lcs[at(i, j + 1)])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n || j < m {
            if i < n && j < m && am[i] == bm[j] {
                ops.push(Op::Same(head + i, head + j));
                i += 1;
                j += 1;
            } else if i < n && (j == m || lcs[at(i + 1, j)] >= lcs[at(i, j + 1)]) {
                ops.push(Op::Del(head + i));
                i += 1;
            } else {
                ops.push(Op::Ins(head + j));
                j += 1;
            }
        }
    }
    let (ta, tb) = (a.len() - tail, b.len() - tail);
    ops.extend((0..tail).map(|k| Op::Same(ta + k, tb + k)));
    ops
}

/// Unified-diff hunks with 3 lines of context.
pub(crate) fn line_hunks(old: &str, new: &str) -> Vec<Hunk> {
    if old == new {
        return Vec::new();
    }
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let ops = line_ops(&a, &b);
    const CONTEXT: usize = 3;
    let mut windows: Vec<(usize, usize)> = Vec::new();
    for (k, op) in ops.iter().enumerate() {
        if matches!(op, Op::Same(..)) {
            continue;
        }
        let (s, e) = (k.saturating_sub(CONTEXT), (k + CONTEXT + 1).min(ops.len()));
        match windows.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => windows.push((s, e)),
        }
    }
    windows
        .into_iter()
        .map(|(s, e)| {
            // Where the hunk starts on each side: the first line either side
            // of it has, counting from the ops before it.
            let (mut oi, mut ni) = (0usize, 0usize);
            for op in &ops[..s] {
                match op {
                    Op::Same(..) => {
                        oi += 1;
                        ni += 1;
                    }
                    Op::Del(_) => oi += 1,
                    Op::Ins(_) => ni += 1,
                }
            }
            let mut lines = Vec::new();
            let (mut ol, mut nl) = (0, 0);
            for op in &ops[s..e] {
                match *op {
                    Op::Same(i, _) => {
                        lines.push(format!(" {}", a[i]));
                        ol += 1;
                        nl += 1;
                    }
                    Op::Del(i) => {
                        lines.push(format!("-{}", a[i]));
                        ol += 1;
                    }
                    Op::Ins(j) => {
                        lines.push(format!("+{}", b[j]));
                        nl += 1;
                    }
                }
            }
            Hunk {
                old_start: if ol == 0 { oi } else { oi + 1 },
                old_lines: ol,
                new_start: if nl == 0 { ni } else { ni + 1 },
                new_lines: nl,
                lines,
            }
        })
        .collect()
}

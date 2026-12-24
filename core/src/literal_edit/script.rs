//! The edit script: the primitive operations a composite set is planned as,
//! and how two sequences are aligned to find them.

use std::ops::Range;

use crate::rewrite::PathSeg;
use crate::static_value::StaticValue;

// ── The edit script ──────────────────────────────────────────────────────

/// New content: a value to render in the surrounding style, or source text
/// lifted from elsewhere (an element that only moved) — the element's own
/// text, the comment trailing it on its line, if any, and the indentation of
/// the line it started on, so a multi-line text can be re-indented. `lead`
/// is the `//` comment lines directly above it, when they move with it (a
/// reorder through a whole-value set), each ending in a newline.
#[derive(Debug, Clone)]
pub(super) enum What {
    Value(StaticValue),
    Text {
        text: String,
        tail: String,
        indent: String,
        lead: String,
    },
}

impl What {
    /// The comments that go with a moved text, as whole lines at `indent`:
    /// its leading comment lines, then the comment that trailed it (which
    /// cannot trail an element's tag: there it would be text).
    ///
    /// `with_tail` is the element-children case, where a line that starts
    /// with `#` is text: the trailing note gets its own line there as a
    /// `{/* … */}` hole.
    pub(super) fn comment_lines(&self, indent: &str, with_tail: bool) -> String {
        let What::Text { tail, lead, .. } = self else {
            return String::new();
        };
        let mut out = String::new();
        for line in lead.lines() {
            let line = line.trim();
            let hole = hole_body(line).is_some();
            out.push_str(indent);
            if with_tail && line.starts_with('#') {
                // A comment that led a list element: a hole among children.
                out.push_str(&format!("{{/* {} */}}", comment_text(line)));
            } else if !with_tail && hole {
                // A comment that led a child element: outside children the
                // hole would be an empty record.
                out.push_str(&format!("# {}", comment_text(line)));
            } else {
                out.push_str(line);
            }
            out.push('\n');
        }
        if with_tail && !tail.trim().is_empty() {
            out.push_str(indent);
            out.push_str(&format!("{{/* {} */}}", comment_text(tail)));
            out.push('\n');
        }
        out
    }

    /// The same comments as `/* … */` block comments, for a place with no
    /// line of its own (each followed by a space).
    pub(super) fn inline_comments(&self, with_tail: bool, hole: bool) -> String {
        let What::Text { tail, lead, .. } = self else {
            return String::new();
        };
        let tail = if with_tail { tail.as_str() } else { "" };
        lead.lines()
            .chain(std::iter::once(tail))
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|line| {
                let body = comment_text(line);
                if hole {
                    format!("{{/* {body} */}} ")
                } else {
                    format!("/* {body} */ ")
                }
            })
            .collect()
    }
}

/// The text of a comment line, for writing it as a `/* … */` comment: `line`
/// without its marker (`#`, the deprecated `//`, or the `{/* … */}` hole a
/// comment line of element children is written as).
fn comment_text(line: &str) -> String {
    let line = line.trim();
    let body = hole_body(line)
        .or_else(|| crate::trivia::comment_body(line))
        .unwrap_or(line);
    body.trim().replace("*/", "* /")
}

/// Whether `line` of element children is a comment line: the `{/* … */}`
/// hole, or the deprecated `//` line. (A `#` line there is text.)
pub(super) fn is_child_comment_line(line: &str) -> bool {
    let line = line.trim();
    line.starts_with(crate::trivia::OLD_LINE_COMMENT) || hole_body(line).is_some()
}

/// The inside of `line` when it is a `{/* … */}` hole.
fn hole_body(line: &str) -> Option<&str> {
    line.strip_prefix("{/*")?.strip_suffix("*/}")
}

/// `text`, which started on a line indented by `from`, re-indented for a line
/// indented by `to`: its later lines move by the difference.
pub(super) fn reindent(text: &str, from: &str, to: &str) -> String {
    if from == to || !text.contains('\n') {
        return text.to_string();
    }
    let mut lines = text.split('\n');
    let mut out = lines.next().unwrap_or_default().to_string();
    for line in lines {
        out.push('\n');
        match line.strip_prefix(from) {
            Some(rest) => {
                out.push_str(to);
                out.push_str(rest);
            }
            None => out.push_str(line),
        }
    }
    out
}

/// One primitive edit. `segs` is a path below the binding; ops are applied in
/// order, each against the text the previous one produced.
#[derive(Debug, Clone)]
pub(super) enum Op {
    /// Replace the expression at `segs` with `value`.
    Replace {
        segs: Vec<PathSeg>,
        value: StaticValue,
    },
    /// Insert into the container at `segs` so the new element has `index`.
    Insert {
        segs: Vec<PathSeg>,
        index: usize,
        key: Option<String>,
        what: What,
    },
    /// Remove element `index` of the container at `segs` (with the comment
    /// lines directly above it when `lead`, for an element that moves).
    Remove {
        segs: Vec<PathSeg>,
        index: usize,
        lead: bool,
    },
    /// Rewrite attribute `index` of the element at `segs` whole, for a value
    /// its current spelling cannot hold (`font="Futura"` becoming a number,
    /// a bare `muted` becoming `false`).
    ReplaceAttr {
        segs: Vec<PathSeg>,
        index: usize,
        value: StaticValue,
    },
    /// Rewrite the children of the element at `segs`.
    ReplaceChildren {
        segs: Vec<PathSeg>,
        children: Vec<StaticValue>,
    },
    /// Insert a child element into the element at `segs` so it becomes child
    /// element `index` (counting every child element, `<br />` included).
    InsertChild {
        segs: Vec<PathSeg>,
        index: usize,
        what: What,
    },
    /// Remove child element `index` of the element at `segs` (with the
    /// comment lines directly above it when `lead`).
    RemoveChild {
        segs: Vec<PathSeg>,
        index: usize,
        lead: bool,
    },
}

/// One step of lining an old sequence up with a new one.
pub(super) enum Step {
    Keep(usize, usize),
    Insert(usize),
    Remove(usize),
}

/// The elements that only move: each `Insert(j)` paired with a `Remove(i)`
/// of the same value (`same(i, j)`), first come first served, as
/// `(j, i)` pairs.
pub(super) fn pair_moves(steps: &[Step], same: &dyn Fn(usize, usize) -> bool) -> Vec<(usize, usize)> {
    let mut removed: Vec<usize> = steps
        .iter()
        .filter_map(|step| match step {
            Step::Remove(i) => Some(*i),
            _ => None,
        })
        .collect();
    steps
        .iter()
        .filter_map(|step| match step {
            Step::Insert(j) => {
                let at = removed.iter().position(|&i| same(i, *j))?;
                Some((*j, removed.swap_remove(at)))
            }
            _ => None,
        })
        .collect()
}

/// Longest common subsequence of `0..n` and `0..m` under `same`.
fn lcs(n: usize, m: usize, same: &dyn Fn(usize, usize) -> bool) -> Vec<(usize, usize)> {
    let mut table = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            table[i][j] = if same(i, j) {
                table[i + 1][j + 1] + 1
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut pairs) = (0, 0, Vec::new());
    while i < n && j < m {
        if same(i, j) {
            pairs.push((i, j));
            i += 1;
            j += 1;
        } else if table[i + 1][j] >= table[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    pairs
}

/// Line `olds` up with `news`: pair what the first test calls the same, then,
/// in the gaps between those pairs, what the next test does, and so on. What
/// no test pairs is inserted (first, so an insertion always has siblings to
/// copy its style from) and removed.
pub(super) fn align(
    olds: Range<usize>,
    news: Range<usize>,
    tests: &[&dyn Fn(usize, usize) -> bool],
    out: &mut Vec<Step>,
) {
    let Some((test, rest)) = tests.split_first() else {
        out.extend(news.map(Step::Insert));
        out.extend(olds.map(Step::Remove));
        return;
    };
    let (o0, n0) = (olds.start, news.start);
    let pairs = lcs(olds.len(), news.len(), &|i, j| test(o0 + i, n0 + j));
    let (mut o, mut n) = (o0, n0);
    for (i, j) in pairs {
        let (i, j) = (o0 + i, n0 + j);
        align(o..i, n..j, rest, out);
        out.push(Step::Keep(i, j));
        (o, n) = (i + 1, j + 1);
    }
    align(o..olds.end, n..news.end, rest, out);
}

/// How much an old and a new element look like the same *thing* with different
/// contents — worth editing in place rather than replacing, so the comments
/// and spelling inside it survive. 2: they share much of their content (half
/// the fields of a record, the function of a call). 1: they have the same
/// form (a record's keys, a scalar's type). 0: nothing in common.
pub(super) fn likeness(old: &StaticValue, new: &StaticValue) -> u8 {
    use StaticValue::*;
    match (old, new) {
        (Record(a), Record(b)) => {
            let shared = a.iter().filter(|field| b.contains(field)).count();
            let same_keys =
                a.len() == b.len() && a.iter().all(|(k, _)| b.iter().any(|(k2, _)| k == k2));
            if shared > 0 && shared * 2 >= a.len().min(b.len()) {
                2
            } else {
                same_keys as u8
            }
        }
        (Call { function: f, .. }, Call { function: g, .. }) => (f == g) as u8 * 2,
        (
            Element {
                tag: f, props: a, ..
            },
            Element {
                tag: g, props: b, ..
            },
        ) if f == g => {
            let shared = a.iter().filter(|attr| b.contains(attr)).count();
            if shared > 0 && shared * 2 >= a.len().min(b.len()) {
                2
            } else {
                1
            }
        }
        (Int(_) | Float(_), Int(_) | Float(_)) => 1,
        _ => (std::mem::discriminant(old) == std::mem::discriminant(new)) as u8,
    }
}

//! A parsed document: locating the sequences a literal is written as, their
//! captured style, rendering in that style, and planning the splices of an
//! edit.

use std::cell::OnceCell;

use crate::ast::{AssignTarget, Expr, ExprKind, Stmt, StmtKind};
use crate::cst::{SyntaxElement, SyntaxKind, SyntaxNode};
use crate::lexer::Token;
use crate::rewrite::{
    PathSeg, Splice, edge_significant_token, find_node, parse_ast, significant_range,
};
use crate::static_value::{
    StaticBinding, StaticValue, color_literal, eval, record_field, render_key, setting_value_expr,
};

use super::script::{Op, Step, What, align, likeness, pair_moves, reindent};
use super::shape::{Shape, element, field_index, shape, unique_attrs, unique_keys, unique_named};
use super::{EditError, EditErrorKind};

// ── A parsed document ────────────────────────────────────────────────────

/// One element of a bracketed sequence, as char offsets into the source.
#[derive(Debug, Clone)]
pub(super) struct Item {
    /// The element's significant range: `key: value` for a record field.
    pub(super) start: usize,
    pub(super) end: usize,
    /// Offset of the comma after it, if it has one.
    pub(super) comma: Option<usize>,
    /// For a record field: the text between its key and its value (`: `),
    /// and where the value starts.
    pub(super) colon: Option<String>,
    pub(super) value_start: usize,
}

/// A record literal, a list literal or a call's argument list, located in the
/// source: where its brackets and elements are.
#[derive(Debug, Clone)]
pub(super) struct Seq {
    kind: SyntaxKind,
    /// Just past the opening bracket, and the closing bracket's offset.
    open_end: usize,
    close: usize,
    pub(super) items: Vec<Item>,
}

/// The formatting of one bracketed sequence — what is captured from an
/// existing literal and reapplied to new text.
#[derive(Debug, Clone)]
struct Style {
    /// Each element on its own line (else all on one).
    multiline: bool,
    /// One-line only: the padding inside the brackets (`{ a }` vs `{a}`).
    pad: String,
    /// One-line only: what separates two elements (`, `).
    sep: String,
    /// Between a record key and its value (`: `).
    colon: String,
    /// Whether the last element is followed by a comma.
    trailing_comma: bool,
    /// Multi-line only: how much deeper the elements are indented.
    step: String,
}

/// What the file as a whole prefers, for when a literal has nothing to copy.
#[derive(Debug, Clone)]
pub(super) struct FileStyle {
    record_pad: String,
    list_pad: String,
    sep: String,
    pub(super) step: String,
}

pub(super) struct Doc {
    pub(super) chars: Vec<char>,
    pub(super) root: SyntaxNode,
    pub(super) stmts: Vec<Stmt>,
    file_style: OnceCell<FileStyle>,
}

pub(super) fn is_blank(c: char) -> bool {
    c == ' ' || c == '\t' || c == '\r'
}

impl Doc {
    pub(super) fn parse(source: &str) -> Result<Doc, EditError> {
        let (tree, stmts) = parse_ast(source).map_err(|e| {
            EditError::new(EditErrorKind::Parse, format!("source did not parse: {e}"))
        })?;
        Ok(Doc {
            chars: source.chars().collect(),
            root: SyntaxNode::new_root(tree),
            stmts,
            file_style: OnceCell::new(),
        })
    }

    /// The last top-level binding of `name`: its statement index and value.
    /// The last top-level binding of `name`: its statement index and where
    /// its value is written. In `let X = tunable(v, …)` that is `v`
    /// ([`setting_value_expr`]): the path `X` names the setting, not the hint.
    pub(super) fn binding(&self, name: &str) -> Result<(usize, &Expr), EditError> {
        self.stmts
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, stmt)| match &stmt.kind {
                StmtKind::Let {
                    name: bound,
                    value,
                    ..
                } if bound == name => Some((i, setting_value_expr(value))),
                StmtKind::Assign {
                    target: AssignTarget::Name(bound),
                    value,
                } if bound == name => Some((i, value)),
                _ => None,
            })
            .ok_or_else(|| EditError::not_found(format!("no top-level binding for `{name}`")))
    }

    pub(super) fn text(&self, start: usize, end: usize) -> String {
        self.chars[start.min(end)..end].iter().collect()
    }

    pub(super) fn expr_text(&self, expr: &Expr) -> String {
        self.text(
            expr.span.start.offset as usize,
            expr.span.end.offset as usize,
        )
    }

    pub(super) fn line_start(&self, at: usize) -> usize {
        crate::line_index::line_start(&self.chars, at)
    }

    /// Just past the newline ending the line `at` is on.
    pub(super) fn line_end_after(&self, at: usize) -> usize {
        crate::line_index::line_end_after(&self.chars, at)
    }

    /// The indentation of the line `at` is on.
    pub(super) fn line_indent(&self, at: usize) -> String {
        self.chars[self.line_start(at)..]
            .iter()
            .take_while(|&&c| is_blank(c))
            .collect()
    }

    /// Whether `item` has its line(s) to itself: only indentation before it,
    /// and after it (and its comma) only a comment.
    fn own_line(&self, item: &Item) -> bool {
        let before = &self.chars[self.line_start(item.start)..item.start];
        let mut after = item.comma.map_or(item.end, |c| c + 1);
        while self.chars.get(after).is_some_and(|&c| is_blank(c)) {
            after += 1;
        }
        let rest = &self.chars[after..];
        before.iter().all(|&c| is_blank(c))
            && (rest.is_empty() || rest[0] == '\n' || rest[0] == '#' || rest.starts_with(&['/', '/']))
    }

    /// What trails `item` on its line when it has the line to itself: the
    /// spacing and comment after its comma.
    pub(super) fn tail(&self, item: &Item) -> String {
        if !self.own_line(item) {
            return String::new();
        }
        let after = item.comma.map_or(item.end, |c| c + 1);
        let line: String = self.chars[after..]
            .iter()
            .take_while(|&&c| c != '\n')
            .collect();
        line.trim_end().to_string()
    }

    /// The colon spacing that lines a new field `key` up with its siblings,
    /// when they are lined up: every field on its own line has its value in
    /// the same column, and it took padding to get them there.
    fn aligned_colon(&self, seq: &Seq, near: &Item, key: &str) -> Option<String> {
        let rows: Vec<&Item> = seq
            .items
            .iter()
            .filter(|item| item.colon.is_some() && self.own_line(item))
            .collect();
        let column = |item: &Item| item.value_start - self.line_start(item.start);
        let target = column(near);
        let lined_up = rows.len() >= 2
            && rows.iter().all(|item| column(item) == target)
            && rows.iter().any(|item| item.colon != rows[0].colon);
        let used = near.start - self.line_start(near.start) + render_key(key).chars().count() + 1;
        (lined_up && target > used).then(|| format!(":{}", " ".repeat(target - used)))
    }

    /// Whether only indentation comes before `at` on its line.
    pub(super) fn starts_line(&self, at: usize) -> bool {
        self.chars[self.line_start(at)..at]
            .iter()
            .all(|&c| is_blank(c))
    }

    // ── Locating sequences ───────────────────────────────────────────────

    /// The bracketed sequence `expr` is written as, if it is one.
    fn seq(&self, expr: &Expr) -> Option<Seq> {
        let count = match shape(expr) {
            Shape::Record(fields) => fields.len(),
            Shape::List(items) | Shape::Call(items) => items.len(),
            Shape::Element(..) | Shape::Leaf => return None,
        };
        let node = find_node(&self.root, (expr.span.start.offset, expr.span.end.offset))?;
        let seq = seq_of_node(&node, &self.chars)?;
        (seq.items.len() == count).then_some(seq)
    }

    /// The style `seq` is written in; `None` when it is empty and so shows
    /// none.
    fn style_of(&self, seq: &Seq) -> Option<Style> {
        let first = seq.items.first()?;
        let lead = self.text(seq.open_end, first.start);
        let multiline = lead.contains('\n');
        let sep = seq.items.windows(2).find_map(|pair| {
            let gap = self.text(pair[0].end, pair[1].start);
            let spacing = gap.strip_prefix(',')?;
            spacing.chars().all(is_blank).then_some(gap)
        });
        let step = multiline
            .then(|| {
                let outer = self.line_indent(seq.open_end - 1);
                let inner = self.line_indent(first.start);
                inner.strip_prefix(outer.as_str()).map(str::to_string)
            })
            .flatten()
            .filter(|step| !step.is_empty());
        Some(Style {
            multiline,
            pad: if !multiline && lead.chars().all(is_blank) {
                lead
            } else {
                String::new()
            },
            sep: sep.unwrap_or_else(|| self.file_style().sep.clone()),
            // The tightest spacing in use: wider ones are column padding.
            colon: seq
                .items
                .iter()
                .filter_map(|item| item.colon.clone())
                .min_by_key(String::len)
                .unwrap_or_else(|| ": ".into()),
            trailing_comma: seq.items.last().is_some_and(|item| item.comma.is_some()),
            step: step.unwrap_or_else(|| self.file_style().step.clone()),
        })
    }

    /// The style for a value with no literal to copy: the layout
    /// [`StaticValue::to_source`] uses, in the file's dominant spacing.
    fn default_style(&self, value: &StaticValue) -> Style {
        let file = self.file_style();
        let multiline = matches!(value, StaticValue::List(items) if items.iter().any(StaticValue::is_composite));
        Style {
            multiline,
            pad: match value {
                StaticValue::Record(_) => file.record_pad.clone(),
                StaticValue::List(_) => file.list_pad.clone(),
                _ => String::new(),
            },
            sep: file.sep.clone(),
            colon: ": ".into(),
            trailing_comma: multiline,
            step: file.step.clone(),
        }
    }

    pub(super) fn file_style(&self) -> &FileStyle {
        self.file_style.get_or_init(|| {
            // Votes: [record padded, record tight, list padded, list tight],
            // and for `, ` against `,` between elements on one line.
            let mut votes = [0usize; 4];
            let mut seps = [0usize; 2];
            let mut step = None;
            let mut stack = vec![self.root.clone()];
            while let Some(node) = stack.pop() {
                if matches!(node.kind(), SyntaxKind::RecordExpr | SyntaxKind::ListExpr)
                    && let Some(seq) = seq_of_node(&node, &self.chars)
                    && let Some(style) = (!seq.items.is_empty())
                        .then(|| self.style_of_unfiled(&seq))
                        .flatten()
                {
                    for pair in seq.items.windows(2) {
                        match self.text(pair[0].end, pair[1].start).as_str() {
                            ", " => seps[0] += 1,
                            "," => seps[1] += 1,
                            _ => {}
                        }
                    }
                    if style.0 {
                        step = step.or(style.2);
                    } else {
                        let list = (node.kind() == SyntaxKind::ListExpr) as usize * 2;
                        votes[list + style.1.is_empty() as usize] += 1;
                    }
                }
                stack.extend(node.children().into_iter().rev().filter_map(|el| match el {
                    SyntaxElement::Node(n) => Some(n),
                    SyntaxElement::Token(_) => None,
                }));
            }
            // With no multi-line literal to measure, the shallowest indented
            // line in the file is one step.
            let shallowest = || {
                self.chars
                    .split(|&c| c == '\n')
                    .filter_map(|line| {
                        let indent: String = line.iter().take_while(|&&c| is_blank(c)).collect();
                        (!indent.is_empty() && indent.len() < line.len()).then_some(indent)
                    })
                    .min_by_key(String::len)
            };
            FileStyle {
                // A tie keeps what `to_source` writes: `{a: 1}` and `[1, 2]`.
                record_pad: if votes[0] > votes[1] { " " } else { "" }.into(),
                list_pad: if votes[2] > votes[3] { " " } else { "" }.into(),
                sep: if seps[1] > seps[0] { "," } else { ", " }.into(),
                step: step.or_else(shallowest).unwrap_or_else(|| "  ".into()),
            }
        })
    }

    /// `(multiline, pad, step)` of a non-empty sequence, without consulting
    /// the file style (which is being computed).
    fn style_of_unfiled(&self, seq: &Seq) -> Option<(bool, String, Option<String>)> {
        let first = seq.items.first()?;
        let lead = self.text(seq.open_end, first.start);
        if !lead.chars().all(|c| is_blank(c) || c == '\n') {
            return None;
        }
        let multiline = lead.contains('\n');
        let step = multiline
            .then(|| {
                let outer = self.line_indent(seq.open_end - 1);
                let inner = self.line_indent(first.start);
                inner.strip_prefix(outer.as_str()).map(str::to_string)
            })
            .flatten()
            .filter(|step| !step.is_empty());
        Some((multiline, lead, step))
    }

    // ── Rendering in a captured style ────────────────────────────────────

    /// Render `value` starting on a line indented by `indent`, formatted like
    /// `model` — a literal of the same kind standing where this value goes, or
    /// next to it — wherever the two have the same shape, and in the file's
    /// style elsewhere.
    pub(super) fn render(&self, value: &StaticValue, model: Option<&Expr>, indent: &str) -> String {
        // The model's style, and its elements as models for this value's.
        let like = |wanted: fn(&Shape) -> bool| {
            let model = model.filter(|m| wanted(&shape(m)))?;
            Some((model, self.seq(model).and_then(|seq| self.style_of(&seq))))
        };
        let style = |found: Option<Option<Style>>| {
            found.flatten().unwrap_or_else(|| self.default_style(value))
        };
        match value {
            StaticValue::Record(fields) => {
                let like = like(|s| matches!(s, Shape::Record(_)));
                let style = style(like.as_ref().map(|(_, s)| s.clone()));
                let parts: Vec<_> = fields
                    .iter()
                    .map(|(key, field)| {
                        let model = like.as_ref().and_then(|(m, _)| {
                            let Shape::Record(model_fields) = shape(m) else {
                                return None;
                            };
                            element(m, field_index(model_fields, key)?)
                        });
                        (format!("{}{}", render_key(key), style.colon), field, model)
                    })
                    .collect();
                self.render_seq('{', '}', &parts, &style, indent)
            }
            StaticValue::List(items) => {
                let like = like(|s| matches!(s, Shape::List(_)));
                let style = style(like.as_ref().map(|(_, s)| s.clone()));
                self.render_seq('[', ']', &self.item_parts(items, like), &style, indent)
            }
            StaticValue::Call { function, args } => {
                let like = like(|s| matches!(s, Shape::Call(_)));
                let style = style(like.as_ref().map(|(_, s)| s.clone()));
                let body = self.render_seq('(', ')', &self.item_parts(args, like), &style, indent);
                format!("{function}{body}")
            }
            StaticValue::Color { .. } => {
                let model = model
                    .filter(|m| color_literal(m).is_some())
                    .map(|m| self.expr_text(m));
                color_like(value, model.as_deref())
            }
            StaticValue::Element {
                tag,
                props,
                children,
            } => {
                let model = model.filter(|m| matches!(shape(m), Shape::Element(..)));
                self.render_element(tag, props, children, model, indent)
            }
            scalar => scalar.to_source(),
        }
    }

    /// The elements of a list (or call) paired with their models: the model's
    /// element at the same position, or its last one — siblings look alike.
    fn item_parts<'a>(
        &self,
        items: &'a [StaticValue],
        like: Option<(&'a Expr, Option<Style>)>,
    ) -> Vec<(String, &'a StaticValue, Option<&'a Expr>)> {
        let models = match like.map(|(m, _)| shape(m)) {
            Some(Shape::List(models) | Shape::Call(models)) => models,
            _ => &[],
        };
        items
            .iter()
            .enumerate()
            .map(|(i, item)| (String::new(), item, models.get(i).or(models.last())))
            .collect()
    }

    fn render_seq(
        &self,
        open: char,
        close: char,
        parts: &[(String, &StaticValue, Option<&Expr>)],
        style: &Style,
        indent: &str,
    ) -> String {
        if parts.is_empty() {
            return format!("{open}{close}");
        }
        let mut out = String::from(open);
        if style.multiline {
            let inner = format!("{indent}{}", style.step);
            for (i, (prefix, value, model)) in parts.iter().enumerate() {
                out.push('\n');
                out.push_str(&inner);
                out.push_str(prefix);
                out.push_str(&self.render(value, *model, &inner));
                if i + 1 < parts.len() || style.trailing_comma {
                    out.push(',');
                }
            }
            out.push('\n');
            out.push_str(indent);
        } else {
            out.push_str(&style.pad);
            for (i, (prefix, value, model)) in parts.iter().enumerate() {
                if i > 0 {
                    out.push_str(&style.sep);
                }
                out.push_str(prefix);
                out.push_str(&self.render(value, *model, indent));
            }
            if style.trailing_comma {
                out.push(',');
            }
            out.push_str(&style.pad);
        }
        out.push(close);
        out
    }

    /// The text that replaces `old` with `value`: `value` rendered like `old`,
    /// and a number keeping `old`'s spelling habits.
    pub(super) fn replacement(&self, old: &Expr, value: &StaticValue) -> String {
        match value {
            StaticValue::Float(f) => float_like(*f, &self.expr_text(old)),
            _ => self.render(
                value,
                Some(old),
                &self.line_indent(old.span.start.offset as usize),
            ),
        }
    }

    // ── Planning ─────────────────────────────────────────────────────────

    /// Plan the ops that make `old` (at `segs`) read as `new`, touching only
    /// what differs.
    pub(super) fn plan(
        &self,
        bindings: &[StaticBinding],
        old: &Expr,
        segs: &mut Vec<PathSeg>,
        new: &StaticValue,
        ops: &mut Vec<Op>,
    ) {
        if eval(old, bindings).as_ref() == Ok(new) {
            return;
        }
        let whole = |ops: &mut Vec<Op>| {
            ops.push(Op::Replace {
                segs: segs.clone(),
                value: new.clone(),
            })
        };
        if let (ExprKind::Element { tag, .. }, StaticValue::Element { tag: new_tag, .. }) =
            (&old.kind, new)
            && tag == new_tag
            && unique_attrs(shape(old))
        {
            return self.plan_element(bindings, old, segs, new, ops);
        }
        if matches!(shape(old), Shape::Element(..)) {
            return whole(ops);
        }
        // A container the tree cannot locate (it should not happen) is not
        // edited inside.
        if !matches!(shape(old), Shape::Leaf) && self.seq(old).is_none() {
            return whole(ops);
        }
        let mut steps = Vec::new();
        // The old elements' texts, for an element that only moved.
        let texts: Vec<What> = match self.seq(old) {
            Some(seq) => seq
                .items
                .iter()
                .map(|item| What::Text {
                    text: self.text(item.start, item.end),
                    tail: self.tail(item),
                    indent: self.line_indent(item.start),
                    lead: if self.own_line(item) {
                        self.text(self.lead_start(item.start, false), self.line_start(item.start))
                    } else {
                        String::new()
                    },
                })
                .collect(),
            None => Vec::new(),
        };
        let old_values: Vec<Option<StaticValue>>;
        let new_values: Vec<&StaticValue>;
        let mut keys: Option<Vec<&str>> = None;
        match (shape(old), new) {
            (Shape::Record(old_fields), StaticValue::Record(new_fields))
                if unique_named(old_fields) && unique_keys(new_fields) =>
            {
                let old_keys: Vec<&str> = old_fields
                    .iter()
                    .map(|f| record_field(f).map_or("", |(key, _)| key))
                    .collect();
                align(
                    0..old_fields.len(),
                    0..new_fields.len(),
                    &[&|i, j| old_keys[i] == new_fields[j].0],
                    &mut steps,
                );
                old_values = (0..old_fields.len())
                    .map(|i| element(old, i).and_then(|e| eval(e, bindings).ok()))
                    .collect();
                new_values = new_fields.iter().map(|(_, v)| v).collect();
                keys = Some(new_fields.iter().map(|(k, _)| k.as_str()).collect());
            }
            (Shape::List(old_items), StaticValue::List(new_items)) => {
                old_values = old_items.iter().map(|e| eval(e, bindings).ok()).collect();
                new_values = new_items.iter().collect();
            }
            (Shape::Call(old_args), StaticValue::Call { function, args })
                if matches!(&old.kind, ExprKind::Call { function: callee, .. }
                    if matches!(&callee.kind, ExprKind::Ident(name) if name == function)) =>
            {
                old_values = old_args.iter().map(|e| eval(e, bindings).ok()).collect();
                new_values = args.iter().collect();
            }
            _ => return whole(ops),
        }
        let like = |i: usize, j: usize| {
            old_values[i]
                .as_ref()
                .map_or(0, |old| likeness(old, new_values[j]))
        };
        if keys.is_none() {
            align(
                0..old_values.len(),
                0..new_values.len(),
                &[
                    &|i, j| old_values[i].as_ref() == Some(new_values[j]),
                    &|i, j| like(i, j) >= 2,
                    &|i, j| like(i, j) >= 1,
                ],
                &mut steps,
            );
        }
        // An element that leaves one place and arrives in another, unchanged,
        // keeps its text, and the comment lines directly above it go with it.
        let moves = pair_moves(&steps, &|i, j| {
            old_values[i].as_ref() == Some(new_values[j])
                && keys.as_ref().is_none_or(|keys| {
                    matches!(shape(old), Shape::Record(fields)
                        if record_field(&fields[i]).is_some_and(|(k, _)| k == keys[j]))
                })
        });
        let mut pos = 0;
        for step in steps {
            match step {
                Step::Keep(i, j) => {
                    let Some(child) = element(old, i) else {
                        continue;
                    };
                    segs.push(match &keys {
                        Some(keys) => PathSeg::Field(keys[j].to_string()),
                        None => PathSeg::Index(pos),
                    });
                    self.plan(bindings, child, segs, new_values[j], ops);
                    segs.pop();
                    pos += 1;
                }
                Step::Insert(j) => {
                    let text = moves
                        .iter()
                        .find(|&&(to, _)| to == j)
                        .and_then(|&(_, i)| texts.get(i).cloned());
                    ops.push(Op::Insert {
                        segs: segs.clone(),
                        index: pos,
                        key: keys.as_ref().map(|keys| keys[j].to_string()),
                        what: text.unwrap_or_else(|| What::Value(new_values[j].clone())),
                    });
                    pos += 1;
                }
                Step::Remove(i) => ops.push(Op::Remove {
                    segs: segs.clone(),
                    index: pos,
                    lead: moves.iter().any(|&(_, from)| from == i),
                }),
            }
        }
    }

    // ── Splices for one op ───────────────────────────────────────────────

    pub(super) fn container(&self, expr: &Expr) -> Result<Seq, EditError> {
        self.seq(expr).ok_or_else(|| {
            EditError::invalid("the value there is not written as a record, list or call literal")
        })
    }

    pub(super) fn insert(
        &self,
        container: &Expr,
        index: usize,
        key: Option<&str>,
        what: &What,
    ) -> Result<Vec<Splice>, EditError> {
        if let (Shape::Element(..), Some(key)) = (shape(container), key) {
            return self.insert_attr(container, index, key, what);
        }
        let seq = self.container(container)?;
        let count = seq.items.len();
        if index > count {
            return Err(EditError::invalid("insert index is past the end"));
        }
        let style = self.style_of(&seq);
        let outer = self.line_indent(container.span.start.offset as usize);
        // The sibling the new element is laid out like: the one before it, or
        // the one after when it goes first.
        let sibling = if index > 0 { index - 1 } else { 0 };
        let model = element(container, sibling);
        let colon = match (key, seq.items.get(sibling)) {
            (Some(key), Some(near)) if self.own_line(near) => self.aligned_colon(&seq, near, key),
            _ => None,
        };
        let colon = colon
            .or_else(|| style.as_ref().map(|s| s.colon.clone()))
            .unwrap_or_else(|| ": ".into());
        let elem = |indent: &str| match what {
            What::Text { text, indent: from, .. } => reindent(text, from, indent),
            What::Value(value) => {
                let body = self.render(value, model, indent);
                match key {
                    Some(key) => format!("{}{colon}{body}", render_key(key)),
                    None => body,
                }
            }
        };
        let tail = match what {
            What::Text { tail, .. } => tail.as_str(),
            What::Value(_) => "",
        };
        let at = |at: usize, text: String| Splice {
            start: at,
            end: at,
            text,
        };

        let Some(near) = seq.items.get(sibling) else {
            // An empty container: its own shape decides, then the file's.
            let gap = self.text(seq.open_end, seq.close);
            let inner = format!("{outer}{}", self.file_style().step);
            let composite = matches!(what, What::Value(v) if v.is_composite());
            return Ok(vec![if gap.contains('\n') {
                let line = self.line_end_after(seq.open_end);
                let lead = what.comment_lines(&inner, false);
                at(line, format!("{lead}{inner}{},{tail}\n", elem(&inner)))
            } else if seq.kind == SyntaxKind::ListExpr && composite && gap.trim().is_empty() {
                // What `to_source` does with a list of composites: one per line.
                Splice {
                    start: seq.open_end,
                    end: seq.close,
                    text: format!("\n{inner}{},\n{outer}", elem(&inner)),
                }
            } else {
                let file = self.file_style();
                let pad = match seq.kind {
                    _ if !gap.is_empty() && gap.chars().all(is_blank) => gap.as_str(),
                    SyntaxKind::RecordExpr => file.record_pad.as_str(),
                    SyntaxKind::ListExpr => file.list_pad.as_str(),
                    _ => "",
                };
                Splice {
                    start: seq.open_end,
                    end: seq.close,
                    text: format!("{pad}{}{pad}", elem(&outer)),
                }
            }]);
        };

        if self.own_line(near) {
            let indent = self.line_indent(near.start);
            let lead = what.comment_lines(&indent, false);
            if index == 0 {
                let line = self.line_end_after(seq.open_end);
                return Ok(vec![at(
                    line,
                    format!("{lead}{indent}{},{tail}\n", elem(&indent)),
                )]);
            }
            // Appending after an element with no comma: it gains one, and the
            // new last element goes without, as the old one did.
            let comma = if index < count || near.comma.is_some() {
                ","
            } else {
                ""
            };
            let line = self.line_end_after(near.comma.map_or(near.end, |c| c + 1));
            let mut splices = Vec::new();
            if near.comma.is_none() {
                splices.push(at(near.end, ",".into()));
            }
            let mut text = format!("{lead}{indent}{}{comma}{tail}\n", elem(&indent));
            if self.chars.get(line - 1) != Some(&'\n') {
                text.insert(0, '\n');
            }
            splices.push(at(line, text));
            return Ok(splices);
        }
        let sep = style.as_ref().map_or(", ", |s| s.sep.as_str());
        let lead = what.inline_comments(false, false);
        Ok(vec![if index > 0 {
            at(near.end, format!("{sep}{lead}{}", elem(&outer)))
        } else {
            at(near.start, format!("{lead}{}{sep}", elem(&outer)))
        }])
    }

    pub(super) fn remove(
        &self,
        container: &Expr,
        index: usize,
        lead: bool,
    ) -> Result<Vec<Splice>, EditError> {
        if matches!(shape(container), Shape::Element(..)) {
            return self.remove_attr(container, index);
        }
        let seq = self.container(container)?;
        let item = seq
            .items
            .get(index)
            .ok_or_else(|| EditError::not_found("no element at that index"))?;
        let prev = index.checked_sub(1).map(|i| &seq.items[i]);
        let next = seq.items.get(index + 1);
        let cut = |start: usize, end: usize| Splice {
            start,
            end,
            text: String::new(),
        };
        let same_line = |a: usize, b: usize| !self.chars[a..b].contains(&'\n');

        if self.own_line(item) {
            let start = if lead {
                self.lead_start(item.start, false)
            } else {
                self.line_start(item.start)
            };
            let mut cuts = vec![cut(
                start,
                self.line_end_after(item.comma.map_or(item.end, |c| c + 1)),
            )];
            // The list had no trailing comma; it still has none.
            if next.is_none()
                && item.comma.is_none()
                && let Some(comma) = prev.and_then(|p| p.comma)
            {
                cuts.insert(0, cut(comma, comma + 1));
            }
            return Ok(cuts);
        }
        if let Some(next) = next.filter(|next| same_line(item.end, next.start)) {
            return Ok(vec![cut(item.start, next.start)]);
        }
        if let Some(prev) = prev.filter(|prev| same_line(prev.end, item.start)) {
            return Ok(vec![cut(prev.end, item.end)]);
        }
        // Alone between its brackets on one line: leave them, and any padding
        // (`{ a: 1 }` becomes `{ }`), so an insert finds the style again.
        let mut end = item.comma.map_or(item.end, |c| c + 1);
        while self.chars.get(end).is_some_and(|&c| is_blank(c)) {
            end += 1;
        }
        Ok(vec![cut(item.start, end)])
    }
}

/// Locate the brackets, elements and commas of a record, list or call node.
fn seq_of_node(node: &SyntaxNode, chars: &[char]) -> Option<Seq> {
    let node = match node.kind() {
        SyntaxKind::RecordExpr | SyntaxKind::ListExpr | SyntaxKind::ArgList => node.clone(),
        SyntaxKind::CallExpr => node.children().into_iter().find_map(|el| match el {
            SyntaxElement::Node(n) if n.kind() == SyntaxKind::ArgList => Some(n),
            _ => None,
        })?,
        _ => return None,
    };
    let (mut open_end, mut close, mut items) = (None, None, Vec::<Item>::new());
    for el in node.children() {
        match el {
            SyntaxElement::Token(t) if t.is_trivia() => {}
            SyntaxElement::Token(t) => {
                let at = t.offset() as usize;
                match t.token() {
                    _ if open_end.is_none() => open_end = Some(at + t.text_len() as usize),
                    Some(Token::Comma) => items.last_mut()?.comma = Some(at),
                    Some(Token::RBrace | Token::RBracket | Token::RParen) => close = Some(at),
                    _ => {}
                }
            }
            SyntaxElement::Node(n) => {
                let (start, end) = significant_range(&n)?;
                // A record field is `key`, `:`, value: the text from the end of
                // the key to the start of the value is how its colon is spaced.
                let colon = (n.kind() == SyntaxKind::RecordField)
                    .then(|| {
                        let key = edge_significant_token(&n, false)?;
                        let value = n.children().into_iter().rev().find_map(|el| match el {
                            SyntaxElement::Node(v) => significant_range(&v),
                            SyntaxElement::Token(_) => None,
                        })?;
                        let text: String = chars
                            [(key.offset() + key.text_len()) as usize..value.0 as usize]
                            .iter()
                            .collect();
                        (text.trim() == ":" && text.chars().all(|c| c == ':' || c == ' '))
                            .then_some((key.text_len() as usize, text))
                    })
                    .flatten();
                items.push(Item {
                    start: start as usize,
                    end: end as usize,
                    comma: None,
                    value_start: start as usize
                        + colon.as_ref().map_or(0, |(key, c)| key + c.len()),
                    colon: colon.map(|(_, c)| c),
                });
            }
        }
    }
    Some(Seq {
        kind: node.kind(),
        open_end: open_end?,
        close: close?,
        items,
    })
}

/// `f` spelled the way `model` spells its number: a literal padded with
/// trailing zeros (`3.50`, `0.020000`) keeps that many decimals when the new
/// value fits in them exactly. Otherwise the shortest text that reads back as
/// `f`, always with a decimal point.
pub(crate) fn float_like(f: f64, model: &str) -> String {
    let shortest = format!("{f:?}");
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    let model = model.trim_start_matches('-').trim();
    let Some((whole, decimals)) = model.split_once('.') else {
        return shortest;
    };
    let Ok(old) = model.parse::<f64>() else {
        return shortest;
    };
    let natural = format!("{old:?}");
    let padded = natural
        .split_once('.')
        .is_some_and(|(_, d)| digits(d) && d.len() < decimals.len());
    if !digits(whole) || !digits(decimals) || !padded {
        return shortest;
    }
    let fixed = format!("{f:.*}", decimals.len());
    if fixed.parse::<f64>() == Ok(f) {
        fixed
    } else {
        shortest
    }
}

/// A color spelled the way `model` (another color literal) is: uppercase if it
/// is, and in the short `:rgb` form if it is and the value fits.
fn color_like(color: &StaticValue, model: Option<&str>) -> String {
    let long = color.to_source();
    let (Some(model), StaticValue::Color { r, g, b, a }) = (model, color) else {
        return long;
    };
    // The model may still be in the deprecated `#` spelling; what is written
    // is always the current one.
    let model = model.trim_start_matches(['#', ':']);
    let mut hex = long[1..].to_string();
    let fits = [Some(*r), Some(*g), Some(*b), *a]
        .iter()
        .flatten()
        .all(|c| c >> 4 == c & 15);
    if model.len() <= 4 && fits {
        hex = hex.chars().step_by(2).collect();
    }
    let upper = model.chars().any(|c| c.is_ascii_uppercase())
        && !model.chars().any(|c| c.is_ascii_lowercase());
    if upper {
        hex = hex.to_ascii_uppercase();
    }
    format!(":{hex}")
}

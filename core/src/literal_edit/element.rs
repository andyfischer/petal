//! Editing elements: their attributes, and their children as a sequence.

use std::ops::Range;

use crate::ast::{Expr, ExprKind, JsxChild};
use crate::edit_path::element_children;
use crate::cst::{SyntaxElement, SyntaxKind};
use crate::lexer::Token;
use crate::rewrite::{PathSeg, Splice, find_node, significant_range};
use crate::static_value::{StaticBinding, StaticValue, element_child_lines, eval};

use super::doc::{Doc, Item, is_blank};
use super::script::{Op, Step, What, align, is_child_comment_line, likeness, pair_moves, reindent};
use super::shape::{Shape, attr_index, element, shape};
use super::EditError;

/// How an attribute's value is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AttrForm {
    /// `name="text"`
    Quoted,
    /// `name={value}`
    Braced,
    /// A bare `name`, which is `true`.
    Bare,
}

/// One attribute of an element, as char offsets into the source.
#[derive(Debug, Clone)]
pub(super) struct Attr {
    start: usize,
    end: usize,
    pub(super) form: AttrForm,
}

/// An element located in the source: its open tag's attributes, how the open
/// tag ends, and where the children and the close tag are.
#[derive(Debug, Clone)]
pub(super) struct Tag {
    name: String,
    /// Just past the tag name in the open tag.
    name_end: usize,
    pub(super) attrs: Vec<Attr>,
    /// The `>` that ends the open tag, or the `/>` of a self-closing element.
    open_end: Range<usize>,
    self_closing: bool,
    /// Where `</tag>` starts; `None` for a self-closing element.
    close: Option<usize>,
}

impl Doc {
    // ── Elements ─────────────────────────────────────────────────────────

    /// The element `expr` is written as, located in the tree.
    pub(super) fn tag(&self, expr: &Expr) -> Option<Tag> {
        let ExprKind::Element { props, .. } = &expr.kind else {
            return None;
        };
        let node = find_node(&self.root, (expr.span.start.offset, expr.span.end.offset))?;
        if node.kind() != SyntaxKind::ElementExpr {
            return None;
        }
        let (mut name, mut name_end, mut open_end, mut close) = (None, None, None, None);
        let mut self_closing = false;
        let mut attrs = Vec::new();
        for el in node.children() {
            match el {
                SyntaxElement::Token(t) if t.is_trivia() => {}
                SyntaxElement::Token(t) => {
                    let at = t.offset() as usize;
                    let end = at + t.text_len() as usize;
                    match t.token() {
                        Some(Token::JsxTagName(tag)) if name.is_none() => {
                            name = Some(tag.clone());
                            name_end = Some(end);
                        }
                        Some(Token::Gt) if open_end.is_none() => open_end = Some(at..end),
                        Some(Token::JsxSelfClose) if open_end.is_none() => {
                            open_end = Some(at..end);
                            self_closing = true;
                        }
                        Some(Token::JsxCloseStart) => close = Some(at),
                        _ => {}
                    }
                }
                SyntaxElement::Node(n) if n.kind() == SyntaxKind::JsxAttr => {
                    let (start, end) = significant_range(&n)?;
                    let braced = n
                        .children()
                        .into_iter()
                        .any(|el| matches!(el, SyntaxElement::Node(_)));
                    let quoted = n.children().into_iter().any(|el| {
                        matches!(el, SyntaxElement::Token(t) if matches!(t.token(), Some(Token::String(_))))
                    });
                    attrs.push(Attr {
                        start: start as usize,
                        end: end as usize,
                        form: if braced {
                            AttrForm::Braced
                        } else if quoted {
                            AttrForm::Quoted
                        } else {
                            AttrForm::Bare
                        },
                    });
                }
                SyntaxElement::Node(_) => {}
            }
        }
        (attrs.len() == props.len()).then_some(())?;
        Some(Tag {
            name: name?,
            name_end: name_end?,
            attrs,
            open_end: open_end?,
            self_closing,
            close: if self_closing { None } else { Some(close?) },
        })
    }

    /// One attribute, `key="text"`, a bare `key` for `true`, or `key={value}`
    /// with the value rendered like `model`.
    fn render_attr(
        &self,
        key: &str,
        value: &StaticValue,
        model: Option<&Expr>,
        indent: &str,
    ) -> String {
        match value {
            StaticValue::Str(_) | StaticValue::Bool(true) => {
                crate::static_value::render_attr(key, value, 0)
            }
            other => format!("{key}={{{}}}", self.render(other, model, indent)),
        }
    }

    /// The step attributes are indented by when `tag` puts each on its own
    /// line, or `None` when they share the tag's line.
    fn attr_step(&self, tag: &Tag, start: usize) -> Option<String> {
        let first = tag.attrs.first()?;
        if !self.starts_line(first.start) {
            return None;
        }
        let outer = self.line_indent(start);
        let inner = self.line_indent(first.start);
        Some(
            inner
                .strip_prefix(outer.as_str())
                .filter(|step| !step.is_empty())
                .map_or_else(|| self.file_style().step.clone(), str::to_string),
        )
    }

    /// An element's children in source, for an element whose tags start on a
    /// line indented by `indent`: the text between `>` and `</tag>`.
    fn children_text(&self, children: &[StaticValue], indent: &str) -> String {
        let lines = element_child_lines(children, 0);
        let inner = format!("{indent}{}", self.file_style().step);
        match lines.as_slice() {
            [only] if !only.starts_with('<') && !only.contains('\n') => only.clone(),
            _ => {
                let mut out = String::from("\n");
                for line in &lines {
                    out.push_str(&inner);
                    out.push_str(&line.replace('\n', &format!("\n{inner}")));
                    out.push('\n');
                }
                out.push_str(indent);
                out
            }
        }
    }

    /// Render an element starting on a line indented by `indent`, laid out
    /// like `model` (another element) when there is one: its attributes on
    /// the tag's line or one per line, as the model has them.
    pub(super) fn render_element(
        &self,
        tag: &str,
        props: &[(String, StaticValue)],
        children: &[StaticValue],
        model: Option<&Expr>,
        indent: &str,
    ) -> String {
        let model_tag = model.and_then(|m| Some((m, self.tag(m)?)));
        let step = model_tag
            .as_ref()
            .and_then(|(m, t)| self.attr_step(t, m.span.start.offset as usize));
        let attr_model = |key: &str| {
            let (m, _) = model_tag.as_ref()?;
            let Shape::Element(model_props) = shape(m) else {
                return None;
            };
            element(m, attr_index(model_props, key)?)
        };
        let mut out = format!("<{tag}");
        match &step {
            Some(step) if !props.is_empty() => {
                let inner = format!("{indent}{step}");
                for (key, value) in props {
                    out.push('\n');
                    out.push_str(&inner);
                    out.push_str(&self.render_attr(key, value, attr_model(key), &inner));
                }
                out.push('\n');
                out.push_str(indent);
                if children.is_empty() {
                    out.push_str("/>");
                    return out;
                }
            }
            _ => {
                for (key, value) in props {
                    out.push(' ');
                    out.push_str(&self.render_attr(key, value, attr_model(key), indent));
                }
                if children.is_empty() {
                    out.push_str(" />");
                    return out;
                }
            }
        }
        out.push('>');
        out.push_str(&self.children_text(children, indent));
        out.push_str(&format!("</{tag}>"));
        out
    }

    /// Splices adding attribute `key` as attribute `index` of `container`,
    /// laid out like the attribute before it (or after, when it goes first).
    pub(super) fn insert_attr(
        &self,
        container: &Expr,
        index: usize,
        key: &str,
        what: &What,
    ) -> Result<Vec<Splice>, EditError> {
        let tag = self.tag(container).ok_or_else(|| {
            EditError::invalid("the element there could not be located in the source")
        })?;
        if index > tag.attrs.len() {
            return Err(EditError::invalid("insert index is past the end"));
        }
        let near = tag.attrs.get(index.saturating_sub(1));
        let indent = match near {
            Some(attr) if self.starts_line(attr.start) => Some(self.line_indent(attr.start)),
            _ => None,
        };
        let text = match what {
            What::Text { text, .. } => text.clone(),
            What::Value(value) => {
                let at = indent
                    .clone()
                    .unwrap_or_else(|| self.line_indent(container.span.start.offset as usize));
                self.render_attr(key, value, None, &at)
            }
        };
        let gap = match &indent {
            Some(indent) => format!("\n{indent}"),
            None => " ".to_string(),
        };
        let at = |at: usize, text: String| Splice {
            start: at,
            end: at,
            text,
        };
        Ok(vec![match (index, near) {
            (0, Some(first)) => at(first.start, format!("{text}{gap}")),
            (_, Some(prev)) => at(prev.end, format!("{gap}{text}")),
            (_, None) => at(tag.name_end, format!(" {text}")),
        }])
    }

    /// Splices removing attribute `index` of `container`, with the space (or
    /// the line break) before it.
    pub(super) fn remove_attr(&self, container: &Expr, index: usize) -> Result<Vec<Splice>, EditError> {
        let tag = self.tag(container).ok_or_else(|| {
            EditError::invalid("the element there could not be located in the source")
        })?;
        let attr = tag
            .attrs
            .get(index)
            .ok_or_else(|| EditError::not_found("no attribute at that index"))?;
        let mut start = attr.start;
        while start > 0 && matches!(self.chars[start - 1], ' ' | '\t' | '\r' | '\n') {
            start -= 1;
        }
        Ok(vec![Splice {
            start,
            end: attr.end,
            text: String::new(),
        }])
    }

    pub(super) fn replace_attr(
        &self,
        container: &Expr,
        index: usize,
        value: &StaticValue,
    ) -> Result<Vec<Splice>, EditError> {
        let tag = self.tag(container).ok_or_else(|| {
            EditError::invalid("the element there could not be located in the source")
        })?;
        let (Some(attr), ExprKind::Element { props, .. }) = (tag.attrs.get(index), &container.kind)
        else {
            return Err(EditError::not_found("no attribute at that index"));
        };
        let text = self.render_attr(&props[index].0, value, None, &self.line_indent(attr.start));
        Ok(vec![Splice {
            start: attr.start,
            end: attr.end,
            text,
        }])
    }

    /// Splices making the children of `container` read as `children`. A
    /// self-closing element gains a close tag, and one left empty closes
    /// itself.
    pub(super) fn replace_children(
        &self,
        container: &Expr,
        children: &[StaticValue],
    ) -> Result<Vec<Splice>, EditError> {
        let tag = self.tag(container).ok_or_else(|| {
            EditError::invalid("the element there could not be located in the source")
        })?;
        let indent = self.line_indent(container.span.start.offset as usize);
        let end = container.span.end.offset as usize;
        // The open tag's own spacing before its `>` or `/>`: kept when the
        // delimiter has a line to itself (attributes one per line).
        let own_line = self.starts_line(tag.open_end.start);
        let mut before = tag.open_end.start;
        if !own_line {
            while before > tag.name_end && is_blank(self.chars[before - 1]) {
                before -= 1;
            }
        }
        if children.is_empty() {
            if tag.self_closing {
                return Ok(Vec::new());
            }
            let space = if own_line { "" } else { " " };
            return Ok(vec![Splice {
                start: before,
                end,
                text: format!("{space}/>"),
            }]);
        }
        let body = self.children_text(children, &indent);
        Ok(vec![match tag.close {
            Some(close) => Splice {
                start: tag.open_end.end,
                end: close,
                text: body,
            },
            None => Splice {
                start: before,
                end,
                text: format!(">{body}</{}>", tag.name),
            },
        }])
    }

    /// Plan making attribute `key` (now `old`, written in `form`, at `index`)
    /// of the element at `segs` read as `value`. `{...}` holds anything and a
    /// quoted string holds a string, so those are edited inside; everything
    /// else rewrites the attribute.
    pub(super) fn plan_attr(
        &self,
        bindings: &[StaticBinding],
        segs: &mut Vec<PathSeg>,
        (key, old, form, index): (&str, &Expr, AttrForm, usize),
        value: &StaticValue,
        ops: &mut Vec<Op>,
    ) {
        let in_place = match form {
            AttrForm::Braced => !matches!(value, StaticValue::Bool(true)),
            AttrForm::Quoted => matches!(value, StaticValue::Str(_)),
            AttrForm::Bare => false,
        };
        if in_place {
            segs.push(PathSeg::Field(key.to_string()));
            self.plan(bindings, old, segs, value, ops);
            segs.pop();
        } else {
            ops.push(Op::ReplaceAttr {
                segs: segs.clone(),
                index,
                value: value.clone(),
            });
        }
    }

    /// [`Doc::plan`] for an element that stays the same tag: attributes are
    /// lined up by name and planned like record fields, and the children are
    /// rewritten when they differ.
    pub(super) fn plan_element(
        &self,
        bindings: &[StaticBinding],
        old: &Expr,
        segs: &mut Vec<PathSeg>,
        new: &StaticValue,
        ops: &mut Vec<Op>,
    ) {
        let (
            ExprKind::Element {
                props: old_props,
                children: old_children,
                ..
            },
            StaticValue::Element {
                props: new_props,
                children: new_children,
                ..
            },
        ) = (&old.kind, new)
        else {
            return;
        };
        let Some(tag) = self.tag(old) else {
            return ops.push(Op::Replace {
                segs: segs.clone(),
                value: new.clone(),
            });
        };
        let mut steps = Vec::new();
        align(
            0..old_props.len(),
            0..new_props.len(),
            &[&|i, j| old_props[i].0 == new_props[j].0],
            &mut steps,
        );
        let mut pos = 0;
        for step in steps {
            match step {
                Step::Keep(i, j) => {
                    let (key, value) = &new_props[j];
                    let old_value = &old_props[i].1;
                    if eval(old_value, bindings).as_ref() != Ok(value) {
                        let attr = (key.as_str(), old_value, tag.attrs[i].form, pos);
                        self.plan_attr(bindings, segs, attr, value, ops);
                    }
                    pos += 1;
                }
                Step::Insert(j) => {
                    ops.push(Op::Insert {
                        segs: segs.clone(),
                        index: pos,
                        key: Some(new_props[j].0.clone()),
                        what: What::Value(new_props[j].1.clone()),
                    });
                    pos += 1;
                }
                Step::Remove(_) => ops.push(Op::Remove {
                    segs: segs.clone(),
                    index: pos,
                    lead: false,
                }),
            }
        }
        let old_values: Result<Vec<StaticValue>, String> = old_children
            .iter()
            .map(|child| match child {
                JsxChild::Text(text) => Ok(StaticValue::Str(text.clone())),
                JsxChild::Expr(expr) => eval(expr, bindings),
            })
            .collect();
        if old_values.as_ref() == Ok(new_children) {
            return;
        }
        // Children that are all elements, before and after, are edited one
        // child at a time, like a list's elements, so the comments and
        // layout between the tags stay. (No children before counts: the new
        // ones are inserted below any comments already inside.)
        let kids = element_children(old);
        let all_elements = kids.len() == old_children.len()
            && !new_children.is_empty()
            && new_children
                .iter()
                .all(|child| matches!(child, StaticValue::Element { .. }));
        if all_elements && let Some(items) = self.child_items(old) {
            return self.plan_children(bindings, &kids, &items, segs, new_children, ops);
        }
        // Text among them that stays as it is, with each element child still
        // an element in the same place: the elements are edited in place.
        // Otherwise the text changed, and the children are rewritten whole.
        if let Ok(old_values) = &old_values
            && old_values.len() == new_children.len()
            && old_children.iter().zip(old_values).zip(new_children).all(
                |((child, old_value), new_value)| match child {
                    JsxChild::Expr(e) if matches!(e.kind, ExprKind::Element { .. }) => {
                        matches!(new_value, StaticValue::Element { .. })
                    }
                    _ => old_value == new_value,
                },
            )
        {
            let pairs = old_children.iter().zip(new_children).filter_map(|(child, new)| {
                match child {
                    JsxChild::Expr(e) if matches!(e.kind, ExprKind::Element { .. }) => {
                        Some((e, new))
                    }
                    _ => None,
                }
            });
            for (at, (kid, new)) in pairs.enumerate() {
                segs.push(PathSeg::ChildAt(at));
                self.plan(bindings, kid, segs, new, ops);
                segs.pop();
            }
            return;
        }
        ops.push(Op::ReplaceChildren {
            segs: segs.clone(),
            children: new_children.to_vec(),
        });
    }

    /// Plan the ops that make the child elements `kids` (of the element at
    /// `segs`, located at `items`) read as `new`: lined up like a list's
    /// elements, edited in place where they look alike, and inserted, removed
    /// or moved (keeping their text) where not.
    fn plan_children(
        &self,
        bindings: &[StaticBinding],
        kids: &[&Expr],
        items: &[Item],
        segs: &mut Vec<PathSeg>,
        new: &[StaticValue],
        ops: &mut Vec<Op>,
    ) {
        let old_values: Vec<Option<StaticValue>> =
            kids.iter().map(|e| eval(e, bindings).ok()).collect();
        let like = |i: usize, j: usize| {
            old_values[i]
                .as_ref()
                .map_or(0, |old| likeness(old, &new[j]))
        };
        let mut steps = Vec::new();
        align(
            0..kids.len(),
            0..new.len(),
            &[
                &|i, j| old_values[i].as_ref() == Some(&new[j]),
                &|i, j| like(i, j) >= 2,
                &|i, j| like(i, j) >= 1,
            ],
            &mut steps,
        );
        // A child that only moved keeps its text, and the comment lines
        // directly above it go with it.
        let moves = pair_moves(&steps, &|i, j| old_values[i].as_ref() == Some(&new[j]));
        let mut pos = 0;
        for step in steps {
            match step {
                Step::Keep(i, j) => {
                    segs.push(PathSeg::ChildAt(pos));
                    self.plan(bindings, kids[i], segs, &new[j], ops);
                    segs.pop();
                    pos += 1;
                }
                Step::Insert(j) => {
                    let what = match moves.iter().find(|&&(to, _)| to == j) {
                        Some(&(_, i)) => {
                            let item = &items[i];
                            let line = self.line_start(item.start);
                            let lead = if self.child_own_line(item) {
                                self.text(self.lead_start(item.start, true), line)
                            } else {
                                String::new()
                            };
                            What::Text {
                                text: self.expr_text(kids[i]),
                                tail: self.child_tail(item),
                                indent: self.line_indent(item.start),
                                lead,
                            }
                        }
                        None => What::Value(new[j].clone()),
                    };
                    ops.push(Op::InsertChild {
                        segs: segs.clone(),
                        index: pos,
                        what,
                    });
                    pos += 1;
                }
                Step::Remove(i) => ops.push(Op::RemoveChild {
                    segs: segs.clone(),
                    index: pos,
                    lead: moves.iter().any(|&(_, from)| from == i),
                }),
            }
        }
    }

    /// The child elements of `container`, located in the source: one
    /// [`Item`] each, spanning the element (and the braces of a `{<tag />}`
    /// hole around it). `None` when they cannot be located.
    pub(super) fn child_items(&self, container: &Expr) -> Option<Vec<Item>> {
        let len = self.chars.len();
        element_children(container)
            .iter()
            .map(|child| {
                let (mut start, mut end) = (
                    child.span.start.offset as usize,
                    child.span.end.offset as usize,
                );
                if start >= end || end > len || self.chars[start] != '<' {
                    return None;
                }
                // Out through `(…)` and blanks to the hole's braces, if the
                // element is the whole hole.
                let (mut s, mut e) = (start, end);
                loop {
                    while s > 0 && self.chars[s - 1].is_whitespace() {
                        s -= 1;
                    }
                    while e < len && self.chars[e].is_whitespace() {
                        e += 1;
                    }
                    match (s.checked_sub(1).map(|i| self.chars[i]), self.chars.get(e)) {
                        (Some('('), Some(')')) => (s, e) = (s - 1, e + 1),
                        (Some('{'), Some('}')) => {
                            (start, end) = (s - 1, e + 1);
                            break;
                        }
                        _ => break,
                    }
                }
                Some(Item {
                    start,
                    end,
                    comma: None,
                    colon: None,
                    value_start: start,
                })
            })
            .collect()
    }

    /// Whether a child element has its line(s) to itself: nothing before it
    /// on its line, and after it nothing, or a `#` (or `//`) note. (Such a
    /// note is text, not a comment, but it is written as one about this
    /// element: it goes where the element goes.)
    fn child_own_line(&self, item: &Item) -> bool {
        self.starts_line(item.start) && {
            let rest = self.text(item.end, self.line_end_after(item.end));
            let rest = rest.trim();
            rest.is_empty() || crate::trivia::starts_comment(rest)
        }
    }

    /// The `#` (or `//`) note after a child element on its line, if it has the line
    /// otherwise to itself.
    pub(super) fn child_tail(&self, item: &Item) -> String {
        if !self.child_own_line(item) {
            return String::new();
        }
        self.text(item.end, self.line_end_after(item.end))
            .trim_end()
            .to_string()
    }

    /// Where the comment lines directly above the line `at` is on start (no
    /// blank line between): the start of that line when there are none.
    /// `children` when the line is one of element children, where a comment
    /// line is a `{/* … */}` hole (or the deprecated `//`) and a `#` line is
    /// text.
    pub(super) fn lead_start(&self, at: usize, children: bool) -> usize {
        let mut start = self.line_start(at);
        while start > 0 {
            let above = self.line_start(start - 1);
            let line = self.text(above, start);
            let comment = if children {
                is_child_comment_line(&line)
            } else {
                crate::trivia::starts_comment(line.trim_start())
            };
            if !comment {
                break;
            }
            start = above;
        }
        start
    }

    /// Splices inserting a child element into `container` so it becomes
    /// child element `index`, laid out like its siblings: on its own line at
    /// their indentation when the sibling it goes next to has a line to
    /// itself, else next to it with the spacing between the siblings.
    pub(super) fn insert_child(
        &self,
        container: &Expr,
        index: usize,
        what: &What,
    ) -> Result<Vec<Splice>, EditError> {
        let located = || EditError::invalid("the element there could not be located in the source");
        let tag = self.tag(container).ok_or_else(located)?;
        let items = self.child_items(container).ok_or_else(located)?;
        let kids = element_children(container);
        if index > items.len() {
            return Err(EditError::invalid("insert index is past the end"));
        }
        let elem = |indent: &str, model: Option<&Expr>| match what {
            What::Text { text, indent: from, .. } => reindent(text, from, indent),
            What::Value(value) => self.render(value, model, indent),
        };
        // The element on its own line(s) at `indent`, its comments above it.
        let block = |indent: &str, model: Option<&Expr>| {
            format!("{}{indent}{}", what.comment_lines(indent, true), elem(indent, model))
        };
        // The element sharing a line, its comments as `{/* … */}` holes.
        let inline = |indent: &str, model: Option<&Expr>| {
            format!("{}{}", what.inline_comments(true, true), elem(indent, model))
        };
        let at = |at: usize, text: String| Splice {
            start: at,
            end: at,
            text,
        };
        let outer = self.line_indent(container.span.start.offset as usize);

        let Some(near) = items.get(index.saturating_sub(1)) else {
            // No child elements yet: the first goes on a line of its own,
            // one step in, as `to_source` writes children.
            let inner = format!("{outer}{}", self.file_style().step);
            let body = block(&inner, None);
            let Some(close) = tag.close else {
                let own_line = self.starts_line(tag.open_end.start);
                let mut before = tag.open_end.start;
                if !own_line {
                    while before > tag.name_end && is_blank(self.chars[before - 1]) {
                        before -= 1;
                    }
                }
                return Ok(vec![Splice {
                    start: before,
                    end: container.span.end.offset as usize,
                    text: format!(">\n{body}\n{outer}</{}>", tag.name),
                }]);
            };
            let inside = self.text(tag.open_end.end, close);
            return Ok(vec![if inside.trim().is_empty() {
                Splice {
                    start: tag.open_end.end,
                    end: close,
                    text: format!("\n{body}\n{outer}"),
                }
            } else if self.starts_line(close) {
                // Comments (or text) already inside: keep them, and add the
                // child below them.
                at(self.line_start(close), format!("{body}\n"))
            } else {
                at(close, inline(&inner, None))
            }]);
        };
        let model = kids.get(index.saturating_sub(1)).copied();
        let indent = self.line_indent(near.start);
        if self.child_own_line(near) {
            let text = format!("{}\n", block(&indent, model));
            if index == 0 {
                // Directly below the open tag (as a list's first element goes
                // directly below its `[`), but after any text there: the new
                // element goes between that text and the old first child.
                let below_open = self.line_end_after(tag.open_end.end);
                let line = self.line_start(near.start);
                return Ok(vec![at(self.after_text(below_open, line), text)]);
            }
            return Ok(vec![at(self.line_end_after(near.end), text)]);
        }
        let sep = items
            .windows(2)
            .map(|pair| self.text(pair[0].end, pair[1].start))
            .find(|gap| gap.chars().all(is_blank))
            .unwrap_or_default();
        Ok(vec![if index > 0 {
            at(near.end, format!("{sep}{}", inline(&indent, model)))
        } else {
            at(near.start, format!("{}{sep}", inline(&indent, model)))
        }])
    }

    /// The start of the first line in `from..to` (whole lines) after the
    /// last one holding text, skipping comment lines and blank ones: `from`
    /// when no line holds text. `to` when `from` is past it.
    fn after_text(&self, from: usize, to: usize) -> usize {
        if from >= to {
            return to;
        }
        let mut at = from;
        let mut pos = from;
        let mut in_block = false;
        while pos < to {
            let end = self.line_end_after(pos).min(to);
            let line = self.text(pos, end);
            let line = line.trim();
            if in_block || line.starts_with("/*") {
                in_block = !line.contains("*/");
            } else if !line.is_empty() && !is_child_comment_line(line) {
                at = end;
            }
            pos = end;
        }
        at
    }

    /// Splices removing child element `index` of `container`: its whole
    /// line(s) when it has them to itself, else the element and the spacing
    /// between it and a sibling on the same line. Comments on other lines
    /// stay.
    pub(super) fn remove_child(
        &self,
        container: &Expr,
        index: usize,
        lead: bool,
    ) -> Result<Vec<Splice>, EditError> {
        let items = self.child_items(container).ok_or_else(|| {
            EditError::invalid("the element there could not be located in the source")
        })?;
        let item = items
            .get(index)
            .ok_or_else(|| EditError::not_found("no child element at that index"))?;
        let cut = |start: usize, end: usize| Splice {
            start,
            end,
            text: String::new(),
        };
        if self.child_own_line(item) {
            let start = if lead {
                self.lead_start(item.start, true)
            } else {
                self.line_start(item.start)
            };
            return Ok(vec![cut(start, self.line_end_after(item.end))]);
        }
        let blank_between = |a: usize, b: usize| self.chars[a..b].iter().all(|&c| is_blank(c));
        if let Some(next) = items.get(index + 1).filter(|n| blank_between(item.end, n.start)) {
            return Ok(vec![cut(item.start, next.start)]);
        }
        if let Some(prev) = index
            .checked_sub(1)
            .map(|i| &items[i])
            .filter(|p| blank_between(p.end, item.start))
        {
            return Ok(vec![cut(prev.end, item.end)]);
        }
        Ok(vec![cut(item.start, item.end)])
    }
}

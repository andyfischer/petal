//! Style-preserving edits of literal values in source — the engine under the
//! path goals of [`crate::goal_based_editing`].
//!
//! A config-style file holds its settings as literals: numbers, strings,
//! colors, and records and lists of them. This module changes such a literal to
//! a new [`StaticValue`] while keeping everything the author typed that the
//! change does not force out. The design is in `docs/features/source-preservation.md`;
//! in short there are two mechanisms, and nothing else:
//!
//! 1. **Minimal splices.** The old literal and the new value are walked
//!    together. Wherever they already agree, *no text is touched* — so every
//!    unchanged sub-value, and every comment, blank line and alignment column
//!    around it, comes back byte for byte. A difference is narrowed to the
//!    smallest construct that carries it: one scalar token, one inserted
//!    element, one removed element.
//! 2. **Captured style for new text.** Text that has to be synthesized takes
//!    its formatting from what is already there. A changed scalar keeps the
//!    spelling habits of the token it replaces (a padded `3.50`, an uppercase
//!    or short color). A new element or field is laid out like its siblings —
//!    the `Style` (`doc.rs`) captured from the neighbouring literal: one-line or
//!    multi-line, the padding inside the brackets, the separator, the trailing
//!    comma, the indent step. An empty container supplies what it can (whether
//!    it is open across lines, its padding) and the file's dominant style fills
//!    in the rest.
//!
//! Every edit is one of three primitives on a path — **set** a value,
//! **insert** an element, **remove** an element — and setting a composite
//! value is planned as a short script of those same primitives, applied one at
//! a time. So a list that gains and loses elements is edited in place, and the
//! comments inside it survive.
//!
//! An element (`<text y={400}>Hi</text>`) is a container too, in two ways.
//! A `.name` step enters its attribute `name`, which is set, added and removed
//! like a record field, and keeps the way it is written (`"text"`, `{value}`,
//! or a bare name for `true`) when the new value allows. A child step
//! (`/image[1]`, `/*[0]`; see [`crate::edit_path`]) enters a child element,
//! which is set, inserted, removed and moved like a list element: a new child
//! goes on its own line at its siblings' indentation when they each have one,
//! and the comments and blank lines between the tags stay. Setting a whole
//! element whose children are all elements edits them child by child the same
//! way; children with text among them are rewritten whole, and only if they
//! differ.
//!
//! [`move_path`] is remove plus insert, carrying the moved element's text.
//!
//! A value with no original to learn from renders through
//! [`StaticValue::to_source`], exactly as before.

use crate::ast::{Expr, ExprKind, JsxChild, Literal};
use crate::edit_path::{
    element_children, insert_position, parse_edit_path, path_text, select_child, tag_of,
};
use crate::goal_based_editing::Placement;
use crate::static_expr::{Holes, StaticExpr, same_expr};
use crate::rewrite::{PathSeg, Splice, apply_splices, parse_ast};
use crate::static_value::{StaticValue, bindings_of, color_literal, eval};

mod doc;
mod element;
mod script;
mod shape;

pub(crate) use doc::float_like;
use doc::Doc;
use script::{Op, What};
use shape::{Shape, attr_index, element, field_index, resolve, shape};

/// What went wrong with a path edit, coarsely — enough for a host to pick a
/// status code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditErrorKind {
    /// The source (before or after the edit) does not parse.
    Parse,
    /// The path text is not a path, or the edit makes no sense at that path
    /// (inserting into a number, an index past the end, a bad record key).
    Invalid,
    /// The path names nothing in the source.
    NotFound,
}

/// Why a path edit could not be applied. The source is never partly edited: an
/// error means it is exactly as it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditError {
    pub kind: EditErrorKind,
    pub message: String,
}

impl EditError {
    fn new(kind: EditErrorKind, message: impl Into<String>) -> EditError {
        EditError {
            kind,
            message: message.into(),
        }
    }
    fn invalid(message: impl Into<String>) -> EditError {
        EditError::new(EditErrorKind::Invalid, message)
    }
    fn not_found(message: impl Into<String>) -> EditError {
        EditError::new(EditErrorKind::NotFound, message)
    }
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for EditError {}

// ── The primitives ───────────────────────────────────────────────────────

/// Make the value at `path` (`POST.effects[2].amount`,
/// `layers[2]/group[0]/image[1].x`, or a bare binding name) read as `value`.
///
/// Where the old and new values agree nothing is written; a value that already
/// holds returns the source byte-identical. A record field or an attribute that
/// does not exist yet is added at the end of its record or open tag. Anything
/// else the path fails to name is [`EditErrorKind::NotFound`], with a message
/// naming the step that failed and what is there. A child element step
/// (`/image[1]`) can only be set to an element.
pub fn set_path(source: &str, path: &str, value: &StaticValue) -> Result<String, EditError> {
    checked(value)?;
    let (name, segs) = parse_path(path)?;
    set_at(source, path, &name, &segs, value)
}

/// [`set_path`] for a whole top-level binding, by name.
pub fn set_binding(source: &str, name: &str, value: &StaticValue) -> Result<String, EditError> {
    checked(value)?;
    set_at(source, name, name, &[], value)
}

fn set_at(
    source: &str,
    path: &str,
    name: &str,
    segs: &[PathSeg],
    value: &StaticValue,
) -> Result<String, EditError> {
    let doc = Doc::parse(source)?;
    let (stmt, root) = doc.binding(name)?;
    let (segs, target) = match locate(root, path, name, segs) {
        Ok(found) => found,
        // The parent record or element exists and only the field is missing:
        // add it.
        Err(fail) if fail.missing_field && fail.depth + 1 == segs.len() => {
            return insert_path(source, path, value, &Placement::End);
        }
        Err(fail) => return Err(fail.error),
    };
    if matches!(segs.last(), Some(PathSeg::ChildAt(_)))
        && !matches!(value, StaticValue::Element { .. })
    {
        return Err(EditError::invalid(format!(
            "`{path}` names a child element, so it can only be set to an element"
        )));
    }
    let bindings = bindings_of(&doc.stmts[..stmt], &doc.chars);
    let mut ops = Vec::new();
    // An attribute: how it is written decides whether its value can change
    // in place.
    if let Some((PathSeg::Field(key), parent_segs)) = segs.split_last()
        && let Ok(parent) = resolve(root, parent_segs)
        && let Shape::Element(props) = shape(parent)
        && let Some(tag) = doc.tag(parent)
        && let Some(index) = attr_index(props, key)
    {
        if eval(target, &bindings).as_ref() != Ok(value) {
            let attr = (key.as_str(), target, tag.attrs[index].form, index);
            doc.plan_attr(&bindings, &mut parent_segs.to_vec(), attr, value, &mut ops);
        }
        return apply(source, name, &ops);
    }
    doc.plan(&bindings, target, &mut segs.clone(), value, &mut ops);
    apply(source, name, &ops)
}

/// Insert `value` into the container `path` points into, so that afterwards
/// `path` names the new value.
///
/// - `effects[1]` inserts into the list `effects` before its current element 1
///   (an index equal to the length appends). A call's arguments are a list too.
/// - `POST.bloom` adds the field `bloom` to the record `POST`, at the end or
///   where `placement` says ([`Placement::After`] / [`Placement::Before`] name
///   a sibling field). If the field is already there its value is set instead —
///   the goal is that the field reads as `value`. An element's attribute is
///   added the same way.
/// - `layers[2]/image[1]` inserts a child element into the `<group>` at
///   `layers[2]`, before its current second `<image>` child (an index equal to
///   the number of `<image>` children puts it just after the last one).
///   `layers[2]/*[0]` makes it the first child element. Only an element can be
///   inserted as a child.
///
/// The new text is laid out like its siblings (see the module docs).
pub fn insert_path(
    source: &str,
    path: &str,
    value: &StaticValue,
    placement: &Placement,
) -> Result<String, EditError> {
    checked(value)?;
    insert_what(source, path, What::Value(value.clone()), placement)
}

/// `value` can be written as source: no function, variant, tag or
/// attribute name in it spells code ([`crate::static_expr::check_value`]).
fn checked(value: &StaticValue) -> Result<(), EditError> {
    crate::static_expr::check_value(value).map_err(|e| EditError::invalid(e.message))
}

fn insert_what(
    source: &str,
    path: &str,
    what: What,
    placement: &Placement,
) -> Result<String, EditError> {
    match plan_insert(source, path, what, placement)? {
        Planned::Done(text) => Ok(text),
        Planned::Op(name, op) => apply(source, &name, &[op]),
    }
}

/// What an insert comes to: an op on a binding, or (a field that is already
/// there being set) the finished source.
enum Planned {
    Done(String),
    Op(String, Op),
}

fn plan_insert(
    source: &str,
    path: &str,
    what: What,
    placement: &Placement,
) -> Result<Planned, EditError> {
    let (name, segs) = parse_path(path)?;
    let Some((last, parent_path)) = segs.split_last() else {
        return Err(EditError::invalid(format!(
            "`{path}` names a whole binding; insert needs a field, an index or a child step inside one"
        )));
    };
    let doc = Doc::parse(source)?;
    let (_, root) = doc.binding(&name)?;
    let (parent_segs, parent) = locate(root, path, &name, parent_path).map_err(|f| f.error)?;
    let at = path_text(&name, parent_path);
    let (index, key) = match (last, shape(parent)) {
        (PathSeg::Index(i), Shape::List(items) | Shape::Call(items)) => {
            if *i > items.len() {
                return Err(EditError::invalid(format!(
                    "`{path}`: index {i} is past the end ({} elements)",
                    items.len()
                )));
            }
            (*i, None)
        }
        (PathSeg::Field(key), Shape::Record(fields)) => {
            if field_index(fields, key).is_some() {
                return match what {
                    What::Value(value) => set_path(source, path, &value).map(Planned::Done),
                    What::Text { .. } => Err(EditError::invalid(format!(
                        "`{path}` is already there; a field cannot be moved onto another"
                    ))),
                };
            }
            let anchor = |anchor: &str, after: usize| {
                field_index(fields, anchor).map_or(fields.len(), |i| i + after)
            };
            let index = match placement {
                Placement::End => fields.len(),
                Placement::After(a) => anchor(a, 1),
                Placement::Before(a) => anchor(a, 0),
            };
            (index, Some(key.clone()))
        }
        (PathSeg::Field(key), Shape::Element(props)) => {
            if attr_index(props, key).is_some() {
                return match what {
                    What::Value(value) => set_path(source, path, &value).map(Planned::Done),
                    What::Text { .. } => Err(EditError::invalid(format!(
                        "`{path}` is already there; an attribute cannot be moved onto another"
                    ))),
                };
            }
            let anchor = |anchor: &str, after: usize| {
                attr_index(props, anchor).map_or(props.len(), |i| i + after)
            };
            let index = match placement {
                Placement::End => props.len(),
                Placement::After(a) => anchor(a, 1),
                Placement::Before(a) => anchor(a, 0),
            };
            (index, Some(key.clone()))
        }
        (PathSeg::Child(step), Shape::Element(_)) => {
            check_child(path, &what)?;
            let index = insert_position(&element_children(parent), step).map_err(|why| {
                EditError::invalid(format!("`{path}`: {} {why}", describe_at(parent, &at)))
            })?;
            let op = Op::InsertChild {
                segs: parent_segs,
                index,
                what,
            };
            return Ok(Planned::Op(name, op));
        }
        (PathSeg::Index(i), Shape::Element(_)) => {
            return Err(EditError::invalid(format!(
                "`{path}`: {} has no list to index; its child elements are `{at}/*[{i}]`",
                describe_at(parent, &at)
            )));
        }
        _ => {
            return Err(EditError::invalid(format!(
                "`{path}`: cannot insert there — {} (an index needs a list or a call's arguments, a field needs a record or an element, and a child step needs an element)",
                describe_at(parent, &at)
            )));
        }
    };
    if key.is_some() && matches!(what, What::Text { .. }) {
        return Err(EditError::invalid(format!(
            "`{path}`: only a list element or a child element can be moved"
        )));
    }
    let op = Op::Insert {
        segs: parent_segs,
        index,
        key,
        what,
    };
    Ok(Planned::Op(name, op))
}

/// Only an element can go among an element's children.
fn check_child(path: &str, what: &What) -> Result<(), EditError> {
    let ok = match what {
        What::Value(value) => matches!(value, StaticValue::Element { .. }),
        What::Text { text, .. } => text.starts_with('<'),
    };
    if ok {
        Ok(())
    } else {
        Err(EditError::invalid(format!(
            "`{path}`: only an element can be a child element"
        )))
    }
}

/// Append `value` to the list (or call arguments) at `path`, or, when `path`
/// names an element, make `value` (an element) its last child element.
pub fn append_path(source: &str, path: &str, value: &StaticValue) -> Result<String, EditError> {
    checked(value)?;
    let (name, segs) = parse_path(path)?;
    let doc = Doc::parse(source)?;
    let (_, root) = doc.binding(&name)?;
    let (segs, target) = locate(root, path, &name, &segs).map_err(|f| f.error)?;
    let op = match shape(target) {
        Shape::List(items) | Shape::Call(items) => Op::Insert {
            segs,
            index: items.len(),
            key: None,
            what: What::Value(value.clone()),
        },
        Shape::Element(_) => {
            let what = What::Value(value.clone());
            check_child(path, &what)?;
            Op::InsertChild {
                segs,
                index: element_children(target).len(),
                what,
            }
        }
        _ => {
            return Err(EditError::invalid(format!(
                "`{path}` is {}, not a list or an element, so nothing can be appended to it",
                describe(target)
            )));
        }
    };
    apply(source, &name, &[op])
}

/// Remove the list element (or call argument), record field, attribute or
/// child element `path` names.
///
/// A record field or attribute that is not there is already removed: the
/// source comes back unchanged. A list index past the end, or a child step
/// that names no child, is [`EditErrorKind::NotFound`]. An element on its own
/// line takes its line (and a comment trailing it on that line) with it;
/// comments on other lines stay.
pub fn remove_path(source: &str, path: &str) -> Result<String, EditError> {
    let (name, segs) = parse_path(path)?;
    let Some((last, parent_path)) = segs.split_last() else {
        return Err(EditError::invalid(format!(
            "`{path}` names a whole binding; remove needs a field, an index or a child step inside one"
        )));
    };
    let mut text = source.to_string();
    // A key written twice is removed twice, so the field is really gone.
    loop {
        let doc = Doc::parse(&text)?;
        let (_, root) = doc.binding(&name)?;
        let (parent_segs, parent) =
            locate(root, path, &name, parent_path).map_err(|f| f.error)?;
        let op = match (last, shape(parent)) {
            (PathSeg::Child(_), Shape::Element(_)) => {
                let (mut segs, _) = locate(root, path, &name, &segs).map_err(|f| f.error)?;
                let Some(PathSeg::ChildAt(index)) = segs.pop() else {
                    return Err(nothing_at(path));
                };
                let op = Op::RemoveChild { segs, index, lead: false };
                return apply(&text, &name, &[op]);
            }
            (PathSeg::Index(_), _) => {
                let (mut segs, _) = locate(root, path, &name, &segs).map_err(|f| f.error)?;
                let Some(PathSeg::Index(index)) = segs.pop() else {
                    return Err(nothing_at(path));
                };
                let op = Op::Remove { segs, index, lead: false };
                return apply(&text, &name, &[op]);
            }
            (PathSeg::Field(key), Shape::Record(fields)) => match field_index(fields, key) {
                Some(index) => Op::Remove {
                    segs: parent_segs,
                    index,
                    lead: false,
                },
                None => return Ok(text),
            },
            (PathSeg::Field(key), Shape::Element(props)) => match attr_index(props, key) {
                Some(index) => Op::Remove {
                    segs: parent_segs,
                    index,
                    lead: false,
                },
                None => return Ok(text),
            },
            _ => return Err(locate(root, path, &name, &segs).err().map_or_else(|| nothing_at(path), |f| f.error)),
        };
        text = apply(&text, &name, &[op])?;
    }
}

/// Move the list element or child element `from` names to `to`, keeping its
/// text — its comments and layout inside — as written.
///
/// `to` is an insert path ([`insert_path`]) read *after* `from` is taken out,
/// so it names where the value ends up: `layers[0]` → `layers[2]` makes the
/// first layer the third. It can be in another container, of either kind:
/// `layers[3]` → `layers[1]/*[0]` moves a top-level layer into a group as its
/// first child. A multi-line value is re-indented to its new depth. A `to`
/// naming the place `from` already is, however it is spelled, changes
/// nothing. The comment trailing the value on its line comes along (among an
/// element's children, on its own line above it).
pub fn move_path(source: &str, from: &str, to: &str) -> Result<String, EditError> {
    let (name, segs) = parse_path(from)?;
    parse_path(to)?;
    let doc = Doc::parse(source)?;
    let (_, root) = doc.binding(&name)?;
    let (mut segs, value) = locate(root, from, &name, &segs).map_err(|f| f.error)?;
    if from.trim() == to.trim() {
        return Ok(source.to_string());
    }
    let parent = segs
        .len()
        .checked_sub(1)
        .and_then(|n| resolve(root, &segs[..n]).ok());
    let (op, what) = match (segs.pop(), parent) {
        (Some(PathSeg::Index(index)), Some(parent))
            if matches!(shape(parent), Shape::List(_) | Shape::Call(_)) =>
        {
            let seq = doc.container(parent)?;
            let item = seq.items.get(index).ok_or_else(|| nothing_at(from))?;
            let what = What::Text {
                text: doc.text(item.start, item.end),
                tail: doc.tail(item),
                indent: doc.line_indent(item.start),
                lead: String::new(),
            };
            (Op::Remove { segs, index, lead: false }, what)
        }
        (Some(PathSeg::ChildAt(index)), Some(parent)) => {
            let start = value.span.start.offset as usize;
            let tail = doc
                .child_items(parent)
                .and_then(|items| items.get(index).map(|item| doc.child_tail(item)))
                .unwrap_or_default();
            let what = What::Text {
                text: doc.expr_text(value),
                tail,
                indent: doc.line_indent(start),
                lead: String::new(),
            };
            (Op::RemoveChild { segs, index, lead: false }, what)
        }
        _ => {
            return Err(EditError::invalid(format!(
                "`{from}`: only a list element (or call argument) or a child element can be moved"
            )));
        }
    };
    let removed = apply(source, &name, std::slice::from_ref(&op))?;
    match plan_insert(&removed, to, what, &Placement::End)? {
        Planned::Done(text) => Ok(text),
        Planned::Op(to_name, to_op) => {
            // Back where it was (`g/image[1]` → `g/*[1]`): nothing moves.
            let same = to_name == name
                && match (&op, &to_op) {
                    (
                        Op::Remove { segs, index, .. },
                        Op::Insert { segs: to_segs, index: to_index, key: None, .. },
                    )
                    | (
                        Op::RemoveChild { segs, index, .. },
                        Op::InsertChild { segs: to_segs, index: to_index, .. },
                    ) => segs == to_segs && index == to_index,
                    _ => false,
                };
            if same {
                return Ok(source.to_string());
            }
            apply(&removed, &to_name, &[to_op])
        }
    }
}

/// Make the children of the element at `path` read as `children` (text as
/// [`StaticValue::Str`], elements, other values as `{…}` holes), keeping its
/// tag and attributes as written. A self-closing element gains a close tag,
/// and one left with no children closes itself. Children that already read
/// as `children` are left byte-identical.
///
/// This is how an element's text is set (`<text>Hi</text>` to
/// `<text>Hello</text>`) when its attributes are not static, so the whole
/// element cannot be set as a value.
pub fn set_children(source: &str, path: &str, children: &[StaticValue]) -> Result<String, EditError> {
    children.iter().try_for_each(checked)?;
    let (name, segs) = parse_path(path)?;
    let doc = Doc::parse(source)?;
    let (stmt, root) = doc.binding(&name)?;
    let (segs, target) = locate(root, path, &name, &segs).map_err(|f| f.error)?;
    let ExprKind::Element { children: old, .. } = &target.kind else {
        return Err(EditError::invalid(format!(
            "`{path}` is {}, not an element",
            describe(target)
        )));
    };
    let bindings = bindings_of(&doc.stmts[..stmt], &doc.chars);
    let current: Option<Vec<StaticValue>> = old
        .iter()
        .map(|c| match c {
            JsxChild::Text(t) => Some(StaticValue::Str(t.clone())),
            JsxChild::Expr(e) => eval(e, &bindings).ok(),
        })
        .collect();
    if current.as_deref() == Some(children) {
        return Ok(source.to_string());
    }
    apply(
        source,
        &name,
        &[Op::ReplaceChildren {
            segs,
            children: children.to_vec(),
        }],
    )
}

// ── Expressions ──────────────────────────────────────────────────────────

/// [`set_path`] with an expression ([`StaticExpr`]): the value at `path`
/// reads as `expr` (`fill={tok.color.ink}`, `shadow(c, radius: 4)`).
///
/// An expression that is a value is set as one, with all of [`set_path`]'s
/// care. Otherwise the parts of it that are values are laid out the same
/// way and each part that is not (a name, a field read, a named-argument
/// call) is written as the module renders it. A place that already reads as
/// `expr` is left byte-identical.
pub fn set_path_expr(source: &str, path: &str, expr: &StaticExpr) -> Result<String, EditError> {
    expr.check().map_err(|e| EditError::invalid(e.message))?;
    if let Some(value) = expr.as_value() {
        return set_path(source, path, &value);
    }
    if reads_as(source, path, expr) {
        return Ok(source.to_string());
    }
    with_holes(source, expr, |value| set_path(source, path, value))
}

/// What [`replace_expr`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replaced {
    pub source: String,
    /// The text that was there, and the text that is now.
    pub old: String,
    pub new: String,
    /// The 1-based line it is on.
    pub line: u32,
}

/// Put the text of an expression, any expression, where the value at `path`
/// is written. Unlike [`set_path_expr`] this adds nothing: a field that is not
/// there is [`EditErrorKind::NotFound`].
///
/// Numbers keep their kind: an int written over a float, also inside a list
/// or a record, becomes that float, since an int there would change what `/`
/// does further on. When the new text has fewer lines, blank ones keep the
/// rest of the file on its lines if they can.
pub fn replace_expr(source: &str, path: &str, text: &str) -> Result<Replaced, EditError> {
    let text = text.trim();
    let value = Doc::parse(&format!("let value = {text}\n"))
        .ok()
        .filter(|doc| matches!(&doc.stmts[..], [stmt] if matches!(stmt.kind, crate::ast::StmtKind::Let { .. })))
        .ok_or_else(|| EditError::invalid(format!("`{text}` is not a Petal expression")))?;
    let (name, segs) = parse_path(path)?;
    let doc = Doc::parse(source)?;
    let (stmt, root) = doc.binding(&name)?;
    let (_, target) = locate(root, path, &name, &segs).map_err(|fail| fail.error)?;
    let was = eval(target, &bindings_of(&doc.stmts[..stmt], &doc.chars));
    let now = value.binding("value").ok().and_then(|(_, e)| eval(e, &[]).ok());
    let new = match (was, now) {
        (Ok(was), Some(now)) => match keep_floats(&was, &now) {
            kept if kept != now => kept.to_source(),
            _ => text.to_string(),
        },
        _ => text.to_string(),
    };
    let (start, end) = (target.span.start.offset as usize, target.span.end.offset as usize);
    let old = doc.text(start, end);
    let (before, after) = (doc.text(0, start), doc.text(end, doc.chars.len()));
    let lines = |s: &str| s.matches('\n').count();
    let blank = "\n".repeat(lines(&old).saturating_sub(lines(&new)));
    let mut out = format!("{before}{new}{blank}{after}");
    if parse_ast(&out).is_err() {
        out = format!("{before}{new}{after}");
        parse_ast(&out).map_err(|e| EditError::new(EditErrorKind::Parse, format!("`{new}` does not fit there: {e}")))?;
    }
    Ok(Replaced { source: out, old, new, line: target.span.start.line as u32 })
}

/// `new`, with each int where `old` has a float made that float.
fn keep_floats(old: &StaticValue, new: &StaticValue) -> StaticValue {
    match (old, new) {
        (StaticValue::Float(_), StaticValue::Int(n)) => StaticValue::Float(*n as f64),
        (StaticValue::List(old), StaticValue::List(new)) => {
            // A longer list takes the kind of the last element there was.
            let was = |i: usize| old.get(i).or(old.last());
            let items = new.iter().enumerate();
            StaticValue::List(items.map(|(i, v)| was(i).map_or_else(|| v.clone(), |o| keep_floats(o, v))).collect())
        }
        (StaticValue::Record(old), StaticValue::Record(new)) => StaticValue::Record(
            new.iter()
                .map(|(k, v)| {
                    let was = old.iter().find(|(name, _)| name == k);
                    (k.clone(), was.map_or_else(|| v.clone(), |(_, o)| keep_floats(o, v)))
                })
                .collect(),
        ),
        _ => new.clone(),
    }
}

/// [`set_binding`] with an expression: the right-hand side of the last
/// top-level binding of `name` reads as `expr`.
pub fn set_binding_expr(source: &str, name: &str, expr: &StaticExpr) -> Result<String, EditError> {
    expr.check().map_err(|e| EditError::invalid(e.message))?;
    if let Some(value) = expr.as_value() {
        return set_binding(source, name, &value);
    }
    if reads_as(source, name, expr) {
        return Ok(source.to_string());
    }
    with_holes(source, expr, |value| set_binding(source, name, value))
}

/// [`insert_path`] with an expression.
pub fn insert_path_expr(
    source: &str,
    path: &str,
    expr: &StaticExpr,
    placement: &Placement,
) -> Result<String, EditError> {
    expr.check().map_err(|e| EditError::invalid(e.message))?;
    if let Some(value) = expr.as_value() {
        return insert_path(source, path, &value, placement);
    }
    with_holes(source, expr, |value| insert_path(source, path, value, placement))
}

/// [`append_path`] with an expression.
pub fn append_path_expr(source: &str, path: &str, expr: &StaticExpr) -> Result<String, EditError> {
    expr.check().map_err(|e| EditError::invalid(e.message))?;
    if let Some(value) = expr.as_value() {
        return append_path(source, path, &value);
    }
    with_holes(source, expr, |value| append_path(source, path, value))
}

/// Whether the value at `path` is written as `expr` already.
fn reads_as(source: &str, path: &str, expr: &StaticExpr) -> bool {
    let Ok((name, segs)) = parse_path(path) else {
        return false;
    };
    let Ok(doc) = Doc::parse(source) else {
        return false;
    };
    let Ok((_, root)) = doc.binding(&name) else {
        return false;
    };
    locate(root, path, &name, &segs).is_ok_and(|(_, target)| same_expr(target, expr))
}

/// Run a value edit with `expr` lowered to a value whose non-value parts are
/// placeholders, then write each part's text in its placeholder's place.
fn with_holes(
    source: &str,
    expr: &StaticExpr,
    edit: impl FnOnce(&StaticValue) -> Result<String, EditError>,
) -> Result<String, EditError> {
    let mut holes = Holes::new(source, expr);
    let value = holes.lower(expr).map_err(|e| EditError::invalid(e.message))?;
    let out = holes.fill(&edit(&value)?);
    match parse_ast(&out) {
        Ok(_) => Ok(out),
        Err(e) => Err(EditError::invalid(format!(
            "the edit would leave source that does not parse: {e}"
        ))),
    }
}

fn parse_path(path: &str) -> Result<(String, Vec<PathSeg>), EditError> {
    parse_edit_path(path).map_err(EditError::invalid)
}

fn nothing_at(path: &str) -> EditError {
    EditError::not_found(format!("`{path}` names no literal value in the source"))
}

/// A path step that names nothing.
struct StepFail {
    /// Which step.
    depth: usize,
    /// The step is a field that the record or element before it lacks (so a
    /// set can add it).
    missing_field: bool,
    error: EditError,
}

/// What `expr` is, for an error message: "a list of 3 elements", "a `<group>`
/// element".
fn describe(expr: &Expr) -> String {
    match shape(expr) {
        Shape::Record(_) => "a record".into(),
        Shape::List(items) => format!("a list of {} elements", items.len()),
        Shape::Call(args) => match &expr.kind {
            ExprKind::Call { function, .. } => match &function.kind {
                ExprKind::Ident(f) => format!("a call to `{f}` with {} arguments", args.len()),
                _ => "a call".into(),
            },
            _ => "a call".into(),
        },
        Shape::Element(_) => format!("a `<{}>` element", tag_of(expr).unwrap_or("?")),
        Shape::Leaf if color_literal(expr).is_some() => "a color".into(),
        Shape::Leaf => match &expr.kind {
            ExprKind::Literal(Literal::Int(_) | Literal::Float(_)) => "a number".into(),
            ExprKind::Literal(Literal::String(_)) => "a string".into(),
            ExprKind::Literal(Literal::Bool(_)) => "a boolean".into(),
            ExprKind::Literal(Literal::Nil) => "nil".into(),
            ExprKind::Ident(name) => {
                format!("the name `{name}` (a path cannot see through a name)")
            }
            _ => "an expression that is not a literal".into(),
        },
    }
}

/// "the `<group>` element at `layers[2]`".
fn describe_at(expr: &Expr, at: &str) -> String {
    let what = describe(expr);
    let what = what.strip_prefix("a ").unwrap_or(&what);
    format!("the {what} at `{at}`")
}

/// Follow the steps of `path` (`name` then `segs`) from `root`, resolving each
/// child step to the position of the child it names
/// ([`PathSeg::ChildAt`]). Returns those steps and the expression they reach;
/// the error names the first step that names nothing and says what is there.
fn locate<'a>(
    root: &'a Expr,
    path: &str,
    name: &str,
    segs: &[PathSeg],
) -> Result<(Vec<PathSeg>, &'a Expr), StepFail> {
    let mut expr = root;
    let mut out = Vec::with_capacity(segs.len());
    for (depth, seg) in segs.iter().enumerate() {
        let at = path_text(name, &segs[..depth]);
        let fail = |missing_field: bool, why: String| StepFail {
            depth,
            missing_field,
            error: EditError::not_found(format!(
                "`{path}`: step `{seg}` names nothing — {why}"
            )),
        };
        let here = describe_at(expr, &at);
        let (next, resolved) = match (seg, shape(expr)) {
            (PathSeg::Field(key), Shape::Record(fields)) => match field_index(fields, key) {
                Some(i) => (element(expr, i), seg.clone()),
                None => return Err(fail(true, format!("{here} has no field `{key}`"))),
            },
            (PathSeg::Field(key), Shape::Element(props)) => match attr_index(props, key) {
                Some(i) => (element(expr, i), seg.clone()),
                None => return Err(fail(true, format!("{here} has no attribute `{key}`"))),
            },
            (PathSeg::Index(i), Shape::List(items) | Shape::Call(items)) => match items.get(*i) {
                Some(item) => (Some(item), seg.clone()),
                None => return Err(fail(false, format!("{here} has no element {i}"))),
            },
            (PathSeg::Index(i), Shape::Element(_)) => {
                return Err(fail(
                    false,
                    format!("{here} is not a list; its child elements are `{at}/*[{i}]`"),
                ));
            }
            (PathSeg::Child(step), Shape::Element(_)) => {
                let children = element_children(expr);
                match select_child(&children, step) {
                    Ok(i) => (Some(children[i]), PathSeg::ChildAt(i)),
                    Err(why) => return Err(fail(false, format!("{here} {why}"))),
                }
            }
            (PathSeg::ChildAt(i), Shape::Element(_)) => {
                (element_children(expr).get(*i).copied(), seg.clone())
            }
            (PathSeg::Field(_), _) => {
                return Err(fail(false, format!("`{at}` is {}, which has no fields", describe(expr))));
            }
            (PathSeg::Index(_), _) => {
                return Err(fail(false, format!("`{at}` is {}, not a list", describe(expr))));
            }
            (PathSeg::Child(_) | PathSeg::ChildAt(_), _) => {
                return Err(fail(false, format!("`{at}` is {}, not an element", describe(expr))));
            }
        };
        expr = next.ok_or_else(|| fail(false, format!("{here} has nothing there")))?;
        out.push(resolved);
    }
    Ok((out, expr))
}

/// Apply `ops` in order to the binding `name` of `source`. Each op is resolved
/// against the text the one before it left, so its indices mean what the plan
/// meant. The result is only returned if it still parses.
fn apply(source: &str, name: &str, ops: &[Op]) -> Result<String, EditError> {
    if ops.is_empty() {
        return Ok(source.to_string());
    }
    // A file whose lines all end in CRLF gets CRLF in what is added too.
    let crlf = source.contains("\r\n") && !source.replace("\r\n", "").contains('\n');
    let mut text = source.to_string();
    let mut next = 0;
    while next < ops.len() {
        let doc = Doc::parse(&text)?;
        let (_, root) = doc.binding(name)?;
        let at = |segs: &[PathSeg]| {
            resolve(root, segs).map_err(|_| EditError::not_found("the edit lost its place"))
        };
        let mut splices = Vec::new();
        match &ops[next] {
            // Replacements do not move one another's paths: do a run at once.
            Op::Replace { .. } => {
                while let Some(Op::Replace { segs, value }) = ops.get(next) {
                    let old = at(segs)?;
                    splices.push(Splice {
                        start: old.span.start.offset as usize,
                        end: old.span.end.offset as usize,
                        text: doc.replacement(old, value),
                    });
                    next += 1;
                }
            }
            Op::Insert {
                segs,
                index,
                key,
                what,
            } => {
                splices = doc.insert(at(segs)?, *index, key.as_deref(), what)?;
                next += 1;
            }
            Op::Remove { segs, index, lead } => {
                splices = doc.remove(at(segs)?, *index, *lead)?;
                next += 1;
            }
            Op::ReplaceAttr { segs, index, value } => {
                splices = doc.replace_attr(at(segs)?, *index, value)?;
                next += 1;
            }
            Op::ReplaceChildren { segs, children } => {
                splices = doc.replace_children(at(segs)?, children)?;
                next += 1;
            }
            Op::InsertChild { segs, index, what } => {
                splices = doc.insert_child(at(segs)?, *index, what)?;
                next += 1;
            }
            Op::RemoveChild { segs, index, lead } => {
                splices = doc.remove_child(at(segs)?, *index, *lead)?;
                next += 1;
            }
        }
        if crlf {
            for splice in &mut splices {
                if splice.text.contains('\n') {
                    splice.text = splice.text.replace("\r\n", "\n").replace('\n', "\r\n");
                }
            }
        }
        text = apply_splices(&doc.chars, &splices);
    }
    match parse_ast(&text) {
        Ok(_) => Ok(text),
        Err(e) => Err(EditError::invalid(format!(
            "the edit would leave source that does not parse: {e}"
        ))),
    }
}

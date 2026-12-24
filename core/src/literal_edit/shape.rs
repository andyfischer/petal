//! Reading the shape of a literal: what kind of container an expression is,
//! and resolving a path to the expression it names.

use crate::ast::{Expr, ExprKind, RecordField};
use crate::edit_path::{element_children, select_child};
use crate::rewrite::PathSeg;
use crate::static_value::{StaticValue, color_literal, record_field};

// ── Reading the shape of a literal ───────────────────────────────────────

/// What a path step can enter.
pub(super) enum Shape<'a> {
    Record(&'a [RecordField]),
    List(&'a [Expr]),
    /// The positional arguments of a call to a plain name: a constructor like
    /// `vec3(0.3, -1.0, 0.5)`.
    Call(&'a [Expr]),
    /// An element's attributes. A `.name` step enters an attribute, and a
    /// child step (`/tag[n]`, resolved to [`PathSeg::ChildAt`]) a child
    /// element.
    Element(&'a [(String, Expr)]),
    /// A scalar, a color literal (one token, whatever it lowers to), or an
    /// expression that is not a literal at all.
    Leaf,
}

pub(super) fn shape(expr: &Expr) -> Shape<'_> {
    if color_literal(expr).is_some() {
        return Shape::Leaf;
    }
    match &expr.kind {
        ExprKind::Record(fields) => Shape::Record(fields),
        ExprKind::List(items) => Shape::List(items),
        ExprKind::Call {
            function,
            args,
            arg_names,
        } if matches!(function.kind, ExprKind::Ident(_))
            && arg_names.iter().all(Option::is_none) =>
        {
            Shape::Call(args)
        }
        ExprKind::Element { props, .. } => Shape::Element(props),
        _ => Shape::Leaf,
    }
}

/// Index of the attribute `key` — the last one, which is the one a read sees.
pub(super) fn attr_index(props: &[(String, Expr)], key: &str) -> Option<usize> {
    props.iter().rposition(|(k, _)| k == key)
}

/// Index of the field `key` — the last one, which is the one a read sees.
pub(super) fn field_index(fields: &[RecordField], key: &str) -> Option<usize> {
    fields
        .iter()
        .rposition(|f| record_field(f).is_some_and(|(k, _)| k == key))
}

/// The value expression of element `index` of a container.
pub(super) fn element(expr: &Expr, index: usize) -> Option<&Expr> {
    match shape(expr) {
        Shape::Record(fields) => record_field(fields.get(index)?).map(|(_, value)| value),
        Shape::List(items) | Shape::Call(items) => items.get(index),
        Shape::Element(props) => props.get(index).map(|(_, value)| value),
        Shape::Leaf => None,
    }
}

/// Follow `segs` from `root`. `Err(i)` is the index of the first step that
/// names nothing.
pub(super) fn resolve<'a>(root: &'a Expr, segs: &[PathSeg]) -> Result<&'a Expr, usize> {
    let mut expr = root;
    for (depth, seg) in segs.iter().enumerate() {
        let index = match (seg, shape(expr)) {
            (PathSeg::Field(key), Shape::Record(fields)) => field_index(fields, key),
            (PathSeg::Field(key), Shape::Element(props)) => attr_index(props, key),
            (PathSeg::Index(i), Shape::List(_) | Shape::Call(_)) => Some(*i),
            (PathSeg::ChildAt(i), Shape::Element(_)) => {
                expr = element_children(expr).get(*i).copied().ok_or(depth)?;
                continue;
            }
            (PathSeg::Child(step), Shape::Element(_)) => {
                let children = element_children(expr);
                expr = children[select_child(&children, step).map_err(|_| depth)?];
                continue;
            }
            _ => None,
        };
        expr = index.and_then(|i| element(expr, i)).ok_or(depth)?;
    }
    Ok(expr)
}

/// No attribute of the element is written twice.
pub(super) fn unique_attrs(shape: Shape) -> bool {
    let Shape::Element(props) = shape else {
        return false;
    };
    props
        .iter()
        .enumerate()
        .all(|(i, (key, _))| props[..i].iter().all(|(other, _)| other != key))
}

pub(super) fn unique_keys(fields: &[(String, StaticValue)]) -> bool {
    fields
        .iter()
        .enumerate()
        .all(|(i, (key, _))| fields[..i].iter().all(|(other, _)| other != key))
}

/// Every field is `key: value` and no key repeats — the records a field path
/// names unambiguously.
pub(super) fn unique_named(fields: &[RecordField]) -> bool {
    fields.iter().enumerate().all(|(i, field)| match record_field(field) {
        Some((key, _)) => fields[..i]
            .iter()
            .all(|other| record_field(other).is_none_or(|(k, _)| k != key)),
        None => false,
    })
}

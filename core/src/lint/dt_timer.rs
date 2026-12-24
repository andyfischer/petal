//! **`dt-timer`** — a `state` that measures time by summing `dt()`.
//!
//! ```text
//! state age = 0.0                 state born = time()
//! age += dt()               =>    let age = time() - born
//! if age > 2.0 then … end         if age > 2.0 then … end
//! ```
//!
//! A sum of `dt()` leaves a different value in `state` after every run, so
//! the run never settles and a host that sleeps between events
//! (docs/internals/clock-values.md) has to run the script on every frame for as
//! long as the line is reached. A stored timestamp is written once;
//! `time() - born` is a clock value, and a question about it (`age > 2.0`)
//! costs one run when its answer changes.
//!
//! The rule fires on an assignment that adds `dt()` to a `state`, or takes
//! it away, and nothing else: `age += dt()`, `left -= dt()`,
//! `set t = get t + dt()`, `row.age += dt() * 2.0`. The step may be scaled
//! by a literal. Anything else is taken to be motion, which is what `dt()`
//! is for, and is left alone:
//!
//! ```text
//! x += vel * dt()          # integrating a velocity
//! phase += dt() * speed    # a rate that changes
//! ```
//!
//! Nor is a sum inside `if playing then …` or `if !paused then …`, where the
//! condition, or a side of its `&&`, is a `state` of the file: that is a clock
//! with a switch, which does not run while it is off and which a stored
//! timestamp cannot replace. A comparison is no switch (`if tip != "" then`).
//!
//! Report only: the rewrite moves the reads of the name as well as the
//! write, and a countdown that is paused or reset somewhere else needs the
//! author. A program that draws every frame anyway (a game) loses nothing
//! by summing; `# petal-lint-ignore-file dt-timer` says so.

use crate::cold_sort::ColdSort;
use std::collections::HashSet;

use crate::ast::{
    AssignTarget, BinOp, ElseBranch, Expr, ExprKind, ExprVisitor, Literal, Stmt, StmtKind, UnaryOp,
    walk_expr, walk_stmt,
};

use super::Fix;

/// The clock step's name, as petal-ui and the hosts that follow it bind it.
const DT: &str = "dt";

pub(super) fn plan_dt_timer_reports(stmts: &[Stmt]) -> Vec<Fix> {
    let mut finder = Finder {
        states: HashSet::new(),
        fixes: Vec::new(),
    };
    // A file that declares its own `dt` means something else by it.
    let own_dt = {
        struct Decls(bool);
        impl ExprVisitor for Decls {
            fn visit_stmt(&mut self, s: &Stmt) {
                match &s.kind {
                    StmtKind::FnDecl { name, .. } if name == DT => self.0 = true,
                    _ => {}
                }
                walk_stmt(self, s);
            }
        }
        let mut d = Decls(false);
        for s in stmts {
            d.visit_stmt(s);
        }
        d.0
    };
    if own_dt {
        return Vec::new();
    }
    // Every name the file declares `state`. Names, not scopes: a `let` that
    // shadows one is rare, and the finding can be ignored where it does.
    struct States<'a>(&'a mut HashSet<String>);
    impl ExprVisitor for States<'_> {
        fn visit_stmt(&mut self, s: &Stmt) {
            if let StmtKind::State { name, .. } = &s.kind {
                self.0.insert(name.clone());
            }
            walk_stmt(self, s);
        }
    }
    let mut states = States(&mut finder.states);
    for s in stmts {
        states.visit_stmt(s);
    }
    if finder.states.is_empty() {
        return Vec::new();
    }
    for s in stmts {
        finder.visit_stmt(s);
    }
    finder.fixes.cold_sort_by_key(|f| f.anchor);
    finder.fixes
}

struct Finder {
    states: HashSet<String>,
    fixes: Vec<Fix>,
}

impl Finder {
    /// Whether `cond` is a `state` switch: a bare `playing` or `!paused`,
    /// alone or as a side of `&&`.
    fn is_switch(&self, cond: &Expr) -> bool {
        match &cond.kind {
            ExprKind::BinaryOp { op: BinOp::And, left, right } => {
                self.is_switch(left) || self.is_switch(right)
            }
            ExprKind::UnaryOp { op: UnaryOp::Not, operand } => self.is_state_name(operand),
            _ => self.is_state_name(cond),
        }
    }

    fn is_state_name(&self, e: &Expr) -> bool {
        matches!(&e.kind, ExprKind::Ident(name) | ExprKind::CellGet(name) if self.states.contains(name))
    }
}

impl ExprVisitor for Finder {
    fn visit_expr(&mut self, e: &Expr) {
        // The `then` branch of a switch holds nothing to report.
        if let ExprKind::If { condition, else_body, .. } = &e.kind
            && self.is_switch(condition)
        {
            self.visit_expr(condition);
            match else_body {
                Some(ElseBranch::Block(stmts)) => stmts.iter().for_each(|s| self.visit_stmt(s)),
                Some(ElseBranch::ElseIf(e)) => self.visit_expr(e),
                None => {}
            }
            return;
        }
        walk_expr(self, e);
    }

    fn visit_stmt(&mut self, s: &Stmt) {
        if let StmtKind::Assign { target, value } | StmtKind::Set { target, value } = &s.kind
            && let Some(root) = target_root(target)
            && self.states.contains(root)
            && let Some(op) = dt_step(target, value)
        {
            let shown = target_text(target);
            let message = match op {
                BinOp::Sub => format!(
                    "`{shown}` counts down by `dt()`, so `state` changes on every run and the \
                     script is run every frame; store when it ends (`state until = time() + d`) \
                     and ask `time() < until`"
                ),
                _ => format!(
                    "`{shown}` sums `dt()`, so `state` changes on every run and the script is \
                     run every frame; store when it started (`state at = time()`) and use \
                     `time() - at`"
                ),
            };
            self.fixes.push(Fix {
                anchor: s.span.start.offset as usize,
                message,
                splices: Vec::new(),
            });
        }
        walk_stmt(self, s);
    }
}

/// The name a target's place starts at: `age`, or `row` of `row.age` and
/// `rows[i].age`.
fn target_root(target: &AssignTarget) -> Option<&str> {
    match target {
        AssignTarget::Name(name) => Some(name),
        AssignTarget::Field(object, _) | AssignTarget::Index(object, _) => expr_root(object),
    }
}

fn expr_root(e: &Expr) -> Option<&str> {
    match &e.kind {
        ExprKind::Ident(name) | ExprKind::CellGet(name) => Some(name),
        ExprKind::FieldAccess { object, .. } | ExprKind::IndexAccess { object, .. } => {
            expr_root(object)
        }
        _ => None,
    }
}

fn target_text(target: &AssignTarget) -> String {
    match target {
        AssignTarget::Name(name) => name.clone(),
        AssignTarget::Field(object, field) => match expr_root(object) {
            Some(root) if matches!(object.kind, ExprKind::Ident(_) | ExprKind::CellGet(_)) => {
                format!("{root}.{field}")
            }
            _ => format!("….{field}"),
        },
        AssignTarget::Index(object, _) => match expr_root(object) {
            Some(root) => format!("{root}[…]"),
            None => "…".to_string(),
        },
    }
}

/// `target ± step` where `step` is `dt()`, possibly scaled by a literal:
/// the operator. `dt() + target` counts too.
fn dt_step(target: &AssignTarget, value: &Expr) -> Option<BinOp> {
    let ExprKind::BinaryOp { op, left, right } = &value.kind else {
        return None;
    };
    match op {
        BinOp::Add if reads_target(left, target) && is_dt_step(right) => Some(BinOp::Add),
        BinOp::Add if reads_target(right, target) && is_dt_step(left) => Some(BinOp::Add),
        BinOp::Sub if reads_target(left, target) && is_dt_step(right) => Some(BinOp::Sub),
        _ => None,
    }
}

/// Whether `e` reads the place `target` writes. Names and fields of names
/// are compared; an indexed place is taken on trust when its field or root
/// agrees, since the parser only builds `p = p + e` shapes from `p += e`.
fn reads_target(e: &Expr, target: &AssignTarget) -> bool {
    match (target, &e.kind) {
        (AssignTarget::Name(name), ExprKind::Ident(n) | ExprKind::CellGet(n)) => n == name,
        (AssignTarget::Field(object, field), ExprKind::FieldAccess { object: o, field: f }) => {
            f == field && expr_root(o).is_some() && expr_root(o) == expr_root(object)
        }
        (AssignTarget::Index(object, _), ExprKind::IndexAccess { object: o, .. }) => {
            expr_root(o).is_some() && expr_root(o) == expr_root(object)
        }
        _ => false,
    }
}

fn is_dt_step(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::BinaryOp { op: BinOp::Mul, left, right } => {
            (is_dt(left) && is_number(right)) || (is_number(left) && is_dt(right))
        }
        ExprKind::BinaryOp { op: BinOp::Div, left, right } => is_dt(left) && is_number(right),
        _ => is_dt(e),
    }
}

/// `dt()`, or a qualified `ui.dt()`.
fn is_dt(e: &Expr) -> bool {
    let ExprKind::Call { function, args, .. } = &e.kind else {
        return false;
    };
    if !args.is_empty() {
        return false;
    }
    match &function.kind {
        ExprKind::Ident(name) => name == DT,
        ExprKind::FieldAccess { object, field } => {
            field == DT && matches!(object.kind, ExprKind::Ident(_))
        }
        _ => false,
    }
}

fn is_number(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Literal(Literal::Int(_) | Literal::Float(_)) => true,
        ExprKind::UnaryOp { op: UnaryOp::Neg, operand } => is_number(operand),
        _ => false,
    }
}

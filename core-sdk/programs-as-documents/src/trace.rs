//! Where a computed value may have come from: every literal it could have
//! been read from, when one trace can't say which.
//!
//! [`petal::provenance::trace_value`] follows a value back through plain
//! data flow and stops where the program chose: an `if` (which arm ran?), a
//! `??` (was the left side nil?), a list read at a computed index
//! (`notes[i]`), an item a `map` callback reads (`t.label` for each `t` of
//! a list). The run knows which way each choice went, and the output shows
//! the value that came out. So [`candidates`] walks every way on from such
//! a stop (both arms, every entry of the list, every item), and keeps the
//! constant literals whose value is the one the output has: the literals
//! the value may flow from unchanged. The resolver edits each in turn and
//! keeps the edit the rerun shows makes the intent hold (and changes
//! nothing else, or asks): verification picks the literal that really ran.

use petal::program::{Program, TermId, TermOp};
use petal::provenance::{self, TraceEnd};
use petal::source_map::SourceSpan;
use petal::static_value::StaticValue;

use crate::output_map::OutputNode;
use crate::run::DocumentRun;

/// How many literals [`candidates`] returns at most, and how many steps it
/// walks: each candidate costs the resolver a rerun.
const MAX_CANDIDATES: usize = 6;
const MAX_STEPS: usize = 200;

/// A constant literal a value may flow from unchanged.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// The literal's term and where it is written.
    pub term: TermId,
    pub span: SourceSpan,
    /// Whether the way to it went through a choice the program made (an
    /// arm, an item): the literal may have been the value only some of the
    /// times this code ran.
    pub chosen: bool,
}

/// The constant literals the value of term `start` of the element literal
/// that built `node` may have been read from, when they hold `value` (the
/// value the output has): first those reached without a choice, then the
/// rest in source order. Empty when none is found.
pub fn candidates(run: &DocumentRun, node: &OutputNode, start: TermId, value: &StaticValue) -> Vec<Candidate> {
    let program = run.program();
    let Some(origin) = run.env.element_origin(node.element) else { return Vec::new() };
    let chain: Vec<TermId> = origin.chain.to_vec();
    let mut w = Walk { program, chain: &chain, value, out: Vec::new(), steps: 0 };
    w.walk(start, 0, false, &[]);
    w.out.sort_by_key(|c| (c.chosen, c.span.file.0, c.span.start.offset));
    w.out.dedup_by_key(|c| c.term);
    w.out.truncate(MAX_CANDIDATES);
    w.out
}

struct Walk<'a> {
    program: &'a Program,
    chain: &'a [TermId],
    value: &'a StaticValue,
    out: Vec<Candidate>,
    steps: usize,
}

/// A read to apply to whatever a walk reaches: a record's field, or a
/// list's entry at an index (`None`: any entry).
#[derive(Debug, Clone)]
enum Read {
    Field(String),
    Index(Option<usize>),
}

impl Walk<'_> {
    /// Walk from term `cur` (in the frame `chain[pos]` called) to the
    /// literals it may be read from, applying `reads` (innermost last) to
    /// what it reaches.
    fn walk(&mut self, cur: TermId, pos: usize, chosen: bool, reads: &[Read]) {
        self.steps += 1;
        if self.steps > MAX_STEPS || self.out.len() >= MAX_CANDIDATES * 2 {
            return;
        }
        let p = self.program;
        let tr = provenance::trace_value(p, cur, &self.chain[pos.min(self.chain.len())..]);
        let pos = match &tr.end_chain {
            Some(c) => self.chain.len() - c.len(),
            None => return,
        };
        let end = tr.end;
        let Some(t) = p.terms.get(end.0 as usize) else { return };
        // What the walk reached, with the reads still to apply.
        if let Some((read, rest)) = reads.split_last() {
            match (&t.op, read) {
                (TermOp::AllocList, Read::Index(Some(i))) => {
                    if let Some(&v) = t.inputs.get(*i) {
                        self.walk(v, pos, chosen, rest);
                    }
                    return;
                }
                (TermOp::AllocList, Read::Index(None)) => {
                    for &v in t.inputs.clone().iter() {
                        self.walk(v, pos, true, rest);
                    }
                    return;
                }
                (TermOp::AllocMap { .. } | TermOp::AllocMapSpread { .. }, Read::Field(f)) => {
                    if let Some(v) = record_field(p, end, f) {
                        self.walk(v, pos, chosen, rest);
                    }
                    return;
                }
                _ => {}
            }
        }
        if reads.is_empty()
            && let TraceEnd::Constant(c) = &tr.end_kind
        {
            if crate::intent::same(c, self.value)
                && let Some(span) = p.source_map.get(end).copied()
            {
                self.out.push(Candidate { term: end, span, chosen });
            }
            return;
        }
        // A literal whose whole value is written in it (a colour `:112233`
        // is a record literal at run time).
        if reads.is_empty()
            && matches!(tr.end_kind, TraceEnd::Literal)
            && !matches!(t.op, TermOp::AllocElement { .. })
        {
            let written = p.source_map.get(end).copied().and_then(|span| {
                let text = provenance::span_text(p, &span)?;
                let v = petal::static_expr::StaticExpr::parse(&text).ok()?.as_value()?;
                Some((span, v))
            });
            if let Some((span, v)) = written
                && crate::intent::same(&v, self.value)
            {
                self.out.push(Candidate { term: end, span, chosen });
            }
            return;
        }
        match &t.op {
            // Either arm's value.
            TermOp::Branch => {
                for b in t.child_blocks.clone() {
                    if let Some(v) = block_value(p, b) {
                        self.walk(v, pos, true, reads);
                    }
                }
            }
            // The left side, or the right one.
            TermOp::Coalesce => {
                if let Some(&left) = t.inputs.first() {
                    self.walk(left, pos, true, reads);
                }
                if let Some(&b) = t.child_blocks.first()
                    && let Some(v) = block_value(p, b)
                {
                    self.walk(v, pos, true, reads);
                }
            }
            TermOp::GetField(f) => {
                let (Some(f), Some(&obj)) = (p.get_string_constant(*f), t.inputs.first()) else { return };
                let mut more = reads.to_vec();
                more.push(Read::Field(f.to_string()));
                self.walk(obj, pos, chosen, &more);
            }
            TermOp::GetIndex => {
                let (Some(&obj), Some(&ix)) = (t.inputs.first(), t.inputs.get(1)) else { return };
                let index = match provenance::constant_at(p, ix) {
                    Some(StaticValue::Int(i)) => usize::try_from(i).ok(),
                    _ => None,
                };
                let mut more = reads.to_vec();
                more.push(Read::Index(index));
                self.walk(obj, pos, chosen, &more);
            }
            // The item a `map` callback (or a `for` loop) reads: any entry
            // of the list it maps.
            TermOp::Copy if t.inputs.is_empty() => {
                if let Some((list, next, _)) = crate::scope::per_item_source(p, end, self.chain, pos) {
                    let mut more = reads.to_vec();
                    more.push(Read::Index(None));
                    self.walk(list, next, true, &more);
                }
            }
            _ => {}
        }
    }
}

/// The value of block `b`: its last term.
fn block_value(program: &Program, b: petal::program::BlockId) -> Option<TermId> {
    program.blocks.get(b.0 as usize).and_then(|b| b.terms.last().copied())
}

/// The input of record literal `rec` for field `field`: a named field of
/// an `AllocMap`, or of an `AllocMapSpread` with no spread after it.
fn record_field(program: &Program, rec: TermId, field: &str) -> Option<TermId> {
    let t = program.terms.get(rec.0 as usize)?;
    match &t.op {
        TermOp::AllocMap { fields, .. } => {
            let i = fields.iter().rposition(|k| program.get_string_constant(*k) == Some(field))?;
            t.inputs.get(i).copied()
        }
        TermOp::AllocMapSpread { entries } => {
            let mut found = None;
            for e in entries {
                match e {
                    petal::program::MapSpreadEntry::Spread(_) => found = None,
                    petal::program::MapSpreadEntry::Named(k, i) => {
                        if program.get_string_constant(*k) == Some(field) {
                            found = t.inputs.get(*i).copied();
                        }
                    }
                }
            }
            found
        }
        _ => None,
    }
}

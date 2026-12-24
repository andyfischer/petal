//! Why a value is what it is: the tree behind `petal why`, and the short trace
//! under a failed test or a runtime error.
//!
//! [`TraceBuffer::explain`] answers in terms, one last value each. This answers
//! the way a person would read the source: it names bindings, calls, fields and
//! conditions, and follows a value into the call that returned it, out of a
//! parameter to the argument, through the branch that was taken and to the
//! `set` that last wrote a `var`. Each step is valued as of the moment it was
//! used, which the trace's activations ([`crate::trace::Activation`]) make
//! possible: one expression in a loop or a recursive function has many values.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;

use crate::backend::OptFlags;
use crate::env::Env;
use crate::heap::Heap;
use crate::policy::RunPolicy;
use crate::program::{
    BlockId, FunctionId, MapSpreadEntry, Program, ProgramId, TermId, TermOp, base_fn_name,
};
use crate::source_map::ENTRY_FILE;
use crate::trace::{Failure, TraceBuffer, TraceEvent, squeeze};
use crate::value::{self, Value};

/// The longest value or source line printed whole, in characters.
const MAX_TEXT: usize = 72;
/// The same for a record or a list.
const MAX_PARTS: usize = 44;

/// How far back one part is followed through things that only carried it.
/// A record a loop updates is carried several times on every pass.
const MAX_CARRIES: usize = 400_000;
/// How many calls of a callback are steps of one `sum(map(…))`.
const MAX_CALLBACKS: usize = 12;
/// How many steps that are not shown are followed one inside the other.
const MAX_DEPTH: u32 = 48;
/// Builtins that return one of the elements they were given.
const PICKS: &[&str] = &["max", "min", "first", "last", "get", "nth", "find", "max_by", "min_by", "pop"];

/// One step of the answer.
#[derive(Debug, Clone, Default)]
pub struct Node {
    /// What has the value: `total`, `p.hours`, `pay(hours: 45, base: 20)`.
    pub label: String,
    pub value: Option<String>,
    /// How the value got there, when the source line does not say.
    pub note: Option<String>,
    pub file: String,
    pub line: u32,
    /// The source line, trimmed.
    pub source: String,
    pub children: Vec<Node>,
}

/// The answer: the steps, and how many more there were than the limit.
#[derive(Debug, Clone, Default)]
pub struct Answer {
    /// What was asked about, when the steps alone do not show it.
    pub heading: Option<String>,
    pub nodes: Vec<Node>,
    /// Whether steps were left out to keep to the limit.
    pub cut: bool,
}

/// Which part of a record, list or map.
#[derive(Clone)]
enum Key {
    Field(String),
    At(usize),
    Entry(Value),
}

/// A value at a moment: what `term` held in `activation` before `bound`, or
/// the part of it at `path`. Following the part and not the whole is what
/// takes "this total is wrong" to the line that made it, past every list,
/// record and callback that only carried it.
#[derive(Clone)]
struct Point {
    term: TermId,
    activation: u64,
    bound: u64,
    /// The whole value, when whoever used it recorded it.
    known: Option<Value>,
    path: Vec<Key>,
}

/// What a term with no instruction of its own stands for.
#[derive(Clone, Copy)]
enum Binding {
    Param(FunctionId, usize),
    Capture(FunctionId, usize),
    Loop(TermId),
}

/// Where a value goes next: what to print for it, and what it was made from.
struct Step {
    node: Node,
    from: Vec<Point>,
}

pub struct Why<'a> {
    program: &'a Program,
    heap: &'a Heap,
    trace: &'a TraceBuffer,
    /// How the entry file is named in the answer.
    entry: String,
    events: Vec<&'a TraceEvent>,
    of_term: HashMap<TermId, Vec<usize>>,
    /// The events of each activation, oldest first.
    of_activation: HashMap<u64, Vec<usize>>,
    /// The calls a builtin made (the function given to `map`), by the
    /// sequence number of the builtin's own event.
    callbacks: HashMap<u64, Vec<u64>>,
    calls: HashMap<(u64, TermId), Vec<u64>>,
    bindings: HashMap<TermId, Binding>,
    returned: HashSet<TermId>,
    /// What each join can take its value from.
    phi_sources: HashMap<TermId, Vec<TermId>>,
    /// The closure term of each function.
    makers: HashMap<FunctionId, TermId>,
    /// How deep [`gather`](Self::gather) is in code it does not show.
    depth: std::cell::Cell<u32>,
}

impl<'a> Why<'a> {
    pub fn new(program: &'a Program, heap: &'a Heap, trace: &'a TraceBuffer, entry: &str) -> Self {
        let events: Vec<&TraceEvent> = trace.events().collect();
        let mut of_term: HashMap<TermId, Vec<usize>> = HashMap::new();
        let mut of_activation: HashMap<u64, Vec<usize>> = HashMap::new();
        for (i, e) in events.iter().enumerate() {
            of_term.entry(e.term_id).or_default().push(i);
            of_activation.entry(e.activation).or_default().push(i);
        }
        let mut calls: HashMap<(u64, TermId), Vec<u64>> = HashMap::new();
        let mut callbacks: HashMap<u64, Vec<u64>> = HashMap::new();
        for a in trace.activations() {
            let Some(parent) = a.parent else { continue };
            if let Some(site) = a.call_site {
                calls.entry((parent, site)).or_default().push(a.id);
            } else if let Some(events_of) = of_activation.get(&parent) {
                // A builtin's event follows everything its callbacks did, and
                // the caller does nothing in between.
                let at = events_of.partition_point(|&i| events[i].sequence < a.started);
                if let Some(&i) = events_of.get(at) {
                    callbacks.entry(events[i].sequence).or_default().push(a.id);
                }
            }
        }
        Self {
            entry: entry.to_string(),
            events,
            of_term,
            of_activation,
            callbacks,
            calls,
            bindings: bindings(program),
            returned: program
                .terms
                .iter()
                .filter(|t| matches!(t.op, TermOp::Return))
                .filter_map(|t| t.inputs.first().copied())
                .collect(),
            phi_sources: program.blocks.iter().flat_map(|b| &b.phi_outs).fold(
                HashMap::new(),
                |mut all: HashMap<_, Vec<_>>, o| {
                    all.entry(o.dest_term).or_default().push(o.src_term);
                    all
                },
            ),
            makers: program
                .terms
                .iter()
                .rev()
                .filter_map(|t| match t.op {
                    TermOp::MakeClosure(f) => Some((f, t.id)),
                    _ => None,
                })
                .collect(),
            depth: std::cell::Cell::new(0),
            program,
            heap,
            trace,
        }
    }

    // ------------------------------------------------------------ questions

    /// Answer `query`: a binding (`total`, `pay.rate`), a function (`pay`, its
    /// last call), a line (`pay.ptl:12`), `error` for what the run failed on,
    /// or any text the program printed. `None` when nothing matches.
    pub fn ask(&self, query: &str, limit: usize) -> Option<Answer> {
        let query = query.trim();
        if query == "error"
            && let Some(f) = self.trace.failure()
        {
            return Some(self.failure(f, limit));
        }
        if let Some((file, line)) = query.rsplit_once(':')
            && let Ok(line) = line.parse::<u32>()
            && let Some(p) = self.at_line(file, line)
        {
            return Some(self.answer(None, vec![p], limit));
        }
        if let Some(p) = self.named(query) {
            return Some(self.answer(None, vec![p], limit));
        }
        if let Some(p) = self.last_call_of(query) {
            return Some(self.answer(None, vec![p], limit));
        }
        self.printed(query, limit)
    }

    /// What the instruction a run failed at was working with.
    pub fn failure(&self, f: Failure, limit: usize) -> Answer {
        let points = self.inputs_at(f.term_id, f.activation, f.sequence, None);
        self.answer(None, points, limit)
    }

    /// The value an expectation written at `file:line:column` was given, the
    /// `nth` time it did not hold.
    pub fn expectation(&self, file: &str, line: u32, column: u32, nth: usize, limit: usize) -> Option<Answer> {
        let e = self
            .events
            .iter()
            .filter(|e| e.result == Value::Bool(false))
            .filter(|e| {
                self.program.source_map.get(e.term_id).is_some_and(|s| {
                    s.start.line == line && s.start.column == column && self.file_of(e.term_id) == file
                })
            })
            .nth(nth)?;
        let points = self.inputs_at(e.term_id, e.activation, e.sequence, Some(0));
        Some(self.answer(None, points, limit))
    }

    /// What the first printed line that holds `text` was made from.
    fn printed(&self, text: &str, limit: usize) -> Option<Answer> {
        let wanted = squeeze(text);
        if wanted.is_empty() {
            return None;
        }
        let (event, line) = self.events.iter().find_map(|e| {
            if self.builtin_name(e.term_id) != Some("print") {
                return None;
            }
            let shown: Vec<String> = e
                .inputs
                .iter()
                .filter(|v| self.heap.is_live(**v))
                .map(|v| value::value_to_display_string(v, self.heap))
                .collect();
            let shown = shown.join(" ");
            let line = shown.lines().find(|l| squeeze(l).contains(&wanted))?;
            Some((*e, line.trim().to_string()))
        })?;
        let heading = Some(format!("printed: {}", clip_to(&line, 120)));
        // A quoted number is asked about itself; words stand for their line.
        let number = wanted.chars().any(|c| c.is_ascii_digit());
        let wanted = if number { wanted } else { squeeze(&line) };
        // Where that text was first put together: the shortest string that
        // holds it, and the last one made before the print.
        let mut born: Option<(usize, u64, &TraceEvent)> = None;
        for e in self.events.iter().filter(|e| e.sequence < event.sequence) {
            let Value::String(id) = e.result else { continue };
            let op = &self.program.get_term(e.term_id).op;
            if matches!(op, TermOp::Constant(_) | TermOp::Copy | TermOp::Phi) || !self.heap.is_live(e.result) {
                continue;
            }
            let text = self.heap.get_string(id);
            if born.is_some_and(|(len, ..)| text.len() > len) || !squeeze(text).contains(&wanted) {
                continue;
            }
            born = Some((text.len(), e.sequence, e));
        }
        let mut points = Vec::new();
        match born {
            Some((_, _, e)) => {
                let p = self.point(e.term_id, e.activation, e.sequence + 1);
                // An interpolation is the line again: start with its parts.
                if self.call_of(e).is_some() {
                    points.push(p);
                } else {
                    self.gather_op(e.term_id, e, &mut points);
                }
            }
            None => points = self.inputs_at(event.term_id, event.activation, event.sequence, None),
        }
        // Only some of the parts may be the part asked about.
        let matches = |p: &Point| {
            self.value_at(p).is_some_and(|v| {
                let shown = value::value_to_display_string(&v, self.heap);
                let shown = shown.trim();
                !shown.is_empty() && (wanted.contains(shown) || shown.contains(&wanted))
            })
        };
        if number && points.iter().any(matches) {
            points.retain(matches);
        }
        let mut answer = self.answer(heading, points, limit);
        if answer.nodes.is_empty() {
            answer.nodes.push(self.node_at(event.term_id, "print".to_string(), None));
        }
        Some(answer)
    }

    /// The last value of the binding `query` names: `name`, or `fn.name`.
    fn named(&self, query: &str) -> Option<Point> {
        let (function, name) = match query.rsplit_once('.') {
            Some((f, n)) => (Some(f), n),
            None => (None, query),
        };
        let newest = self
            .program
            .terms
            .iter()
            .filter(|t| t.name.as_deref().map(base_fn_name) == Some(name))
            .filter(|t| !matches!(t.op, TermOp::MakeClosure(_) | TermOp::MakeOverloadSet))
            .filter(|t| self.line_of(t.id) > 0 && !self.in_library(t.id))
            .filter(|t| function.is_none_or(|f| self.function_name_of(t.id).as_deref() == Some(f)))
            .filter_map(|t| self.of_term.get(&t.id)?.last().map(|&i| self.events[i]))
            .max_by_key(|e| e.sequence);
        if let Some(e) = newest {
            // A `var` is asked about by its name: its last write, not its cell.
            return Some(self.point(e.term_id, e.activation, e.sequence + 1));
        }
        // A parameter has no instruction of its own.
        let param = self
            .program
            .functions
            .iter()
            .filter(|f| function.is_none_or(|n| f.name.as_deref().map(base_fn_name) == Some(n)))
            .filter_map(|f| f.params.iter().position(|p| p == name).map(|i| (f.id, i)))
            .filter_map(|(f, i)| {
                let a = self.trace.activations().rev().find(|a| a.function == Some(f))?;
                let term = *self.bindings.iter().find(
                    |(_, b)| matches!(b, Binding::Param(g, j) if *g == f && *j == i),
                )?.0;
                (!self.in_library(body_term(self.program, f)?))
                    .then_some((a.id, term))
            })
            .max_by_key(|(a, _)| *a);
        param.map(|(a, term)| self.point(term, a, u64::MAX))
    }

    fn last_call_of(&self, name: &str) -> Option<Point> {
        let a = self.trace.activations().rev().find(|a| {
            a.call_site.is_some()
                && a.parent.is_some()
                && a.function.is_some_and(|f| {
                    self.program.functions[f.0 as usize].name.as_deref().map(base_fn_name) == Some(name)
                })
        })?;
        Some(self.point(a.call_site?, a.parent?, u64::MAX))
    }

    /// The last value made at a source line: its binding, else its widest
    /// expression.
    fn at_line(&self, file: &str, line: u32) -> Option<Point> {
        let tail = |f: &str| f.rsplit('/').next().unwrap_or(f).to_string();
        let e = self
            .of_term
            .iter()
            .filter(|(t, _)| self.line_of(**t) == line && tail(&self.file_of(**t)) == tail(file))
            .filter(|(t, _)| !self.is_function_value(**t))
            .filter_map(|(t, at)| {
                let span = self.program.source_map.get(*t)?;
                let named = self.program.get_term(*t).name.is_some();
                let width = span.end.offset.saturating_sub(span.start.offset);
                Some(((named, width, t.0), self.events[*at.last()?]))
            })
            .max_by_key(|(rank, _)| *rank)?
            .1;
        Some(self.point(e.term_id, e.activation, e.sequence + 1))
    }

    // ------------------------------------------------------------- the walk

    fn point(&self, term: TermId, activation: u64, bound: u64) -> Point {
        Point { term, activation, bound, known: None, path: Vec::new() }
    }

    /// Breadth first up to `limit` steps, so that what is cut is what is
    /// furthest from the question; then put back together as a tree.
    fn answer(&self, heading: Option<String>, roots: Vec<Point>, limit: usize) -> Answer {
        struct Item {
            parent: Option<usize>,
            node: Node,
        }
        let mut items: Vec<Item> = Vec::new();
        let mut seen: HashSet<(TermId, u64, u64, String)> = HashSet::new();
        // The calls already on show: their labels give the arguments, so a
        // parameter read inside one needs no step of its own.
        let mut shown_calls: HashSet<u64> = HashSet::new();
        let mut queue: VecDeque<(Option<usize>, Point)> = roots.into_iter().map(|p| (None, p)).collect();
        let mut cut = false;
        while let Some((parent, p)) = queue.pop_front() {
            let at = self.event(&p).map_or(p.activation, |e| e.sequence);
            if !seen.insert((p.term, p.activation, at, path_text(&p.path, self))) {
                continue;
            }
            if let Some(Binding::Param(_, i)) = self.bindings.get(&p.term)
                && shown_calls.contains(&p.activation)
            {
                let mut from = Vec::new();
                if let Some(arg) = self.argument(&p, *i) {
                    self.gather(arg, &mut from);
                }
                for p in from.into_iter().rev() {
                    queue.push_front((parent, p));
                }
                continue;
            }
            let Some(step) = self.step(&p, &mut shown_calls) else { continue };
            if items.len() >= limit {
                cut = true;
                break;
            }
            items.push(Item { parent, node: step.node });
            let here = items.len() - 1;
            queue.extend(step.from.into_iter().map(|p| (Some(here), p)));
        }
        let mut children: HashMap<Option<usize>, Vec<usize>> = HashMap::new();
        for (i, item) in items.iter().enumerate() {
            children.entry(item.parent).or_default().push(i);
        }
        fn build(at: Option<usize>, items: &[Item], children: &HashMap<Option<usize>, Vec<usize>>) -> Vec<Node> {
            children
                .get(&at)
                .into_iter()
                .flatten()
                .map(|&i| Node { children: build(Some(i), items, children), ..items[i].node.clone() })
                .collect()
        }
        Answer { heading, nodes: build(None, &items, &children), cut }
    }

    /// One step: how to print the value at `p`, and the values behind it.
    /// `None` for a value that explains nothing (a function).
    fn step(&self, p: &Point, shown_calls: &mut HashSet<u64>) -> Option<Step> {
        let term = self.program.get_term(p.term);
        if !p.path.is_empty() {
            // A part that could not be followed any further back.
            let name = match self.bindings.get(&p.term) {
                Some(b) => self.binding_name(*b),
                None => term.name.clone().unwrap_or_else(|| self.text_of(p.term)),
            };
            let label = format!("{}{}", clip_to(&name, 40), path_text(&p.path, self));
            let mut node = self.node_at(p.term, label, self.value_at(p).and_then(|v| self.show(&v)));
            let mut from = Vec::new();
            if self.trace.dropped() > 0 && self.bindings.contains_key(&p.term) {
                node.note = Some("from before the recorded part of the run".to_string());
            }
            if !self.bindings.contains_key(&p.term)
                && let Some(event) = self.event(p)
            {
                self.gather_op(p.term, event, &mut from);
            }
            return Some(Step { node, from });
        }
        if let Some(binding) = self.bindings.get(&p.term) {
            return self.step_binding(p, *binding);
        }
        let event = self.event(p)?;
        let name = term.name.as_deref().map(|n| base_fn_name(n).to_string());
        let shown = self.show(&event.result);
        // A named call is two facts: what was bound, and what the call did.
        if let (Some(name), Some(_)) = (&name, self.call_of(event)) {
            let step = self.step_call(p, event, shown_calls)?;
            let mut node = self.node_at(p.term, name.clone(), shown);
            node.note = Some(format!("from {}", step.node.label));
            return Some(Step { node, from: step.from });
        }
        match &term.op {
            TermOp::MakeClosure(_) | TermOp::MakeOverloadSet => None,
            TermOp::Constant(_) if name.is_none() => {
                // Its line says what it is.
                Some(Step { node: self.node_at(p.term, self.text_of(p.term), None), from: Vec::new() })
            }
            TermOp::Call | TermOp::MethodCall { .. } if self.call_of(event).is_some() => {
                self.step_call(p, event, shown_calls)
            }
            TermOp::CellRead => self.step_cell(p, event),
            TermOp::CellNew => {
                let node = self.node_at(p.term, name?, event.inputs.first().and_then(|v| self.show(v)));
                let mut from = Vec::new();
                self.gather(self.input(event, 0, Vec::new())?, &mut from);
                Some(Step { node, from })
            }
            TermOp::StateInit | TermOp::StateRead => self.step_state(p, event),
            TermOp::Phi => {
                // The binding as some branch or loop pass left it.
                match self.phi_source(event) {
                    Some(source) => self.step(&source, shown_calls),
                    None => {
                        let node = self.node_at(p.term, name?, shown);
                        Some(Step { node, from: self.inputs_at(p.term, p.activation, event.sequence, None) })
                    }
                }
            }
            _ => {
                let label = name.unwrap_or_else(|| self.text_of(p.term));
                let node = self.node_at(p.term, label, shown);
                let mut from = Vec::new();
                self.gather_op(p.term, event, &mut from);
                Some(Step { node, from })
            }
        }
    }

    /// A call of a Petal function: its arguments, and what it returned.
    fn step_call(&self, p: &Point, event: &TraceEvent, shown_calls: &mut HashSet<u64>) -> Option<Step> {
        let a = self.call_of(event)?;
        let function = &self.program.functions[a.function?.0 as usize];
        let fname = base_fn_name(function.name.as_deref().unwrap_or("fn"));
        let args: Vec<String> = function
            .params
            .iter()
            .zip(&a.args)
            .map(|(n, v)| format!("{n}: {}", self.show_short(v)))
            .collect();
        shown_calls.insert(a.id);
        let mut from = Vec::new();
        let result = self.result_of(a.id);
        match &result {
            Some(result) => self.gather(result.clone(), &mut from),
            None => from = self.inputs_at(p.term, p.activation, event.sequence, None),
        }
        let at = result.map_or(p.term, |r| self.located(r.term).unwrap_or(p.term));
        let node = self.node_at(at, format!("{fname}({})", args.join(", ")), self.show(&event.result));
        Some(Step { node, from })
    }

    /// A `var` read: the write that supplied the value.
    fn step_cell(&self, p: &Point, event: &TraceEvent) -> Option<Step> {
        let value = self.show(&event.result);
        let Some((write, source)) = self.cell_write(event) else {
            let mut node = self.node_at(p.term, self.text_of(p.term), value);
            node.note = Some("written before the trace begins".to_string());
            return Some(Step { node, from: Vec::new() });
        };
        let term = self.program.get_term(write.term_id);
        let label = term.name.clone().unwrap_or_else(|| self.text_of(p.term));
        let mut node = self.node_at(write.term_id, label, value);
        node.note = Some(
            match term.op {
                TermOp::CellNew => "its first value",
                _ => "set here",
            }
            .to_string(),
        );
        let mut from = Vec::new();
        self.gather(source, &mut from);
        Some(Step { node, from })
    }

    /// The write a `var` read got its value from, and the value written.
    fn cell_write(&self, read: &TraceEvent) -> Option<(&'a TraceEvent, Point)> {
        let Some(&Value::Cell(cell)) = read.inputs.first() else { return None };
        let write = self.trace.last_cell_write_before(self.program, cell, read.sequence)?;
        let at = match self.program.get_term(write.term_id).op {
            TermOp::CellNew => 0,
            _ => 1,
        };
        Some((write, self.input(write, at, Vec::new())?))
    }

    /// A `state` read: its last write, in this run or an earlier one.
    fn step_state(&self, p: &Point, event: &TraceEvent) -> Option<Step> {
        let term = self.program.get_term(p.term);
        let value = self.show(&event.result);
        let label = term.name.clone().unwrap_or_else(|| self.text_of(p.term));
        let Some(write) = self.state_write(event) else {
            let mut node = self.node_at(p.term, label, value);
            node.note = Some("its first value".to_string());
            let from = self.inputs_at(p.term, p.activation, event.sequence, None);
            return Some(Step { node, from });
        };
        let mut node = self.node_at(write.term_id, label, value);
        if write.activation != p.activation {
            node.note = Some("set by an earlier run".to_string());
        }
        Some(Step { node, from: self.inputs_at(write.term_id, write.activation, write.sequence, None) })
    }

    fn state_write(&self, read: &TraceEvent) -> Option<&'a TraceEvent> {
        let key = self.program.get_term(read.term_id).state_key?;
        self.program
            .terms
            .iter()
            .filter(|t| matches!(t.op, TermOp::StateWrite) && t.state_key == Some(key))
            .filter_map(|t| self.newest(t.id, None, read.sequence))
            .max_by_key(|e| e.sequence)
    }

    /// A parameter, a captured name or a loop variable.
    fn step_binding(&self, p: &Point, binding: Binding) -> Option<Step> {
        let label = self.binding_name(binding);
        let value = self.value_at(p).and_then(|v| self.show(&v));
        let mut from = Vec::new();
        match binding {
            Binding::Param(_, i) => {
                let a = self.trace.activation(p.activation)?;
                // Through a bundled package's function, the place is where the
                // program called that.
                let mut at = a.call_site.or_else(|| self.called_by(a).map(|(e, _)| e.term_id));
                let mut caller = a;
                while at.is_some_and(|t| self.in_library(t))
                    && let Some(next) = caller.parent.and_then(|id| self.trace.activation(id))
                {
                    caller = next;
                    at = next.call_site.or(at);
                }
                let mut node = self.node_at(at.unwrap_or(p.term), label, value);
                node.note = Some("passed in here".to_string());
                if let Some(arg) = self.argument(p, i) {
                    self.gather(arg, &mut from);
                }
                Some(Step { node, from })
            }
            Binding::Capture(..) => {
                let outer = self.captured(p)?;
                self.step(&outer, &mut HashSet::new())
            }
            Binding::Loop(loop_term) => {
                let mut node = self.node_at(loop_term, label, value);
                if let Some(item) = self.loop_item(p) {
                    if let Some(Key::At(i)) = item.path.first() {
                        node.note = Some(format!("{}[{i}]", clip_to(&self.text_of(item.term), 40)));
                    }
                    self.gather(item, &mut from);
                } else {
                    let source = *self.program.get_term(loop_term).inputs.first()?;
                    self.gather(self.point(source, p.activation, p.bound), &mut from);
                }
                Some(Step { node, from })
            }
        }
    }

    /// The values worth a step behind `p`, in source order: names, calls,
    /// fields, conditions. Plain arithmetic, literals, the function values of
    /// calls, and everything that only carried the part asked about are
    /// looked through.
    fn gather(&self, p: Point, out: &mut Vec<Point>) {
        let p = self.origin(p);
        if self.value_at(&p).or(p.known).is_some_and(is_function) {
            return;
        }
        // Code of a bundled package is no part of the answer: what it was
        // given is. Nor is an operation the source does not spell out, such
        // as the copies `a.b[i] = v` makes.
        let silent = self.in_library(p.term);
        if silent && self.depth.get() < MAX_DEPTH {
            self.depth.set(self.depth.get() + 1);
            match self.bindings.get(&p.term) {
                Some(Binding::Param(_, i)) => {
                    if let Some(q) = self.argument(&p, *i) {
                        self.gather(q, out);
                    }
                }
                Some(Binding::Loop(_)) => {
                    if let Some(q) = self.loop_item(&p) {
                        self.gather(q, out);
                    }
                }
                Some(Binding::Capture(..)) => {
                    if let Some(q) = self.captured(&p) {
                        self.gather(q, out);
                    }
                }
                None => {
                    if let Some(event) = self.event(&p) {
                        self.gather_op(p.term, event, out);
                    }
                }
            }
            self.depth.set(self.depth.get() - 1);
            return;
        }
        if !p.path.is_empty() || self.bindings.contains_key(&p.term) {
            if self.captured(&p).and_then(|o| self.value_at(&o)).is_some_and(is_function) {
                return;
            }
            out.push(p);
            return;
        }
        let Some(event) = self.event(&p) else { return };
        let t = self.program.get_term(p.term);
        // A block's own copy of an outer name, which no source line wrote.
        if matches!(t.op, TermOp::Copy) && self.line_of(p.term) == 0 {
            if let Some(of) = self.input(event, 0, Vec::new()) {
                self.gather(of, out);
            }
            return;
        }
        if t.name.is_some() || self.call_of(event).is_some() {
            out.push(p);
            return;
        }
        match t.op {
            TermOp::Constant(_) => {}
            _ if self.line_of(p.term) == 0 && self.depth.get() < MAX_DEPTH => {
                self.depth.set(self.depth.get() + 1);
                self.gather_op(p.term, event, out);
                self.depth.set(self.depth.get() - 1);
            }
            TermOp::CellRead
            | TermOp::StateInit
            | TermOp::StateRead
            | TermOp::GetField(_)
            | TermOp::GetFieldOpt(_)
            | TermOp::GetIndex
            | TermOp::GetIndexOpt => out.push(p),
            _ => self.gather_op(p.term, event, out),
        }
    }

    /// [`gather`](Self::gather) over what the operation itself used.
    fn gather_op(&self, term: TermId, event: &TraceEvent, out: &mut Vec<Point>) {
        let t = self.program.get_term(term);
        match &t.op {
            TermOp::GetField(_) | TermOp::GetFieldOpt(_) | TermOp::GetIndex | TermOp::GetIndexOpt => {
                let Some(key) = self.key_of(event) else {
                    out.extend(self.inputs_at(term, event.activation, event.sequence, None));
                    return;
                };
                let computed = matches!(key, Key::At(_) | Key::Entry(_));
                if let Some(base) = self.input(event, 0, vec![key]) {
                    let p = self.origin(base);
                    // A literal has no more behind it, but its line is the
                    // one to edit.
                    let literal = p.path.is_empty()
                        && !self.bindings.contains_key(&p.term)
                        && matches!(self.program.get_term(p.term).op, TermOp::Constant(_));
                    if literal && self.line_of(p.term) > 0 {
                        out.push(p);
                    } else {
                        self.gather(p, out);
                    }
                }
                // Which element was read matters as much as what it held.
                if computed && let Some(index) = self.input(event, 1, Vec::new()) {
                    self.gather(index, out);
                }
            }
            TermOp::Branch => {
                let cond = t.inputs.first().copied();
                if let Some(block) = self.branch_taken(event) {
                    self.gather(self.block_value(block, event), out);
                }
                // Which way it went is half of why, so the condition is a
                // step of its own (`hours > 40 = true`).
                if let Some(c) = cond
                    && self.newest(c, Some(event.activation), event.sequence).is_some()
                {
                    out.push(self.point(c, event.activation, event.sequence));
                }
            }
            TermOp::Match => {
                if let Some(arm) = self.arm_taken(term, event) {
                    self.gather(self.block_value(arm, event), out);
                }
                out.extend(self.inputs_at(term, event.activation, event.sequence, None));
            }
            TermOp::And | TermOp::Or | TermOp::Coalesce => {
                out.extend(self.inputs_at(term, event.activation, event.sequence, None));
                for &b in &t.child_blocks {
                    self.gather(self.block_value(b, event), out);
                }
            }
            TermOp::ForLoop | TermOp::NumericForLoop | TermOp::WhileLoop => {
                out.extend(self.inputs_at(term, event.activation, event.sequence, None));
                if let Some(b) = self.loop_body(term) {
                    self.gather(self.block_value(b, event), out);
                }
            }
            TermOp::BuiltinCall(_) | TermOp::MethodCall { .. } => {
                // One of a list: the list is beside the point.
                if self.builtin_name(term).is_some_and(|n| PICKS.contains(&n))
                    && let Some((i, at)) = self.element_like(event, event.result)
                    && let Some(p) = self.input(event, i, vec![Key::At(at)])
                {
                    self.gather(p, out);
                    return;
                }
                let before = out.len();
                for id in self.callbacks.get(&event.sequence).into_iter().flatten().take(MAX_CALLBACKS) {
                    if let Some(r) = self.result_of(*id)
                        && !matches!(self.value_at(&r), Some(Value::Bool(_)))
                    {
                        self.gather(r, out);
                    }
                }
                if out.len() == before {
                    out.extend(self.inputs_at(term, event.activation, event.sequence, None));
                }
            }
            _ => out.extend(self.inputs_at(term, event.activation, event.sequence, None)),
        }
    }

    /// The points behind `term`'s operands (or only operand `only`), valued as
    /// of `bound`.
    fn inputs_at(&self, term: TermId, activation: u64, bound: u64, only: Option<usize>) -> Vec<Point> {
        let t = self.program.get_term(term);
        let recorded = self
            .newest(term, Some(activation), bound.saturating_add(1))
            .filter(|e| e.inputs.len() == t.inputs.len());
        let mut out = Vec::new();
        for (i, &input) in t.inputs.iter().enumerate() {
            if only.is_some_and(|o| o != i) || (i == 0 && matches!(t.op, TermOp::Call)) {
                continue;
            }
            let known = recorded.map(|e| e.inputs[i]);
            self.gather(Point { known, ..self.point(input, activation, bound) }, &mut out);
        }
        out
    }

    // ------------------------------------------------- following one part

    /// Follow the part `p` names back through everything that only carried
    /// it. Stops where the part is a value of its own (an empty path) or where
    /// the trail ends.
    fn origin(&self, mut p: Point) -> Point {
        for _ in 0..MAX_CARRIES {
            if p.path.is_empty() {
                break;
            }
            match self.carried_from(&p) {
                Some(q) if self.holds_same(&p, &q) => p = q,
                _ => break,
            }
        }
        p
    }

    /// Whether `q` holds what `p` does. A step back that changes the value is
    /// a wrong turn, and a trail that ends is better than one that misleads.
    fn holds_same(&self, p: &Point, q: &Point) -> bool {
        let Some(v) = self.value_at(p) else { return true };
        match self.value_at(q) {
            Some(x) => x == v || self.same(&x, &v),
            // Nothing recorded to compare, or the whole has no such part.
            None => self.value_at(&Point { path: Vec::new(), ..q.clone() }).is_none(),
        }
    }

    /// Operand `i` of an executed instruction, and the part of it at `path`.
    fn input(&self, event: &TraceEvent, i: usize, path: Vec<Key>) -> Option<Point> {
        let t = self.program.get_term(event.term_id);
        let known = (event.inputs.len() == t.inputs.len()).then(|| event.inputs[i]);
        Some(Point { known, path, ..self.point(*t.inputs.get(i)?, event.activation, event.sequence) })
    }

    /// One step back for a part: where the record, list or call it was read
    /// from got it.
    fn carried_from(&self, p: &Point) -> Option<Point> {
        let path = p.path.clone();
        let (key, rest) = p.path.split_first()?;
        let rest = rest.to_vec();
        match self.bindings.get(&p.term) {
            Some(Binding::Param(_, i)) => return self.argument(p, *i),
            Some(Binding::Capture(..)) => return self.captured(p),
            Some(Binding::Loop(_)) => return self.loop_item(p),
            None => {}
        }
        let event = self.event(p)?;
        let t = self.program.get_term(p.term);
        let on = |q: Point| Some(Point { path: path.clone(), ..q });
        match &t.op {
            TermOp::Copy => self.input(event, 0, path),
            TermOp::Phi => match self.phi_source(event) {
                Some(q) => on(q),
                None => self.input(event, 0, path),
            },
            TermOp::Branch => on(self.block_value(self.branch_taken(event)?, event)),
            TermOp::Match => on(self.block_value(self.arm_taken(p.term, event)?, event)),
            TermOp::And | TermOp::Or | TermOp::Coalesce => {
                if event.inputs.first().is_some_and(|v| self.same(v, &event.result)) {
                    return self.input(event, 0, path);
                }
                on(self.block_value(*t.child_blocks.last()?, event))
            }
            TermOp::CellRead => on(self.cell_write(event)?.1),
            TermOp::CellNew => self.input(event, 0, path),
            TermOp::StateRead | TermOp::StateInit => match self.state_write(event) {
                Some(w) => self.input(w, 0, path),
                None => self.input(event, 0, path),
            },
            TermOp::GetField(_) | TermOp::GetFieldOpt(_) | TermOp::GetIndex | TermOp::GetIndexOpt => {
                let mut whole = vec![self.key_of(event)?];
                whole.extend(path);
                self.input(event, 0, whole)
            }
            TermOp::AllocMap { fields, .. } => {
                let at = fields.iter().position(|c| self.is_field(key, *c))?;
                self.input(event, at, rest)
            }
            TermOp::AllocMapSpread { entries } => {
                for entry in entries.iter().rev() {
                    match entry {
                        MapSpreadEntry::Named(c, i) if self.is_field(key, *c) => {
                            return self.input(event, *i, rest);
                        }
                        MapSpreadEntry::Spread(i) => {
                            let has = event.inputs.get(*i).is_none_or(|v| self.part(*v, key).is_some());
                            if has {
                                return self.input(event, *i, path);
                            }
                        }
                        _ => {}
                    }
                }
                None
            }
            TermOp::SetField(c) => match self.is_field(key, *c) {
                true => self.input(event, 1, rest),
                false => self.input(event, 0, path),
            },
            TermOp::SetIndex => {
                let written = event.inputs.get(1).map(|i| self.key(event.inputs[0], *i))?;
                match self.same_key(&written, key) {
                    true => self.input(event, 2, rest),
                    false => self.input(event, 0, path),
                }
            }
            TermOp::AllocList => match key {
                Key::At(i) => self.input(event, *i, rest),
                _ => None,
            },
            TermOp::ForLoop | TermOp::NumericForLoop => {
                let Key::At(i) = key else { return None };
                let v = self.part(event.result, key)?;
                let last = *self.program.blocks[self.loop_body(p.term)?.0 as usize].terms.last()?;
                let Value::List(list) = event.result else { return None };
                let passes: Vec<&TraceEvent> = self
                    .of_term
                    .get(&last)?
                    .iter()
                    .rev()
                    .map(|&i| self.events[i])
                    .filter(|e| e.activation == event.activation && e.sequence < event.sequence)
                    .take(self.heap.get_list(list).len())
                    .collect();
                let pass = passes
                    .iter()
                    .rev()
                    .nth(*i)
                    .filter(|e| self.same(&e.result, &v))
                    .or_else(|| passes.iter().find(|e| self.same(&e.result, &v)))?;
                Some(Point { path: rest, ..self.point(last, pass.activation, pass.sequence + 1) })
            }
            TermOp::Call | TermOp::MethodCall { .. } if self.any_call_of(event).is_some() => {
                on(self.result_of(self.any_call_of(event)?.id)?)
            }
            TermOp::BuiltinCall(_) | TermOp::MethodCall { .. } => self.through_builtin(event, &path),
            _ => None,
        }
    }

    /// Which operand, or which callback's result, of a builtin holds the part
    /// of its result at `path`. Builtins that rearrange (`filter`, `sort_by`,
    /// `append`, `concat`, `find`) hand on the values they were given, so the
    /// value itself tells.
    fn through_builtin(&self, event: &TraceEvent, path: &[Key]) -> Option<Point> {
        let (key, rest) = path.split_first()?;
        let v = self.part(event.result, key)?;
        let after = |first: Key| [&[first], rest].concat();
        let calls = self.callbacks.get(&event.sequence).map_or(&[][..], Vec::as_slice);
        let results: Vec<(Point, Value)> =
            calls.iter().filter_map(|&c| self.result_of(c)).filter_map(|r| Some((r.clone(), self.value_at(&r)?))).collect();
        if let Key::At(i) = key {
            if let Some((r, _)) = results.get(*i).filter(|(_, got)| self.same(got, &v)) {
                return Some(Point { path: rest.to_vec(), ..r.clone() });
            }
            // `flat_map`: the lists one after the other.
            let mut left = *i;
            for (r, got) in &results {
                let Value::List(list) = got else { break };
                let items = self.heap.get_list(*list);
                if let Some(x) = items.get(left) {
                    if self.same(x, &v) {
                        return Some(Point { path: after(Key::At(left)), ..r.clone() });
                    }
                    break;
                }
                left -= items.len();
            }
        }
        if let Some((r, got)) = results.last()
            && self.same_object(got, &event.result)
        {
            return Some(Point { path: path.to_vec(), ..r.clone() });
        }
        if event.inputs.len() != self.program.get_term(event.term_id).inputs.len() {
            return None;
        }
        for (i, x) in event.inputs.iter().enumerate() {
            if self.same_object(x, &event.result) {
                return self.input(event, i, path.to_vec());
            }
        }
        // Lists put one after the other: the place tells which, and where.
        if let Key::At(i) = key {
            match self.builtin_name(event.term_id) {
                Some("concat") => {
                    let (list, at) = self.place_in_joined(&event.inputs, *i)?;
                    return self.input(event, list, [at.map(Key::At).into_iter().collect(), rest.to_vec()].concat());
                }
                Some("flat") => {
                    let Some(&Value::List(id)) = event.inputs.first() else { return None };
                    let (list, at) = self.place_in_joined(self.heap.get_list(id), *i)?;
                    let into = [Some(Key::At(list)), at.map(Key::At)].into_iter().flatten().collect();
                    return self.input(event, 0, [into, rest.to_vec()].concat());
                }
                _ => {}
            }
        }
        if !matches!(event.result, Value::List(_))
            && let Some((i, at)) = self.element_like(event, event.result)
        {
            return self.input(event, i, [&[Key::At(at)], path].concat());
        }
        // The same place first: `set` and `append` leave the rest where it was.
        for (i, x) in event.inputs.iter().enumerate() {
            if self.part(*x, key).is_some_and(|x| self.same(&x, &v)) {
                return self.input(event, i, path.to_vec());
            }
        }
        for (i, x) in event.inputs.iter().enumerate() {
            if self.same(x, &v) {
                return self.input(event, i, rest.to_vec());
            }
        }
        let (i, at) = self.element_like(event, v)?;
        self.input(event, i, after(Key::At(at)))
    }

    /// Element `i` of `lists` joined together: which of them has it, and
    /// where. Something that is not a list counts as one element.
    fn place_in_joined(&self, lists: &[Value], mut i: usize) -> Option<(usize, Option<usize>)> {
        for (n, x) in lists.iter().enumerate() {
            if !self.heap.is_live(*x) {
                return None;
            }
            let (len, at) = match x {
                Value::List(id) => (self.heap.get_list(*id).len(), Some(i)),
                _ => (1, None),
            };
            if i < len {
                return Some((n, at));
            }
            i -= len;
        }
        None
    }

    /// The operand, and the place in it, of the first list element equal to
    /// `v`.
    fn element_like(&self, event: &TraceEvent, v: Value) -> Option<(usize, usize)> {
        if matches!(v, Value::Bool(_) | Value::Nil) {
            return None;
        }
        event.inputs.iter().enumerate().find_map(|(i, x)| Some((i, self.place_in(*x, v)?)))
    }

    /// Where `v` stands in the list `list`: the object itself if it is there,
    /// else the first equal value.
    fn place_in(&self, list: Value, v: Value) -> Option<usize> {
        let Value::List(id) = list else { return None };
        if !self.heap.is_live(list) {
            return None;
        }
        let items = self.heap.get_list(id);
        items
            .iter()
            .position(|x| self.same_object(x, &v))
            .or_else(|| items.iter().position(|x| self.same(x, &v)))
    }

    /// The argument parameter `i` got, in the caller, with the part of it `p`
    /// asks for.
    fn argument(&self, p: &Point, i: usize) -> Option<Point> {
        let a = self.trace.activation(p.activation)?;
        let Some(site) = a.call_site else {
            // Called by a builtin: an element of a list it was given.
            let (event, k) = self.called_by(a)?;
            let v = *a.args.get(i)?;
            let holds = |x: &Value| self.part(*x, &Key::At(k)).is_some_and(|x| self.same(&x, &v));
            let (input, at) = match event.inputs.iter().position(holds) {
                Some(input) => (input, k),
                None => self.element_like(event, v)?,
            };
            return self.input(event, input, [&[Key::At(at)], &p.path[..]].concat());
        };
        let call = self.program.get_term(site);
        let name = self.program.functions[a.function?.0 as usize].params.get(i)?;
        let at = match call.arg_names.iter().position(|n| n.and_then(|n| self.constant(n)) == Some(name)) {
            Some(at) => at,
            None if call.arg_names.get(i).is_some_and(Option::is_some) => return None,
            None => i,
        };
        // The callee is a plain call's first operand; a method's receiver is
        // its first argument.
        let callee = usize::from(matches!(call.op, TermOp::Call));
        let names_callee = !call.arg_names.is_empty() && call.arg_names.len() == call.inputs.len();
        let input = *call.inputs.get(if names_callee { at } else { at + callee })?;
        Some(Point {
            known: a.args.get(i).copied(),
            path: p.path.clone(),
            ..self.point(input, a.parent?, a.started)
        })
    }

    /// The builtin call that made the call `a`, and which of its calls it was.
    fn called_by(&self, a: &crate::trace::Activation) -> Option<(&'a TraceEvent, usize)> {
        let events = self.of_activation.get(&a.parent?)?;
        let at = events.partition_point(|&i| self.events[i].sequence < a.started);
        let event = self.events[*events.get(at)?];
        let k = self.callbacks.get(&event.sequence)?.iter().position(|id| *id == a.id)?;
        Some((event, k))
    }

    /// The outer binding a captured name stands for.
    fn captured(&self, p: &Point) -> Option<Point> {
        let Some(&Binding::Capture(f, i)) = self.bindings.get(&p.term) else { return None };
        let maker = self.program.get_term(*self.makers.get(&f)?);
        let outer = *maker.inputs.get(i)?;
        let made = self.newest(maker.id, None, p.bound);
        let (activation, bound) = match self.bindings.get(&outer) {
            // A parameter or loop variable of the function around this one.
            Some(_) => (made?.activation, p.bound),
            None => {
                let e = made
                    .and_then(|m| self.newest(outer, Some(m.activation), m.sequence))
                    .or_else(|| self.newest(outer, None, p.bound))?;
                (e.activation, e.sequence + 1)
            }
        };
        let known = made.filter(|m| m.inputs.len() == maker.inputs.len()).map(|m| m.inputs[i]).or(p.known);
        Some(Point { known, path: p.path.clone(), ..self.point(outer, activation, bound) })
    }

    /// The element a loop variable stands for, in what is looped over.
    fn loop_item(&self, p: &Point) -> Option<Point> {
        let Some(&Binding::Loop(loop_term)) = self.bindings.get(&p.term) else { return None };
        let source = *self.program.get_term(loop_term).inputs.first()?;
        let list = self.newest(source, Some(p.activation), p.bound)?;
        let at = self.place_in(list.result, p.known?)?;
        Some(Point {
            path: [&[Key::At(at)], &p.path[..]].concat(),
            ..self.point(source, p.activation, p.bound)
        })
    }

    fn loop_body(&self, term: TermId) -> Option<BlockId> {
        let t = self.program.get_term(term);
        match t.op {
            TermOp::WhileLoop => t.child_blocks.last().copied(),
            _ => t.child_blocks.first().copied(),
        }
    }

    /// The value of a block: its last term, as of `event`.
    fn block_value(&self, block: BlockId, event: &TraceEvent) -> Point {
        match self.program.blocks[block.0 as usize].terms.last() {
            Some(&last) => self.point(last, event.activation, event.sequence),
            None => self.point(event.term_id, event.activation, 0),
        }
    }

    fn branch_taken(&self, event: &TraceEvent) -> Option<BlockId> {
        let t = self.program.get_term(event.term_id);
        let cond = self.newest(*t.inputs.first()?, Some(event.activation), event.sequence)?;
        let taken = !matches!(cond.result, Value::Bool(false) | Value::Nil);
        t.child_blocks.get(usize::from(!taken)).copied()
    }

    fn arm_taken(&self, term: TermId, event: &TraceEvent) -> Option<BlockId> {
        self.program
            .match_arms
            .get(&term)?
            .iter()
            .filter_map(|arm| {
                let last = *self.program.blocks[arm.body_block.0 as usize].terms.last()?;
                let e = self.newest(last, Some(event.activation), event.sequence)?;
                Some((e.sequence, arm.body_block))
            })
            .max_by_key(|(at, _)| *at)
            .map(|(_, b)| b)
    }

    // ------------------------------------------------------ parts of values

    /// The key a field or index read used.
    fn key_of(&self, event: &TraceEvent) -> Option<Key> {
        match self.program.get_term(event.term_id).op {
            TermOp::GetField(c) | TermOp::GetFieldOpt(c) => Some(Key::Field(self.constant(c)?.to_string())),
            _ => Some(self.key(*event.inputs.first()?, *event.inputs.get(1)?)),
        }
    }

    fn key(&self, whole: Value, index: Value) -> Key {
        match (whole, index) {
            (Value::List(list), Value::Int(i)) if self.heap.is_live(whole) => {
                let from = if i < 0 { self.heap.get_list(list).len() as i64 } else { 0 };
                Key::At(usize::try_from(from + i).unwrap_or(usize::MAX))
            }
            (Value::Map(_), Value::String(s)) if self.heap.is_live(index) => {
                Key::Field(self.heap.get_string(s).to_string())
            }
            _ => Key::Entry(index),
        }
    }

    fn is_field(&self, key: &Key, name: crate::constant_table::ConstantId) -> bool {
        matches!(key, Key::Field(k) if self.constant(name) == Some(k))
    }

    fn same_key(&self, a: &Key, b: &Key) -> bool {
        match (a, b) {
            (Key::Field(a), Key::Field(b)) => a == b,
            (Key::At(a), Key::At(b)) => a == b,
            (Key::Entry(a), Key::Entry(b)) => self.same(a, b),
            _ => false,
        }
    }

    fn part(&self, whole: Value, key: &Key) -> Option<Value> {
        if !self.heap.is_live(whole) {
            return None;
        }
        let v = match (whole, key) {
            (Value::Map(id), Key::Field(k)) => *self.heap.get_map(id).get(k)?,
            (Value::List(id), Key::At(i)) => *self.heap.get_list(id).get(*i)?,
            (Value::Dict(id), Key::Entry(k)) => {
                self.heap.get_dict(id).iter().find(|(at, _)| self.same(at, k))?.1
            }
            _ => return None,
        };
        self.heap.is_live(v).then_some(v)
    }

    fn same(&self, a: &Value, b: &Value) -> bool {
        self.heap.is_live(*a) && self.heap.is_live(*b) && value::values_equal(a, b, self.heap)
    }

    /// The same record, list or map, not only an equal one.
    fn same_object(&self, a: &Value, b: &Value) -> bool {
        matches!(a, Value::List(_) | Value::Map(_) | Value::Dict(_)) && a == b && self.heap.is_live(*a)
    }

    // ------------------------------------------------------------- look-ups

    /// The newest event of `term` before `bound`, in `activation` if given.
    fn newest(&self, term: TermId, activation: Option<u64>, bound: u64) -> Option<&'a TraceEvent> {
        let of = self.of_term.get(&term)?;
        let before = of.partition_point(|&i| self.events[i].sequence < bound);
        of[..before]
            .iter()
            .rev()
            .map(|&i| self.events[i])
            // Events of a call come after the call began, so older ones can't
            // be its own.
            .take_while(|e| activation.and_then(|a| self.trace.activation(a)).is_none_or(|a| e.sequence >= a.started))
            .find(|e| activation.is_none_or(|a| e.activation == a))
    }

    fn event(&self, p: &Point) -> Option<&'a TraceEvent> {
        self.newest(p.term, Some(p.activation), p.bound)
    }

    fn value_at(&self, p: &Point) -> Option<Value> {
        let v = match self.bindings.get(&p.term) {
            Some(Binding::Param(_, i)) => {
                self.trace.activation(p.activation).and_then(|a| a.args.get(*i).copied()).or(p.known)
            }
            Some(_) => p.known,
            None => self.event(p).map(|e| e.result).or(p.known),
        }?;
        let v = p.path.iter().try_fold(v, |v, key| self.part(v, key))?;
        self.heap.is_live(v).then_some(v)
    }

    /// The call of the program's own function that `event` is the result of.
    fn call_of(&self, event: &TraceEvent) -> Option<&'a crate::trace::Activation> {
        let a = self.any_call_of(event)?;
        (!self.in_library(body_term(self.program, a.function?)?)).then_some(a)
    }

    /// [`call_of`](Self::call_of), for a bundled package's function too.
    fn any_call_of(&self, event: &TraceEvent) -> Option<&'a crate::trace::Activation> {
        if !matches!(self.program.get_term(event.term_id).op, TermOp::Call | TermOp::MethodCall { .. }) {
            return None;
        }
        let id = *self
            .calls
            .get(&(event.activation, event.term_id))?
            .iter()
            .rev()
            .find(|&&id| self.trace.activation(id).is_some_and(|a| a.started <= event.sequence))?;
        self.trace.activation(id)
    }

    /// The term whose value a finished call returned.
    fn result_of(&self, activation: u64) -> Option<Point> {
        let function = self.trace.activation(activation)?.function?;
        let Some(last) = self.of_activation.get(&activation).and_then(|of| of.last()).map(|&i| self.events[i]) else {
            // `fn(x) x`: nothing ran.
            let term = body_term(self.program, function)?;
            return Some(self.point(term, activation, self.trace.activation(activation)?.started));
        };
        if self.returned.contains(&last.term_id) {
            return Some(self.point(last.term_id, activation, last.sequence + 1));
        }
        let body = self.program.functions[function.0 as usize].body_block;
        let term = *self.program.blocks[body.0 as usize].terms.last()?;
        Some(self.point(term, activation, last.sequence + 1))
    }

    /// The write a join took its value from. The join is recorded once with
    /// the value from before the branch or loop, then again right after each
    /// write that reaches it; `None` for the former.
    fn phi_source(&self, event: &TraceEvent) -> Option<Point> {
        let before = self
            .newest(event.term_id, Some(event.activation), event.sequence)
            .map_or(0, |e| e.sequence);
        self.phi_sources
            .get(&event.term_id)?
            .iter()
            .filter_map(|src| self.newest(*src, Some(event.activation), event.sequence))
            .filter(|e| e.sequence > before)
            .max_by_key(|e| e.sequence)
            .map(|e| self.point(e.term_id, e.activation, e.sequence + 1))
    }

    fn builtin_name(&self, term: TermId) -> Option<&'a str> {
        match self.program.get_term(term).op {
            TermOp::BuiltinCall(name) | TermOp::MethodCall { name, .. } => self.constant(name),
            _ => None,
        }
    }

    fn constant(&self, id: crate::constant_table::ConstantId) -> Option<&'a str> {
        match self.program.constants.get(id) {
            crate::constant_table::ConstantValue::String(s) => Some(s),
            _ => None,
        }
    }

    fn is_function_value(&self, term: TermId) -> bool {
        self.newest(term, None, u64::MAX).is_some_and(|e| is_function(e.result))
    }

    fn binding_name(&self, binding: Binding) -> String {
        match binding {
            Binding::Param(f, i) => self.program.functions[f.0 as usize].params.get(i).cloned(),
            Binding::Capture(f, i) => self.program.functions[f.0 as usize].capture_names.get(i).cloned(),
            Binding::Loop(t) => self
                .program
                .get_term(t)
                .child_blocks
                .first()
                .and_then(|b| self.program.blocks[b.0 as usize].param_names.first().cloned()),
        }
        .unwrap_or_else(|| "value".to_string())
    }

    fn function_name_of(&self, term: TermId) -> Option<String> {
        let mut block = self.program.get_term(term).block_id;
        loop {
            if let Some(f) = self.program.functions.iter().find(|f| f.body_block == block) {
                return f.name.as_deref().map(|n| base_fn_name(n).to_string());
            }
            let parent = self.program.blocks[block.0 as usize].parent_term_id?;
            block = self.program.get_term(parent).block_id;
        }
    }

    // ----------------------------------------------------------------- text

    /// `term`, or the first of its operands that has a place in the source.
    fn located(&self, term: TermId) -> Option<TermId> {
        if self.line_of(term) > 0 {
            return Some(term);
        }
        self.program.get_term(term).inputs.iter().copied().find(|t| self.line_of(*t) > 0)
    }

    fn line_of(&self, term: TermId) -> u32 {
        self.program.source_map.get(term).map_or(0, |s| s.start.line)
    }

    fn file_of(&self, term: TermId) -> String {
        self.program
            .source_map
            .get(term)
            .and_then(|s| self.program.source_map.file_name_for_span(s))
            .map_or_else(|| self.entry.clone(), str::to_string)
    }

    /// Whether `term` is in a package bundled in the binary, whose insides are
    /// no part of an answer about the program.
    fn in_library(&self, term: TermId) -> bool {
        self.program.source_map.get(term).is_some_and(|s| {
            s.file != ENTRY_FILE
                && self.program.source_map.file(s.file).is_some_and(|f| f.origin.is_none())
        })
    }

    fn source_of(&self, term: TermId) -> Option<(&'a str, &'a crate::source_map::SourceSpan)> {
        let span = self.program.source_map.get(term)?;
        Some((
            self.program.source_map.source_for_span(span).unwrap_or(&self.program.source),
            span,
        ))
    }

    /// The expression as the source writes it.
    fn text_of(&self, term: TermId) -> String {
        self.source_of(term)
            .and_then(|(source, s)| source.get(s.start.offset as usize..s.end.offset as usize))
            .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "value".to_string())
    }

    fn node_at(&self, term: TermId, label: String, value: Option<String>) -> Node {
        let at = self.located(term).unwrap_or(term);
        let line = self.line_of(at);
        let source = self
            .source_of(at)
            .and_then(|(source, _)| source.lines().nth((line as usize).checked_sub(1)?))
            .unwrap_or_default();
        Node {
            label: clip(&label),
            value,
            note: None,
            file: self.file_of(at),
            line,
            source: clip(source.trim()),
            children: Vec::new(),
        }
    }

    /// A value in one short line: numbers and text whole, a record or list
    /// by its first parts.
    fn show(&self, v: &Value) -> Option<String> {
        if !self.heap.is_live(*v) {
            return None;
        }
        let mut out = String::new();
        let max = match v {
            Value::List(_) | Value::Map(_) => MAX_PARTS,
            _ => MAX_TEXT,
        };
        self.brief(v, max, &mut out);
        Some(clip_to(&out, max))
    }

    fn brief(&self, v: &Value, max: usize, out: &mut String) {
        if out.len() > max {
            return;
        }
        match v {
            Value::List(id) => {
                out.push('[');
                for (i, x) in self.heap.get_list(*id).iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    if out.len() > max {
                        break;
                    }
                    self.brief(x, max, out);
                }
                out.push(']');
            }
            Value::Map(id) => {
                let map = self.heap.get_map(*id);
                out.push('{');
                for i in 0..map.len() {
                    let Some((k, x)) = map.get_index(i) else { break };
                    if i > 0 {
                        out.push_str(", ");
                    }
                    if out.len() > max {
                        break;
                    }
                    out.push_str(&format!("{k}: "));
                    self.brief(x, max, out);
                }
                out.push('}');
            }
            _ => out.push_str(&value::value_to_debug_string(v, self.heap).replace('\n', "\\n")),
        }
    }

    /// An argument in a call's label, where a record or list would hide the
    /// rest.
    fn show_short(&self, v: &Value) -> String {
        match v {
            Value::Map(_) => "{…}".to_string(),
            Value::List(id) if self.heap.is_live(*v) && !self.heap.get_list(*id).is_empty() => "[…]".to_string(),
            v if is_function(*v) => "fn".to_string(),
            _ => self.show(v).map_or_else(|| "?".to_string(), |s| clip_to(&s, 28)),
        }
    }
}

/// Parameters, captures and loop variables: registers of a block that no
/// instruction in it fills.
fn bindings(program: &Program) -> HashMap<TermId, Binding> {
    let mut bodies: HashMap<BlockId, FunctionId> = HashMap::new();
    for f in &program.functions {
        bodies.insert(f.body_block, f.id);
    }
    let mut loops: HashMap<BlockId, TermId> = HashMap::new();
    for t in &program.terms {
        if matches!(t.op, TermOp::ForLoop | TermOp::NumericForLoop)
            && let Some(&b) = t.child_blocks.first()
        {
            loops.insert(b, t.id);
        }
    }
    let executed: HashSet<TermId> = program.blocks.iter().flat_map(|b| b.terms.iter().copied()).collect();
    let mut out = HashMap::new();
    for t in &program.terms {
        if executed.contains(&t.id) || !t.inputs.is_empty() {
            continue;
        }
        if let Some(f) = bodies.get(&t.block_id) {
            let f = &program.functions[f.0 as usize];
            if let Some(i) = f.capture_registers.iter().position(|r| *r == t.register) {
                out.insert(t.id, Binding::Capture(f.id, i));
            } else if (t.register.0 as usize) < f.params.len() {
                out.insert(t.id, Binding::Param(f.id, t.register.0 as usize));
            }
        } else if let Some(l) = loops.get(&t.block_id) {
            out.insert(t.id, Binding::Loop(*l));
        }
    }
    out
}

/// The last term of a function's body, which places the function in a file.
fn body_term(program: &Program, f: FunctionId) -> Option<TermId> {
    let body = program.functions[f.0 as usize].body_block;
    program.blocks[body.0 as usize].terms.last().copied()
}

fn path_text(path: &[Key], why: &Why) -> String {
    path.iter()
        .map(|key| match key {
            Key::Field(k) => format!(".{k}"),
            Key::At(i) => format!("[{i}]"),
            Key::Entry(v) => format!("[{}]", why.show_short(v)),
        })
        .collect()
}

fn is_function(v: Value) -> bool {
    matches!(v, Value::Closure(_) | Value::NativeFunction(_) | Value::OverloadSet(_))
}

fn clip(s: &str) -> String {
    clip_to(s, MAX_TEXT)
}

fn clip_to(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    s.chars().take(max - 1).chain(['…']).collect()
}

// ------------------------------------------------------- the run to explain

/// How many steps stand under an error or a failed test.
pub const FAILURE_STEPS: usize = 6;
/// A run that took longer than this is not run again for the trace's sake.
pub const RERUN_LIMIT: Duration = Duration::from_secs(3);
/// Enough for several seconds of a run; see [`crate::trace::DEFAULT_CAPACITY`].
pub const WHY_EVENTS: usize = 1_000_000;

/// Trace `env`'s next run so that every recorded value can be shown: nothing
/// collected, and nothing updated in place, which would show a list as it was
/// later and not as it was used.
pub fn trace_for_why(env: &mut Env) {
    let policy = RunPolicy::EXPLAIN;
    env.set_policy(policy.with_opts(OptFlags {
        in_place_mutation: false,
        in_place_straight_line: false,
        in_place_cells: false,
        ..policy.opts
    }));
    env.trace_mut().set_capacity(WHY_EVENTS);
    env.trace_mut().pin();
    env.trace_mut().enable();
}

/// Whether running the program twice does no more than running it once: it
/// names no builtin whose effect leaves the program (a file written, a
/// request sent).
pub fn repeatable(env: &Env, pid: ProgramId) -> bool {
    let Some(program) = env.get_program(pid) else { return false };
    let string = |id| match program.constants.get(id) {
        crate::constant_table::ConstantValue::String(s) => Some(s.as_str()),
        _ => None,
    };
    // A name that only looks like such a builtin costs a trace, not a wrong
    // second run, so any mention counts.
    let escapes = |name: &str| env.native_effects_of_name(name).is_some_and(|e| e.effect && !e.contained);
    !program.terms.iter().any(|t| {
        let called = match &t.op {
            TermOp::BuiltinCall(c) => string(*c),
            TermOp::MethodCall { name, .. } => string(*name),
            _ => None,
        };
        called.is_some_and(escapes)
            || t.inputs
                .iter()
                .filter_map(|i| program.get_term(*i).name.as_deref())
                .any(|n| escapes(base_fn_name(n)))
    })
}

// --------------------------------------------------------------- rendering

impl Answer {
    /// The answer as indented lines, each with its place in the source, every
    /// line starting with `pad`.
    pub fn render(&self, pad: &str) -> String {
        let mut rows: Vec<(String, String)> = Vec::new();
        if let Some(h) = &self.heading {
            rows.push((h.clone(), String::new()));
        }
        fn walk(nodes: &[Node], depth: usize, rows: &mut Vec<(String, String)>) {
            for n in nodes {
                let mut left = format!("{}{}", "  ".repeat(depth), n.label);
                if let Some(v) = &n.value {
                    left.push_str(&format!(" = {v}"));
                }
                if let Some(note) = &n.note {
                    left.push_str(&format!("  ({note})"));
                }
                let right = match n.line {
                    0 => String::new(),
                    line => format!("{}:{line}  {}", n.file, n.source),
                };
                rows.push((left, right));
                walk(&n.children, depth + 1, rows);
            }
        }
        walk(&self.nodes, 0, &mut rows);
        let width = rows
            .iter()
            .filter(|(_, r)| !r.is_empty())
            .map(|(l, _)| l.chars().count())
            .filter(|w| *w <= 56)
            .max()
            .unwrap_or(0);
        rows.iter()
            .map(|(l, r)| match r.is_empty() {
                true => format!("{pad}{l}\n"),
                false => format!("{pad}{l:<width$}   {r}\n"),
            })
            .collect()
    }

    pub fn to_json(&self) -> serde_json::Value {
        fn node(n: &Node) -> serde_json::Value {
            serde_json::json!({
                "label": n.label, "value": n.value, "note": n.note, "file": n.file,
                "line": n.line, "source": n.source,
                "from": n.children.iter().map(node).collect::<Vec<_>>(),
            })
        }
        serde_json::json!({
            "heading": self.heading,
            "steps": self.nodes.iter().map(node).collect::<Vec<_>>(),
            "cut": self.cut,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_fn::NativeEffects;

    /// A second run for the trace's sake must not send or write anything
    /// twice, however the program gets at the builtin that would.
    #[test]
    fn a_program_that_names_an_outside_effect_is_not_repeatable() {
        let repeatable = |code: &str| {
            let mut env = Env::new();
            env.register_native("send", |_| Ok(1), NativeEffects::EFFECT);
            let pid = env.load_program(code).unwrap_or_else(|e| panic!("{code}: {e}"));
            super::repeatable(&env, pid)
        };
        assert!(repeatable("print(1)\nlet r = random()\n"));
        assert!(!repeatable("native fn send(x)\nfn f() send(1) end\n"));
        assert!(!repeatable("native fn post(x) = \"send\"\nfn f() post(1) end\n"));
        assert!(!repeatable("native fn post(x) = \"send\"\nlet g = post\nmap([1], g)\n"));
    }
}

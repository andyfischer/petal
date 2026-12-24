//! `petal affects`: which lines a change to a binding can reach.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::PathBuf;

use crate::cli::{SourceInput, die, print_json};
use crate::program::{Program, TermId, TermOp, base_fn_name};
use crate::source_map::ENTRY_FILE;

use super::compile_source;
use super::why::entry_name;

/// How many lines the text answer lists before it only counts.
const MAX_LINES: usize = 60;

/// `petal affects <name> <file>`. Nothing is run: the answer is every line
/// that could change, which may be more than one run would show.
pub(in crate::cli) fn handle_affects(
    json: bool,
    query: &str,
    all: bool,
    source: &str,
    input: &SourceInput,
    include_dirs: &[PathBuf],
) {
    let program = compile_source(source, input, include_dirs);
    let entry = entry_name(input);
    let roots = find(&program, query, &entry);
    if roots.is_empty() {
        let mut message = format!("No binding or function named '{query}'.");
        let near: Vec<String> = program
            .named_terms()
            .into_iter()
            .filter(|n| !n.starts_with("__") && n.to_lowercase().contains(&query.to_lowercase()))
            .take(6)
            .collect();
        if !near.is_empty() {
            message.push_str(&format!(" Names like it: {}.", near.join(", ")));
        }
        message.push_str(" Give a name, `fn.name`, or `file.ptl:LINE`.");
        die(json, &message, "affects");
    }
    let reached = reach(&program, &roots);

    // By file and line, in source order.
    let mut lines: BTreeMap<(String, u32), Vec<String>> = BTreeMap::new();
    let mut prints = HashSet::new();
    let mut functions = HashSet::new();
    for &t in &reached {
        let Some((file, line)) = place(&program, t, &entry) else { continue };
        let term = program.get_term(t);
        let names = lines.entry((file.clone(), line)).or_default();
        if matches!(term.op, TermOp::MakeClosure(_)) {
            functions.insert(term.name.clone());
        }
        if let Some(n) = term.name.as_deref().map(base_fn_name)
            && !names.iter().any(|x| x == n)
        {
            names.push(n.to_string());
        }
        if let TermOp::BuiltinCall(c) = term.op
            && matches!(program.constants.get(c), crate::constant_table::ConstantValue::String(s) if s == "print")
        {
            prints.insert((file, line));
        }
    }
    for r in &roots {
        if let Some(at) = place(&program, *r, &entry) {
            lines.remove(&at);
        }
    }
    if json {
        let rows: Vec<_> = lines
            .iter()
            .map(|((file, line), names)| {
                serde_json::json!({"file": file, "line": line, "names": names,
                    "source": source_line(&program, file, *line, &entry)})
            })
            .collect();
        print_json(&serde_json::json!({"query": query, "lines": rows}));
        return;
    }
    let at = place(&program, roots[0], &entry).map(|(f, l)| format!(" ({f}:{l})")).unwrap_or_default();
    if lines.is_empty() {
        println!("Nothing else depends on {query}{at}.");
        return;
    }
    println!(
        "Changing {query}{at} can change {} line{} ({} print{}):",
        lines.len(),
        if lines.len() == 1 { "" } else { "s" },
        prints.len(),
        if prints.len() == 1 { "" } else { "s" },
    );
    let shown = if all { lines.len() } else { MAX_LINES };
    let width = lines.keys().take(shown).map(|(f, l)| f.len() + 1 + l.to_string().len()).max().unwrap_or(0);
    for (file, line) in lines.keys().take(shown) {
        let place = format!("{file}:{line}");
        println!("  {place:<width$}  {}", source_line(&program, file, *line, &entry));
    }
    if lines.len() > shown {
        println!("  … {} more; `--all` lists them", lines.len() - shown);
    }
}

/// The terms `query` names: a binding, `fn.name`, or everything on a line.
fn find(program: &Program, query: &str, entry: &str) -> Vec<TermId> {
    if let Some((file, line)) = query.rsplit_once(':')
        && let Ok(line) = line.parse::<u32>()
    {
        return program
            .terms
            .iter()
            .map(|t| t.id)
            .filter(|t| place(program, *t, entry).is_some_and(|(f, l)| l == line && f == file))
            .collect();
    }
    let (function, name) = match query.rsplit_once('.') {
        Some((f, n)) => (Some(f), n),
        None => (None, query),
    };
    let named: Vec<TermId> = program
        .terms
        .iter()
        .filter(|t| t.name.as_deref().map(base_fn_name) == Some(name))
        .map(|t| t.id)
        .filter(|t| place(program, *t, entry).is_some())
        .filter(|t| function.is_none_or(|f| owner(program, *t).as_deref() == Some(f)))
        .collect();
    // A name on its own is the top-level one when there is one.
    let top: Vec<TermId> = named.iter().copied().filter(|t| owner(program, *t).is_none()).collect();
    if function.is_none() && !top.is_empty() { top } else { named }
}

/// Everything downstream of `roots`. [`Program::trace_dependents`] follows
/// values; this also follows an argument into the function it is passed to.
fn reach(program: &Program, roots: &[TermId]) -> HashSet<TermId> {
    let mut seen: HashSet<TermId> = HashSet::new();
    let mut queue: VecDeque<TermId> = roots.iter().copied().collect();
    let mut walked: HashSet<TermId> = HashSet::new();
    while let Some(root) = queue.pop_front() {
        if !walked.insert(root) {
            continue;
        }
        let mut found = program.trace_dependents(root).dependents;
        found.push(root);
        for t in found {
            let term = program.get_term(t);
            let fresh = seen.insert(t) || t == root;
            if !fresh {
                continue;
            }
            // Callers of the function whose body this is see a new result.
            if let Some(f) = owner_function(program, t)
                && let Some(maker) = program.terms.iter().find(|m| matches!(m.op, TermOp::MakeClosure(g) if g == f))
                && !walked.contains(&maker.id)
                && returns(program, f, t)
            {
                queue.push_back(maker.id);
            }
            if matches!(term.op, TermOp::Call) {
                continue;
            }
        }
        // Arguments: the parameter that receives a reached value.
        let calls: Vec<(TermId, usize)> = program
            .terms
            .iter()
            .filter(|t| matches!(t.op, TermOp::Call) && t.arg_names.is_empty())
            .flat_map(|t| t.inputs.iter().enumerate().skip(1).map(move |(i, a)| (t, i, *a)))
            .filter(|(_, _, a)| seen.contains(a))
            .map(|(t, i, _)| (t.id, i - 1))
            .collect();
        for (call, arg) in calls {
            if let Some(p) = callee_param(program, call, arg)
                && !walked.contains(&p)
            {
                queue.push_back(p);
            }
        }
    }
    for r in roots {
        seen.remove(r);
    }
    seen
}

/// Whether `t` can be (part of) what `f` returns. A value that only feeds a
/// `print` inside the function does not change its callers.
fn returns(program: &Program, f: crate::program::FunctionId, t: TermId) -> bool {
    let body = program.functions[f.0 as usize].body_block;
    program.blocks[body.0 as usize].terms.last() == Some(&t)
        || program.terms.iter().any(|r| matches!(r.op, TermOp::Return) && r.inputs.first() == Some(&t))
}

/// The parameter of the function `call` names that takes argument `arg`.
fn callee_param(program: &Program, call: TermId, arg: usize) -> Option<TermId> {
    let mut callee = *program.get_term(call).inputs.first()?;
    for _ in 0..8 {
        let t = program.get_term(callee);
        match t.op {
            TermOp::MakeClosure(f) => {
                let f = &program.functions[f.0 as usize];
                if arg >= f.params.len() {
                    return None;
                }
                return program
                    .terms
                    .iter()
                    .find(|p| {
                        p.block_id == f.body_block
                            && p.register.0 as usize == arg
                            && p.inputs.is_empty()
                            && p.name.as_deref() == Some(f.params[arg].as_str())
                    })
                    .map(|p| p.id);
            }
            TermOp::Copy if !t.inputs.is_empty() => callee = t.inputs[0],
            // A name captured by the function around the call.
            _ => {
                let f = owner_function(program, callee)?;
                let f = &program.functions[f.0 as usize];
                let slot = f.capture_registers.iter().position(|r| *r == t.register)?;
                let maker = program.terms.iter().find(|m| matches!(m.op, TermOp::MakeClosure(g) if g == f.id))?;
                callee = *maker.inputs.get(slot)?;
            }
        }
    }
    None
}

fn owner_function(program: &Program, t: TermId) -> Option<crate::program::FunctionId> {
    let mut block = program.get_term(t).block_id;
    loop {
        if let Some(f) = program.functions.iter().find(|f| f.body_block == block) {
            return Some(f.id);
        }
        block = program.get_term(program.blocks[block.0 as usize].parent_term_id?).block_id;
    }
}

fn owner(program: &Program, t: TermId) -> Option<String> {
    let f = owner_function(program, t)?;
    program.functions[f.0 as usize].name.as_deref().map(|n| base_fn_name(n).to_string())
}

/// File and line, for a term the program (not a bundled package) writes.
fn place(program: &Program, t: TermId, entry: &str) -> Option<(String, u32)> {
    let span = program.source_map.get(t).filter(|s| s.start.line > 0)?;
    if span.file != ENTRY_FILE && program.source_map.file(span.file).is_some_and(|f| f.origin.is_none()) {
        return None;
    }
    let file = program.source_map.file_name_for_span(span).unwrap_or(entry).to_string();
    Some((file, span.start.line))
}

fn source_line(program: &Program, file: &str, line: u32, entry: &str) -> String {
    let source = program
        .terms
        .iter()
        .filter_map(|t| program.source_map.get(t.id))
        .find(|s| s.start.line == line && program.source_map.file_name_for_span(s).unwrap_or(entry) == file)
        .and_then(|s| program.source_map.source_for_span(s))
        .unwrap_or(&program.source);
    source.lines().nth(line as usize - 1).unwrap_or_default().trim().to_string()
}

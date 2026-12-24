//! `petal graph`: one dataflow query over the term graph.

use std::path::PathBuf;

use crate::cli::{GraphQuery, SourceInput, print_json};
use crate::dot_graph::{program_to_dot, terms_to_dot};
use crate::program::{Program, Term, TermId, base_fn_name};
use crate::program_analysis::EdgeKind;

use super::{compile_source, load_or_die, make_env, resolve_term};

/// `petal graph` — one dataflow query, one result shape.
///
/// JSON: `{direction, targets, target_terms, terms, edges, frontier, complete,
/// minimal}`.
/// `complete`/`minimal` are false exactly when the walk met a cell: backward
/// it stopped there (the answer may be missing a writer's chain), forward it
/// crossed a may-edge (the answer over-approximates).
pub(in crate::cli) fn handle_graph(
    json: bool,
    dot: bool,
    term_queries: &[String],
    query: GraphQuery,
    source: &str,
    source_input: &SourceInput,
    include_dirs: &[PathBuf],
) {
    use crate::program_analysis::CellFrontier;

    let mut env = make_env(include_dirs);
    // Compiled, never run.
    env.set_check_only(true);
    let pid = load_or_die(&mut env, json, false, source, source_input);
    let program = env.get_program(pid).expect("just loaded");
    let target_ids = resolve_terms(json, program, term_queries);

    let (term_ids, edges, frontier): (
        Vec<TermId>,
        Vec<(TermId, TermId, EdgeKind)>,
        Vec<CellFrontier>,
    ) = match query {
        GraphQuery::Provenance => {
            let prov = program.trace_provenance(target_ids[0]);
            // Every edge a backward walk emits is a value edge by
            // construction — identity edges are exactly the ones it
            // refuses to cross.
            let edges = prov
                .edges
                .iter()
                .map(|&(a, b)| (a, b, EdgeKind::Dataflow))
                .collect();
            (prov.ancestors, edges, prov.frontier)
        }
        GraphQuery::Dependents => {
            // Several roots: the union of their forward walks, in first-seen
            // order, each term and edge once.
            let mut terms = Vec::new();
            let mut edges = Vec::new();
            let mut frontier: Vec<CellFrontier> = Vec::new();
            let mut seen_terms = std::collections::HashSet::new();
            let mut seen_edges = std::collections::HashSet::new();
            for &root in &target_ids {
                let deps = program.trace_dependents(root);
                for t in deps.dependents {
                    if seen_terms.insert(t) {
                        terms.push(t);
                    }
                }
                for e in deps.edges {
                    if seen_edges.insert(e) {
                        edges.push(e);
                    }
                }
                frontier.extend(deps.frontier);
            }
            (terms, edges, frontier)
        }
        GraphQuery::Slice => {
            // Conservative, not minimal: a slice that is too small silently
            // computes a *different value*, while one that is too big only
            // loses precision. The incompleteness is reported in-band
            // rather than through the exit code — the type-level gate is
            // `SliceResult`, not the process status.
            let (ids, frontier) = program.slice(&target_ids).conservative();
            let edges = program.induced_edges(&program.cell_index(), &ids);
            (ids, edges, frontier)
        }
    };
    // A cell reached along two paths is still one frontier entry.
    let mut frontier = frontier;
    let mut seen_reads = std::collections::HashSet::new();
    frontier.retain(|f| seen_reads.insert((f.read_term, f.cell_decl)));
    let complete = frontier.is_empty();

    if dot {
        // The targets are drawn whatever the walk lists as their relatives.
        let mut keep: std::collections::HashSet<TermId> = term_ids.iter().copied().collect();
        keep.extend(&target_ids);
        println!("{}", terms_to_dot(program, &|t| keep.contains(&t.id)));
        return;
    }
    if json {
        let terms_json: Vec<_> = term_ids
            .iter()
            .map(|&id| term_to_json(program.get_term(id)))
            .collect();
        let target_terms: Vec<_> = target_ids
            .iter()
            .map(|&id| term_to_json(program.get_term(id)))
            .collect();
        let output = serde_json::json!({
            "direction": if query == GraphQuery::Dependents { "forward" } else { "back" },
            "targets": target_ids.iter().map(|id| id.0).collect::<Vec<_>>(),
            "target_terms": target_terms,
            "terms": terms_json,
            "edges": edges_to_json(&edges),
            "frontier": frontier_to_json(program, &frontier),
            "complete": complete,
            "minimal": complete,
        });
        print_json(&output);
        return;
    }

    let describe = |id: TermId| {
        format!(
            "t{} ({})",
            id.0,
            program
                .get_term(id)
                .name
                .as_deref()
                .map(base_fn_name)
                .unwrap_or("unnamed")
        )
    };
    let targets_list = target_ids
        .iter()
        .map(|&id| describe(id))
        .collect::<Vec<_>>()
        .join(", ");
    match query {
        GraphQuery::Provenance => {
            let root_term = program.get_term(target_ids[0]);
            println!("Provenance of {}:", targets_list);
            println!("  op: {:?}", root_term.op);
            println!(
                "  inputs: {:?}",
                root_term.inputs.iter().map(|i| i.0).collect::<Vec<_>>()
            );
            println!();
            println!("Ancestors ({}):", term_ids.len());
        }
        GraphQuery::Dependents => {
            println!("Dependents of {}:", targets_list);
            if let [only] = target_ids.as_slice() {
                println!("  op: {:?}", program.get_term(*only).op);
            }
            println!();
            println!("Downstream ({}):", term_ids.len());
        }
        GraphQuery::Slice => {
            println!(
                "Slice for targets: {}",
                target_ids
                    .iter()
                    .map(|id| format!("t{}", id.0))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            println!();
            println!("Terms ({}):", term_ids.len());
        }
    }
    print_term_rows(program, &term_ids);
    println!();
    println!("Edges ({}):", edges.len());
    print_edges(program, &edges);

    if frontier.is_empty() {
        return;
    }
    println!();
    match query {
        GraphQuery::Slice => {
            println!(
                "Not minimal — {} cell read{} crossed:",
                frontier.len(),
                if frontier.len() == 1 { "" } else { "s" }
            );
            print_frontier(program, &frontier);
            println!(
                "  Every possible write is included, so the slice is sufficient in\n  \
                 terms — but not faithful in order: it does not carry the control\n  \
                 flow that selected among those writes."
            );
        }
        GraphQuery::Dependents => {
            print_frontier(program, &frontier);
            println!(
                "  Reached through a cell may-edge: any of these writes may supply\n  \
                 the read, so the downstream set over-approximates."
            );
        }
        GraphQuery::Provenance => print_frontier(program, &frontier),
    }
}

/// `petal graph --dot` with no `--term`: the whole dataflow graph.
pub(in crate::cli) fn handle_graph_dot(
    all: bool,
    source: &str,
    source_input: &SourceInput,
    include_dirs: &[PathBuf],
) {
    let program = compile_source(source, source_input, include_dirs);
    println!("{}", program_to_dot(&program, !all));
}

/// Edge rows for the text form. A may-edge is a possibility, not a fact, so it
/// is drawn `~>` and labelled rather than printed like a value edge.
fn print_edges(program: &Program, edges: &[(TermId, TermId, EdgeKind)]) {
    let mut index = None;
    for (from, to, kind) in edges {
        match kind {
            EdgeKind::Dataflow => println!("  t{} -> t{}", from.0, to.0),
            EdgeKind::CellMay => {
                let index = index.get_or_insert_with(|| program.cell_index());
                let var = cell_var_for_edge(index, *from, *to)
                    .map(|v| format!(" (cell '{}', may)", v))
                    .unwrap_or_else(|| " (cell, may)".to_string());
                println!("  t{} ~> t{}{}", from.0, to.0, var);
            }
            // Method dispatch finds the function by name at runtime, so this
            // is a possibility, not an operand.
            EdgeKind::DispatchMay => println!("  t{} ~> t{} (dispatch, may)", from.0, to.0),
        }
    }
}

/// Render the cell frontier a backward walk stopped at. This command never
/// runs the program, so the answer always degrades to the *static* one —
/// "not traced, and here is the complete set of possible writers" — never to
/// silence.
fn print_frontier(program: &Program, frontier: &[crate::program_analysis::CellFrontier]) {
    println!("Frontier ({}):", frontier.len());
    for f in frontier {
        println!("  t{}: {} (not traced)", f.read_term.0, f.describe());
        if f.writes.is_empty() {
            println!("    no write sites");
        }
        for &w in &f.writes {
            println!("    possible write: {}", term_site(program, w));
        }
        if f.host_writable {
            println!("    also writable by the host through set_state");
        }
    }
}

fn term_site(program: &Program, id: TermId) -> String {
    match program.source_map.get(id) {
        Some(s) if s.start.line > 0 => format!(
            "t{} [line {}, column {}]",
            id.0, s.start.line, s.start.column
        ),
        _ => format!("t{} [no location]", id.0),
    }
}

fn frontier_to_json(
    program: &Program,
    frontier: &[crate::program_analysis::CellFrontier],
) -> Vec<serde_json::Value> {
    frontier
        .iter()
        .map(|f| {
            serde_json::json!({
                "read_term": f.read_term.0,
                "var": f.var_name,
                "decl_term": f.cell_decl.map(|t| t.0),
                "captured": f.captured,
                "host_writable": f.host_writable,
                // Compile-time only: this path never runs the program, so the
                // dynamic writer is unavailable by construction, not missing.
                "resolution": "not_traced",
                "writes": f.writes.iter().map(|&w| {
                    let span = program.source_map.get(w).filter(|s| s.start.line > 0);
                    serde_json::json!({
                        "term_id": w.0,
                        "line": span.map(|s| s.start.line),
                        "column": span.map(|s| s.start.column),
                    })
                }).collect::<Vec<_>>(),
                "summary": f.describe(),
            })
        })
        .collect()
}

/// The var name behind a `CellMay` edge, for display.
fn cell_var_for_edge(
    index: &crate::program_analysis::CellIndex,
    from: TermId,
    to: TermId,
) -> Option<String> {
    for cand in [from, to] {
        if let Some(d) = index.decl_for_site(cand)
            && let Some(n) = index.var_name(d)
        {
            return Some(n.to_string());
        }
    }
    None
}

/// Resolve `--term` name/id queries to term ids, exiting with a
/// `term_not_found` hint on the first query that does not resolve.
fn resolve_terms(json: bool, program: &Program, queries: &[String]) -> Vec<TermId> {
    queries.iter().map(|q| resolve_term(json, program, q)).collect()
}

/// Render dataflow graph edges to the `[{ "from", "to", "kind" }]` JSON shape
/// shared by the provenance and dependents outputs. Backward-walk edges are
/// uniformly `"dataflow"` — the walk refuses to cross anything else — so only
/// the forward walk ever emits `"may"`.
fn edges_to_json(edges: &[(TermId, TermId, EdgeKind)]) -> Vec<serde_json::Value> {
    edges
        .iter()
        .map(|(from, to, kind)| {
            serde_json::json!({ "from": from.0, "to": to.0, "kind": kind.as_str() })
        })
        .collect()
}

/// Print the `  t{id}: {op} {name}` rows shared by the provenance, dependents,
/// and slice text outputs.
fn print_term_rows(program: &Program, ids: &[TermId]) {
    for &id in ids {
        let t = program.get_term(id);
        println!(
            "  t{}: {:?} {}",
            t.id.0,
            t.op,
            t.name.as_deref().map(base_fn_name).unwrap_or("")
        );
    }
}

fn term_to_json(term: &Term) -> serde_json::Value {
    // Simplified term representation for provenance output
    let op = serde_json::to_value(&term.op).unwrap_or(serde_json::Value::Null);
    serde_json::json!({
        "id": term.id.0,
        "op": op,
        "name": term.name.as_deref().map(base_fn_name),
        "inputs": term.inputs.iter().map(|i| i.0).collect::<Vec<_>>(),
    })
}

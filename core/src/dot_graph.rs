//! DOT-format graph rendering of a program's dataflow IR.

use std::fmt::Write;

use crate::ir_display::is_phantom;
use crate::program::{Program, Term, TermOp, base_fn_name};

/// Generate a DOT-format graph representation of the program's dataflow.
pub fn program_to_dot(program: &Program, hide_phantoms: bool) -> String {
    terms_to_dot(program, &|term| !(hide_phantoms && is_phantom(program, term)))
}

/// The same graph, of the terms `shown` takes and the edges between them.
pub fn terms_to_dot(program: &Program, shown: &dyn Fn(&Term) -> bool) -> String {
    let dispatch = program.dispatch_targets();
    let mut dot = String::new();
    writeln!(dot, "digraph dataflow {{").unwrap();
    writeln!(dot, "  rankdir=TB;").unwrap();
    writeln!(
        dot,
        "  node [shape=box, fontname=\"monospace\", fontsize=10];"
    )
    .unwrap();
    writeln!(dot, "  edge [fontname=\"monospace\", fontsize=8];").unwrap();

    for term in &program.terms {
        if !shown(term) {
            continue;
        }
        let label = if let Some(ref name) = term.name {
            // `base_fn_name`: an overload variant's term is named `box#1`
            // internally, and the graph labels terms as the source names them.
            format!("t{}: {} ({:?})", term.id.0, base_fn_name(name), term.op)
        } else {
            format!("t{}: {:?}", term.id.0, term.op)
        };
        // Escape quotes in label
        let label = label.replace('"', "\\\"");

        // Color by operation type
        let color = match &term.op {
            TermOp::Constant(_) => "lightblue",
            TermOp::StateInit | TermOp::StateRead | TermOp::StateWrite => "lightyellow",
            TermOp::Call | TermOp::MethodCall { .. } => "lightgreen",
            TermOp::Branch | TermOp::Match => "lightsalmon",
            TermOp::ForLoop | TermOp::NumericForLoop | TermOp::WhileLoop => "plum",
            TermOp::MakeClosure(_) => "lightcoral",
            // Cells are the non-dataflow edges — colored apart so a `var`'s
            // reads and writes stand out in a graph that is otherwise pure.
            TermOp::CellNew | TermOp::CellRead | TermOp::CellWrite => "lightyellow",
            _ => "white",
        };

        writeln!(
            dot,
            "  t{} [label=\"{}\", style=filled, fillcolor={}];",
            term.id.0, label, color
        )
        .unwrap();

        // Dataflow edges (input -> term). Skip edges referencing a
        // hidden term so the rendered graph matches the visible nodes.
        let arg_offset = term.op.arg_offset().unwrap_or(0);
        for (i, input_id) in term.inputs.iter().enumerate() {
            if !shown(program.get_term(*input_id)) {
                continue;
            }
            // A named argument's edge carries the parameter it binds.
            match i
                .checked_sub(arg_offset)
                .and_then(|a| term.arg_names.get(a))
                .and_then(|n| n.as_ref())
                .and_then(|c| program.get_string_constant(*c))
            {
                Some(name) => writeln!(
                    dot,
                    "  t{} -> t{} [label=\"{}:\"];",
                    input_id.0, term.id.0, name
                )
                .unwrap(),
                None => writeln!(dot, "  t{} -> t{};", input_id.0, term.id.0).unwrap(),
            }
        }

        // Method-dispatch edges (function -> call site). Not an operand — a
        // `MethodCall` finds its function by name at runtime — so it is drawn
        // as a labelled may-edge rather than a plain value edge. Without it
        // the graph has no path from `fn Point.dist2` to `p.dist2()` at all.
        if let TermOp::MethodCall { name, .. } = term.op
            && let Some(targets) = dispatch.get(&name)
        {
            for &func in targets {
                if !shown(program.get_term(func)) {
                    continue;
                }
                writeln!(
                    dot,
                    "  t{} -> t{} [style=dashed, color=darkgreen, label=\"dispatch\"];",
                    func.0, term.id.0
                )
                .unwrap();
            }
        }

        // Control flow edges (term -> child blocks, dashed)
        for child_block in &term.child_blocks {
            let block = program.get_block(*child_block);
            if let Some(&entry) = block.terms.first()
                && shown(program.get_term(entry))
            {
                writeln!(
                    dot,
                    "  t{} -> t{} [style=dashed, color=gray];",
                    term.id.0, entry.0
                )
                .unwrap();
            }
        }
    }

    writeln!(dot, "}}").unwrap();
    dot
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtins::register_builtins;
    use crate::compiler::Compiler;
    use crate::native_fn::NativeFnTable;
    use crate::program::ProgramId;
    use crate::source_map::ENTRY_FILE;

    fn compile(source: &str) -> Program {
        let (_, stmts) = crate::cst::parse_source(source, ENTRY_FILE).expect("parse");
        let mut natives = NativeFnTable::new();
        register_builtins(&mut natives);
        Compiler::new().compile(&stmts, source.to_string(), ProgramId(0), &natives)
    }

    #[test]
    fn wraps_output_in_digraph_block() {
        let dot = program_to_dot(&compile("let x = 1"), true);
        assert!(dot.starts_with("digraph dataflow {"));
        assert!(dot.trim_end().ends_with('}'));
    }

    #[test]
    fn emits_term_nodes_and_dataflow_edges() {
        let dot = program_to_dot(&compile("let a = 1\nlet b = a + 1"), true);
        assert!(dot.contains("(Add)"), "expected an Add term node:\n{dot}");
        // At least one dataflow edge "tN -> tM;" (not a dashed control edge).
        assert!(
            dot.lines()
                .any(|l| l.contains("->") && !l.contains("dashed")),
            "expected a dataflow edge:\n{dot}"
        );
    }

    #[test]
    fn colors_state_terms() {
        let dot = program_to_dot(&compile("state x = 0"), true);
        assert!(dot.contains("lightyellow"), "expected state color:\n{dot}");
    }

    #[test]
    fn hide_phantoms_drops_phantom_nodes() {
        let program = compile("let a = 1\nlet b = a + 1");
        let with_phantoms = program_to_dot(&program, false);
        let without_phantoms = program_to_dot(&program, true);
        let count = |dot: &str| dot.lines().filter(|l| l.contains("[label=")).count();
        assert!(
            count(&with_phantoms) > count(&without_phantoms),
            "hiding phantoms should remove nodes: {} vs {}",
            count(&with_phantoms),
            count(&without_phantoms)
        );
    }
}

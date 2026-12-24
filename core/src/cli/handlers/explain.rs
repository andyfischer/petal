//! `petal explain`: the value chain that produced a term.

use std::path::PathBuf;

use crate::cli::{SourceInput, print_json};
use crate::program::base_fn_name;

use super::{load_or_die, make_env, printed_text, resolve_term, stack_or_die};

pub(in crate::cli) fn handle_explain(
    json: bool,
    term_query: &str,
    source: &str,
    source_input: &SourceInput,
    include_dirs: &[PathBuf],
) {
    if !json {
        eprintln!("`petal explain --term <name>` is now `petal why <name>`, which also follows calls");
    }
    let mut env = make_env(include_dirs);
    // The program's prints come out ahead of the explanation, as under
    // `petal run`. Under `--json` stdout is one document, so they go in its
    // `output` field instead.
    env.set_echo(!json);
    env.trace_mut().enable();
    let pid = load_or_die(&mut env, json, false, source, source_input);
    let sid = stack_or_die(&mut env, json, pid);
    // Run to completion (ignore errors — we still want the partial trace)
    let _ = env.run(sid);
    let output = printed_text(&env.take_output());

    let program = env.get_program(pid).expect("program");
    let target_id = resolve_term(json, program, term_query);

    let entries = env.trace().explain(program, env.heap(), target_id, 16);

    // Pretty header — use the resolved term name if available so an
    // `--term 72` query still shows `(total)` instead of `(72)`.
    // `base_fn_name` because an overload variant's term is named `box#1`
    // internally, and this header names the term as the source wrote it.
    let header_name = program
        .get_term(target_id)
        .name
        .as_deref()
        .map(|n| base_fn_name(n).to_string())
        .unwrap_or_else(|| {
            if term_query.parse::<u32>().is_ok() || term_query.starts_with('t') {
                "unnamed".to_string()
            } else {
                term_query.to_string()
            }
        });

    if json {
        let entries_json: Vec<_> = entries.entries.iter().map(|e| e.to_json()).collect();
        let out = serde_json::json!({
            "term_id": target_id.0,
            "name": header_name,
            "output": output,
            "chain": entries_json,
            "complete": entries.complete,
            "truncated": entries.truncated,
        });
        print_json(&out);
    } else {
        println!("Explain t{} ({}):", target_id.0, header_name);
        println!("  Provenance chain:");
        for (i, e) in entries.entries.iter().enumerate() {
            let name = e.name.as_deref().unwrap_or("-");
            let value = e.value.as_deref().unwrap_or("<not executed>");
            let arrow = if i == 0 { "=>" } else { " ." };
            println!(
                "    {} t{} {} {} = {}",
                arrow,
                e.term_id.0,
                name,
                location(e.line, e.column),
                value
            );
            // The boundary is the whole point of stopping: an entry that
            // just ends reads as a chain that finished.
            if let Some(b) = &e.boundary {
                println!("       ^ {}", b.summary());
                if !b.writes.is_empty() {
                    println!("         writes to '{}':", b.var.as_deref().unwrap_or("?"));
                    for (n, w) in b.writes.iter().enumerate() {
                        println!(
                            "           #{} t{} {} = {} (seq {})",
                            n + 1,
                            w.term_id.0,
                            location(w.line, w.column),
                            w.value,
                            w.seq
                        );
                    }
                }
            }
        }
        if entries.truncated {
            println!("  (chain truncated at depth {})", entries.entries.len());
        }
        if !entries.complete {
            println!("  Incomplete: the chain crosses a cell the trace could not resolve.");
        }
    }
}

fn location(line: Option<u32>, column: Option<u32>) -> String {
    match (line, column) {
        (Some(l), Some(c)) => format!("[line {l}, column {c}]"),
        _ => "[no location]".to_string(),
    }
}

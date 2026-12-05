//! The `petal show-*` views: tokens, AST, IR, bytecode, static values and the
//! term graph.

use std::path::PathBuf;

use crate::cli::{SourceInput, die_plain, print_json};
use crate::dot_graph::program_to_dot;
use crate::ir_display::display_program_with;
use crate::lexer::Lexer;
use crate::program::ProgramId;
use crate::source_map::ENTRY_FILE;

use super::{compile_source, compile_source_with_env, make_env, source_origin};

/// Compact `line:col-line:col` rendering of a token span (1-based,
/// end-exclusive), shared by both `show-tokens` output forms.
fn token_span_compact(span: &crate::source_map::SourceSpan) -> String {
    format!(
        "{}:{}-{}:{}",
        span.start.line, span.start.column, span.end.line, span.end.column
    )
}

pub(in crate::cli) fn handle_show_tokens(json: bool, source: &str) {
    let mut lexer = Lexer::new(source);
    match lexer.tokenize() {
        Ok(_) => {
            if json {
                // Uniform rows: {"kind", "value"?, "span"}, one per line.
                // Assembled by hand so the key order and the one-row-per-line
                // layout stay stable (serde_json would sort keys and either
                // cram everything on one line or explode the span array).
                let rows: Vec<String> = lexer
                    .tokens_with_spans()
                    .map(|(token, span)| {
                        let mut row = format!("{{\"kind\": \"{}\"", token.kind_name());
                        if let Some(value) = token.value_json() {
                            row.push_str(&format!(", \"value\": {}", value));
                        }
                        row.push_str(&format!(
                            ", \"span\": [{}, {}, {}, {}]}}",
                            span.start.line, span.start.column, span.end.line, span.end.column
                        ));
                        row
                    })
                    .collect();
                println!("[\n  {}\n]", rows.join(",\n  "));
            } else {
                for (i, (token, span)) in lexer.tokens_with_spans().enumerate() {
                    let value = match token.value_json() {
                        // JSON rendering doubles as the text rendering:
                        // numbers print bare, strings print quoted+escaped.
                        Some(v) => format!(" {}", v),
                        None => String::new(),
                    };
                    println!(
                        "{}: {}{} @{}",
                        i,
                        token.kind_name(),
                        value,
                        token_span_compact(span)
                    );
                }
            }
        }
        Err(e) => die_plain(&e),
    }
}

pub(in crate::cli) fn handle_show_ast(json: bool, source: &str) {
    match crate::cst::parse_source_with_module_doc(source, ENTRY_FILE) {
        Ok((_tree, stmts, module_doc)) => {
            if json {
                // The statements' array, as ever; a file's `@module_doc`
                // (not a statement) wraps it in `{module_doc, stmts}`.
                match module_doc {
                    Some(doc) => {
                        print_json(&serde_json::json!({"module_doc": doc, "stmts": stmts}))
                    }
                    None => print_json(&stmts),
                }
            } else {
                print!(
                    "{}",
                    crate::ast_display::display_program(&stmts, module_doc.as_ref())
                );
            }
        }
        Err(e) => die_plain(&e),
    }
}

pub(in crate::cli) fn handle_show_ir(
    json: bool,
    all: bool,
    user_only: bool,
    source: &str,
    source_input: &SourceInput,
    include_dirs: &[PathBuf],
) {
    let (env, program) = compile_source_with_env(source, source_input, include_dirs);
    if json {
        if user_only {
            // Filtered debugging view — see `ir_display::user_only_json`.
            // NOT the `run --ir` interchange format. The natives the program
            // reaches, with their effect rows as this `Env` registers them,
            // ride along as a top-level `natives` key.
            let mut view = crate::ir_display::user_only_json(&program);
            view["natives"] = crate::ir_display::natives_json(&env, &program);
            print_json(&view);
        } else {
            print_json(&program);
        }
    } else {
        print!("{}", display_program_with(&program, !all));
    }
}

pub(in crate::cli) fn handle_show_bytecode(
    json: bool,
    source: &str,
    source_input: &SourceInput,
    include_dirs: &[PathBuf],
) {
    use crate::backend::bytecode::disasm;
    let program = compile_source(source, source_input, include_dirs);
    // Lowered with the flags a run would use, so the disassembly shows the
    // in-place opcodes it would actually execute: `PETAL_POLICY=baseline`
    // shows the clone-and-alloc lowering. Like `petal run`, which runs a
    // script once, this leaves the static-value cache out unless a policy
    // was asked for by name: `PETAL_POLICY=fast` shows the `static_skip` /
    // `static_store` instructions a host that runs every frame executes.
    let mut flags = crate::policy::RunPolicy::from_env().opts;
    if std::env::var_os("PETAL_POLICY").is_none() {
        flags.static_cache = false;
    }
    match make_env(include_dirs).lower_with(&program, flags) {
        Ok(bc) => {
            if json {
                print_json(&disasm::render_json(&bc, &program));
            } else {
                print!("{}", disasm::render_text(&bc, &program));
            }
        }
        Err(e) => die_plain(&e),
    }
}

/// `petal show-static` — the static-value classifier's answer for every
/// top-level declaration: static data, a function or dynamic, why, whether
/// dynamic code reads it, and what it depends on. Compiles and never runs.
///
/// The natives are the ones this CLI registers. A `native fn` of a host that
/// is not here is dynamic, so a host may report more as static than this
/// does, never less.
pub(in crate::cli) fn handle_show_static(
    json: bool,
    all: bool,
    deps: bool,
    source: &str,
    source_input: &SourceInput,
    include_dirs: &[PathBuf],
) {
    let mut env = make_env(include_dirs);
    env.set_check_only(true);
    let result = match source_origin(source_input) {
        Some(path) => env.compile_program_at(ProgramId(0), source, &path),
        None => env.compile_program(ProgramId(0), source),
    };
    let program = match result {
        Ok(program) => program,
        Err(e) => die_plain(&e),
    };
    if deps {
        // Every function's classes, and why the ones that never replay do
        // not (`--json` does not apply).
        let analysis = env.static_analysis(&program);
        print!("{}", analysis.dep_classes().render(&program, all));
        return;
    }
    let report = env.static_report(&program);
    if json {
        print_json(&report.to_json(all));
    } else {
        print!("{}", report.render_text(all));
    }
}

pub(in crate::cli) fn handle_show_graph(
    all: bool,
    source: &str,
    source_input: &SourceInput,
    include_dirs: &[PathBuf],
) {
    let program = compile_source(source, source_input, include_dirs);
    println!("{}", program_to_dot(&program, !all));
}

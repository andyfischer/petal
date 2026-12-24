//! The per-command handlers [`super::execute`] dispatches to, and the
//! helpers they share: building an `Env`, loading a program into it, and
//! looking up `--term`s.

use std::path::PathBuf;
use std::process;

use crate::env::Env;
use crate::error::{LoadError, Phase};
use crate::program::{Program, ProgramId, TermId};
use crate::stack::StackKey;

use super::{SourceInput, die, die_error, die_plain, error_json_value, print_json};

mod affects;
mod check;
mod doc;
mod emits;
mod explain;
mod graph;
mod ir_equal;
mod packages;
mod propose_edit;
mod run;
mod run_state;
pub use run_state::StoredState;
mod show;
mod suggest;
mod test;
mod why;

pub(in crate::cli) use affects::handle_affects;
pub(in crate::cli) use check::{FindingKey, ModuleFindings, check_program_stage};
pub(in crate::cli) use doc::{builtin_help, handle_doc};
pub(in crate::cli) use explain::handle_explain;
pub(in crate::cli) use graph::{handle_graph, handle_graph_dot};
pub(in crate::cli) use ir_equal::handle_ir_equal;
pub(in crate::cli) use packages::handle_packages;
pub(in crate::cli) use propose_edit::handle_propose_edit;
pub(in crate::cli) use run::handle_run;
pub(in crate::cli) use show::{
    handle_show_ast, handle_show_bytecode, handle_show_ir, handle_show_static, handle_show_tokens,
};
pub(in crate::cli) use suggest::handle_suggest;
pub(in crate::cli) use test::handle_test;
pub(in crate::cli) use why::handle_why;

/// `petal lsp`: serve the language server on stdin/stdout until the client
/// disconnects. A broken pipe is how an editor normally shuts us down.
pub(super) fn handle_lsp() {
    if let Err(e) = crate::lsp::stdio::serve()
        && e.kind() != std::io::ErrorKind::BrokenPipe
    {
        die_plain(&format!("lsp: {}", e));
    }
}

/// The filesystem path a source input was read from, if any — the anchor for
/// resolving that file's imports relative to its own directory.
pub(super) fn source_origin(input: &SourceInput) -> Option<PathBuf> {
    match input {
        SourceInput::File(path) if path != "-" => Some(PathBuf::from(path)),
        _ => None,
    }
}

/// Build an Env configured with the CLI's `-I` module search paths.
///
/// `-I` also picks up packages: a directory holding a `petal.toml`, and any
/// directly under it, becomes importable as `<package>/<module>` (see
/// docs/standard-docs/modules/index.md). A manifest there that does not load ends the
/// command.
pub(super) fn make_env(include_dirs: &[PathBuf]) -> Env {
    let mut env = Env::new();
    for dir in include_dirs {
        env.add_module_path(dir.clone());
    }
    // `-e` code and stdin have no file: `import ./x` means the working
    // directory.
    env.set_inline_import_dir(std::env::current_dir().ok());
    // A git dependency that is not there yet is fetched when it is imported.
    env.set_install_on_demand(std::env::var_os("PETAL_OFFLINE").is_none());
    if let Some(err) = env.package_errors().first() {
        die_plain(&err.to_string());
    }
    env
}

/// Run the full front end (module resolution included). Returns the compiled
/// Program.
fn compile_source(
    source: &str,
    input: &SourceInput,
    include_dirs: &[PathBuf],
) -> Program {
    compile_source_with_env(source, input, include_dirs).1
}

/// [`compile_source`], keeping the `Env` it compiled in: for a view that
/// also reports what that `Env` registers (the natives table).
fn compile_source_with_env(
    source: &str,
    input: &SourceInput,
    include_dirs: &[PathBuf],
) -> (Env, Program) {
    let mut env = make_env(include_dirs);
    // Static tools read the compiled program and never run it.
    env.set_check_only(true);
    let result = match source_origin(input) {
        Some(path) => env.compile_program_at(ProgramId(0), source, &path),
        None => env.compile_program(ProgramId(0), source),
    };
    match result {
        Ok(program) => (env, program),
        Err(e) => die_plain(&e),
    }
}

/// Load `source` into `env`, resolving imports relative to the input's path
/// when it has one.
pub(super) fn load_into(
    env: &mut Env,
    source: &str,
    input: &SourceInput,
) -> Result<ProgramId, LoadError> {
    env.load_program_diag(source, source_origin(input).as_deref())
}

/// Load `source` into `env` — as JSON IR under `--ir`, as Petal source
/// otherwise — exiting through the JSON-aware error path on failure.
fn load_or_die(
    env: &mut Env,
    json: bool,
    ir: bool,
    source: &str,
    input: &SourceInput,
) -> ProgramId {
    if ir {
        // The IR loader has no phase of its own; its errors are tagged "parse".
        match env.load_program_ir(source) {
            Ok(pid) => pid,
            Err(e) => die(json, &e, "parse"),
        }
    } else {
        match load_into(env, source, input) {
            Ok(pid) => pid,
            Err(e) => die_error(json, &e, serde_json::Value::Null, source),
        }
    }
}

/// [`load_or_die`] for a command that is about to *run* the program: check,
/// link, and only then hand it back. The check is `petal lint`'s
/// ([`Env::check_program`]), so a script `petal lint` rejects does not start:
/// the findings go to stderr, and an error among them, or a program that does
/// not lower, ends the command.
///
/// The load itself does not link, so that a program with both problems is
/// told about its own errors before it is told this host cannot run it.
pub(super) fn load_checked_or_die(
    env: &mut Env,
    json: bool,
    ir: bool,
    source: &str,
    input: &SourceInput,
) -> ProgramId {
    // JSON IR is linked as it is loaded: its links are read off its calls.
    let was_check_only = env.is_check_only();
    env.set_check_only(!ir);
    let pid = load_or_die(env, json, ir, source, input);
    env.set_check_only(was_check_only);

    let report = env.check_program(pid);
    if let Some(program) = env.get_program(pid) {
        // Stderr even in --json mode, so JSON consumers of stdout are
        // unaffected.
        eprint!("{}", check::diagnostics_text(program));
        if let Some(e) = &report.lower_error {
            die(json, e, "lower");
        }
        if !report.passed() {
            if json {
                let errors: Vec<_> = report
                    .errors()
                    .map(|d| {
                        let file = program.source_map.file_name_for_span(&d.span);
                        (d.clone(), file.map(str::to_string))
                    })
                    .collect();
                die_error(
                    json,
                    &LoadError::from_attributed_diagnostics(Phase::Check, &errors),
                    serde_json::Value::Null,
                    source,
                );
            }
            // The findings are already printed, each with its line.
            if let Some(summary) = report.summary() {
                eprintln!("{summary}; the program was not run");
            }
            process::exit(1);
        }
    }
    // A caller that asked for check-only (the static-only build) runs no
    // host native, so the program need not link against this host's.
    if !was_check_only && let Err(e) = env.link(pid) {
        die_error(json, &e, serde_json::Value::Null, source);
    }
    pid
}

/// Compile `pid`'s program into a runnable stack, exiting on failure.
fn stack_or_die(env: &mut Env, json: bool, pid: ProgramId) -> StackKey {
    match env.create_stack(pid) {
        Ok(sid) => sid,
        Err(e) => die(json, &e, "compile"),
    }
}

/// What a run printed, as `print` wrote it to stdout: one line per print.
fn printed_text(lines: &[String]) -> String {
    lines.iter().map(|line| format!("{line}\n")).collect()
}

/// Print a "not found" error for a `--term` lookup with a did-you-mean hint
/// listing up to 10 available named terms, then exit.
fn term_not_found(json: bool, program: &Program, query: &str) -> ! {
    let message = format!("Term '{query}' not found");
    let names = program.named_terms();
    if json {
        let mut obj = error_json_value(&message, "term");
        obj["available_terms"] = serde_json::json!(names);
        print_json(&obj);
        process::exit(1);
    }
    eprintln!("{message}");
    if !names.is_empty() {
        let shown: Vec<_> = names.iter().take(10).cloned().collect();
        let suffix = if names.len() > 10 {
            format!(", ... ({} more)", names.len() - 10)
        } else {
            String::new()
        };
        eprintln!("Available named terms: {}{}", shown.join(", "), suffix);
    }
    process::exit(1);
}

/// Resolve one `--term` name/id query, exiting with the `term_not_found`
/// hint when it does not resolve.
fn resolve_term(json: bool, program: &Program, query: &str) -> TermId {
    program
        .find_term(query)
        .unwrap_or_else(|| term_not_found(json, program, query))
}

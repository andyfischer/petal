//! Per-subcommand handlers extracted from the `execute()` dispatch, plus the
//! shared front-end helpers (env construction, source compilation, term
//! resolution, and graph/term rendering) they build on.

use std::path::PathBuf;
use std::process;

use crate::env::Env;
use crate::program::{Program, ProgramId, Term, TermId, base_fn_name};
use crate::program_analysis::EdgeKind;
use crate::stack::StackKey;

use super::{SourceInput, die, die_error, die_plain, error_json_value, print_json};

mod graph;
mod packages;
mod propose_edit;
mod run;
mod show;
mod suggest;

pub(in crate::cli) use graph::{handle_graph, handle_graph_dot};
pub(in crate::cli) use packages::handle_packages;
pub(in crate::cli) use propose_edit::handle_propose_edit;
pub(in crate::cli) use run::handle_run;
pub(in crate::cli) use show::{
    handle_show_ast, handle_show_bytecode, handle_show_ir, handle_show_static, handle_show_tokens,
};
pub(in crate::cli) use suggest::handle_suggest;

use packages::requires_json;

/// `petal lsp` — serve the language server on stdin/stdout until the client
/// disconnects. A broken pipe is how an editor normally shuts us down, so that
/// exits quietly; anything else is a real I/O failure worth reporting.
pub(super) fn handle_lsp() {
    if let Err(e) = crate::lsp::stdio::serve()
        && e.kind() != std::io::ErrorKind::BrokenPipe
    {
        die_plain(&format!("lsp: {}", e));
    }
}

pub(super) fn handle_explain(
    json: bool,
    term_query: &str,
    source: &str,
    source_input: &SourceInput,
    include_dirs: &[PathBuf],
) {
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
            let loc = match (e.line, e.column) {
                (Some(l), Some(c)) => format!("[line {}, column {}]", l, c),
                _ => "[no location]".to_string(),
            };
            let name = e.name.as_deref().unwrap_or("-");
            let value = e.value.as_deref().unwrap_or("<not executed>");
            let arrow = if i == 0 { "=>" } else { " ." };
            println!(
                "    {} t{} {} {} = {}",
                arrow, e.term_id.0, name, loc, value
            );
            // The boundary is the whole point of stopping — an entry that
            // just ends reads as a chain that finished (§6e).
            if let Some(b) = &e.boundary {
                println!("       ^ {}", b.summary());
                if !b.writes.is_empty() {
                    println!("         writes to '{}':", b.var.as_deref().unwrap_or("?"));
                    for (n, w) in b.writes.iter().enumerate() {
                        let wloc = match (w.line, w.column) {
                            (Some(l), Some(c)) => format!("[line {}, column {}]", l, c),
                            _ => "[no location]".to_string(),
                        };
                        println!(
                            "           #{} t{} {} = {} (seq {})",
                            n + 1,
                            w.term_id.0,
                            wloc,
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

/// Print a program's diagnostics — the findings of its compile, warnings
/// and errors — to stderr (nothing when there are none), as
/// [`crate::check::render_diagnostics`] renders them. Used before running and
/// by `check`; stderr keeps them off the stdout JSON channel.
pub(super) fn eprint_warnings(program: &Program) {
    eprint!("{}", diagnostics_text(program));
}

/// What [`eprint_warnings`] prints.
fn diagnostics_text(program: &Program) -> String {
    crate::check::render_diagnostics(program, &program.warnings, super::bare_errors())
}

/// Build the JSON array of a program's diagnostics: one object per diagnostic
/// with `message`, `severity` (`"warning"` or `"error"`), `line`, `column`,
/// `end_line`, `end_column` and `file` (null for the entry file); see
/// [`crate::diagnostic::Diagnostic::to_json`].
fn warnings_json(program: &Program) -> serde_json::Value {
    crate::diagnostic::program_diagnostics_json(program)
}

/// What the compile check of one program found: `petal lint`'s first stage.
pub(super) struct CheckStage {
    /// The program did not load (lex, parse, imports, compile) or did not
    /// lower: it cannot run at all.
    pub broken: bool,
    /// Checker errors: lines that fail whenever they run.
    pub errors: usize,
    /// Every other finding of the compile.
    pub warnings: usize,
    /// The host interfaces the program's packages require, for the
    /// `requires host interfaces:` line.
    pub requires: Vec<String>,
    /// The check's `--json` object (`warnings`, `requires`, or the error
    /// object of a program that did not load), when `json` was asked for.
    /// The caller adds `ok`.
    pub json: serde_json::Value,
    /// Without `json`: what the check has to say, as `petal run` prints it
    /// to stderr before it starts. Empty for a clean program.
    pub text: String,
}

/// Compile and check one program without running it — lex, parse, resolve
/// imports, compile, type-check, lower — and report what that found. Under
/// `json` nothing is printed and the findings are in [`CheckStage::json`];
/// otherwise the diagnostics go to stderr as `petal run` prints them before
/// it starts. Never exits: a file that fails here is one finding of a lint
/// over many.
pub(super) fn check_program_stage(
    json: bool,
    ir: bool,
    source: &str,
    source_input: &SourceInput,
    include_dirs: &[PathBuf],
) -> CheckStage {
    let mut stage = CheckStage {
        broken: false,
        errors: 0,
        warnings: 0,
        requires: Vec::new(),
        json: serde_json::json!({}),
        text: String::new(),
    };
    let mut env = make_env(include_dirs);
    // A check, not a run: the script may be written for a host whose natives
    // this process does not register. The interface package it imports
    // declares them (`native fn`), which is all a check needs — so compile
    // without linking.
    env.set_check_only(true);
    // Nor does a check keep anything between runs: lowering for the static
    // cache would classify the whole program to decide what, and the pass
    // cannot fail, so there is nothing in it for a check to report.
    env.set_static_cache(false);
    let is_empty = source.trim().is_empty();
    // A file whose project says what its host puts in scope (`[host]` in
    // `petal.toml`) is compiled as that host would compile it, the same way
    // `petal lsp` analyzes it: the host's implicit imports bound, its
    // prelude files joined ahead. What is found is moved back onto the file.
    let host = match source_origin(source_input) {
        Some(path) if !ir => crate::project_host::HostView::for_document(&path, &[]),
        _ => crate::project_host::HostView::default(),
    };
    for problem in &host.problems {
        stage.text.push_str(&format!("warning: {problem}\n"));
    }
    host.apply(&mut env);
    let joined = host.join(source);
    // `--ir` swaps the front end for the IR deserializer, so a third-party
    // emitter's IR can be CI-validated the same way source is. Everything below
    // is unchanged: the lowering gate is the point of the check either way.
    let loaded = if ir {
        // The IR loader is a deserializer, not the front end; it has no phase
        // of its own, and reported "parse" before the phase channel existed.
        env.load_program_ir(source).map_err(|e| {
            if json {
                error_json_value(&e, "parse")
            } else {
                serde_json::Value::String(super::error_text(&e))
            }
        })
    } else {
        let text = if joined.is_joined() { &joined.text } else { source };
        load_into(&mut env, text, source_input).map_err(|mut e| {
            if joined.is_joined() {
                joined.relocate_load_error(&mut e, &host);
            }
            if json {
                super::load_error_json(&e, serde_json::Value::Null)
            } else {
                serde_json::Value::String(super::error_text(&super::render_load_error(&e, source)))
            }
        })
    };
    let pid = match loaded {
        Ok(pid) => pid,
        Err(serde_json::Value::String(text)) => {
            stage.broken = true;
            stage.text.push_str(&text);
            stage.text.push('\n');
            return stage;
        }
        Err(obj) => {
            stage.broken = true;
            stage.json = obj;
            return stage;
        }
    };
    // The check itself (`crate::check`) is the library's: the findings of the
    // compile, and whether the program lowers. `petal run` asks the same
    // question the same way before it starts.
    let mut report = env.check_program(pid);
    if joined.is_joined()
        && let Some(program) = env.get_program_mut(pid)
    {
        joined.relocate_program(program, source);
        report.diagnostics = program.warnings.clone();
    }
    let Some(program) = env.get_program(pid) else {
        return stage;
    };
    stage.warnings = report.diagnostics.len() - report.error_count();
    stage.errors = report.error_count();
    stage.requires = program.requires.iter().map(|r| r.to_string()).collect();
    if let Some(e) = &report.lower_error {
        // Warnings are about the source, not the lowering, so report
        // them even though the program can't run — a sweep over a
        // corpus must not score a broken file as warning-free.
        stage.broken = true;
        if json {
            let mut obj = error_json_value(e, "lower");
            obj["warnings"] = warnings_json(program);
            stage.json = obj;
        } else {
            stage.text.push_str(&diagnostics_text(program));
            stage.text.push_str(&super::error_text(e));
            stage.text.push('\n');
        }
        return stage;
    }
    if json {
        let mut obj = serde_json::json!({ "warnings": warnings_json(program) });
        if !program.requires.is_empty() {
            obj["requires"] = requires_json(&program.requires);
        }
        if is_empty {
            obj["warning"] = serde_json::json!("empty program");
        }
        stage.json = obj;
    } else {
        stage.text.push_str(&diagnostics_text(program));
        if is_empty {
            stage.text.push_str("warning: empty program\n");
        }
        if let Some(summary) = report.summary() {
            stage.text.push_str(&summary);
            stage.text.push('\n');
        }
    }
    stage
}

/// `petal ir-equal <a.ptl> <b.ptl>` — the standalone IR comparison, which is
/// also what the TS verifier's `ir-equal` step shells out to. Exit 0 when the
/// two compile to the same program, 1 with the first difference when they
/// don't, 2 when a side fails to compile (an answer of "can't tell", which
/// must not be mistaken for "not equal").
///
/// `named_args` is `--named-args`: calls may then differ in writing an argument by name instead of position,
/// wherever both provably bind alike — the comparison `petal suggest --apply`
/// proves its named-argument rewrites with.
pub(super) fn handle_ir_equal(
    json: bool,
    other_path: &str,
    named_args: bool,
    source: &str,
    source_input: &SourceInput,
    include_dirs: &[PathBuf],
) {
    let other = match crate::source_fs::read_to_string(other_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Error reading file '{}': {}", other_path, e);
            process::exit(2);
        }
    };
    let origin = source_origin(source_input);
    let result = match named_args {
        false => crate::ir_equiv::sources_equivalent(source, &other, include_dirs, origin.as_deref()),
        true => {
            let opts = crate::suggest::SuggestOptions {
                include_dirs: include_dirs.to_vec(),
                ..Default::default()
            };
            crate::suggest::sources_equivalent_modulo_named_args(
                source,
                &other,
                origin.as_deref(),
                &opts,
            )
        }
    };
    match result {
        Err(msg) => {
            if json {
                println!("{}", serde_json::json!({ "equal": false, "error": msg }));
            } else {
                eprintln!("Error: {}", msg);
            }
            process::exit(2);
        }
        Ok(Ok(())) => {
            if json {
                println!("{}", serde_json::json!({ "equal": true }));
            } else {
                println!("IR is equivalent");
            }
        }
        Ok(Err(diff)) => {
            if json {
                println!(
                    "{}",
                    serde_json::json!({ "equal": false, "diff": diff.to_json() })
                );
            } else {
                println!("IR differs\n{}", diff);
            }
            process::exit(1);
        }
    }
}

// --- shared front-end helpers -------------------------------------------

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
/// docs/standard-docs/packages.md). A manifest that claims to be a package and then
/// will not load is a hard error here — the user pointed at it, so a silent
/// "no such module" later would be the wrong answer.
/// `petal test`: run the test blocks under the given paths
/// (`crate::test_runner`), print the report, and exit 1 unless all passed.
pub(super) fn handle_test(opts: &super::TestArgs, include_dirs: &[PathBuf]) {
    use crate::test_runner as runner;
    let run_opts = runner::Options {
        include_dirs: include_dirs.to_vec(),
        filter: opts.filter.clone(),
        timeout: match opts.timeout {
            Some(0.0) => None,
            Some(s) => Some(std::time::Duration::from_secs_f64(s)),
            None => Some(std::time::Duration::from_secs(60)),
        },
        list: opts.list,
        setup: None,
    };
    let files = match opts.inline.as_deref() {
        Some(code) => vec![runner::run_source("<inline>", None, code, &run_opts)],
        None => runner::run_paths(&opts.paths, &run_opts),
    };
    if !runner::print_report(&files, opts.json, opts.show_output) {
        process::exit(1);
    }
}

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

/// `petal doc [--json | --brief] [--private] <target>`: the documented
/// public surface of a package, a module or a file (`crate::api_doc`). Exits
/// 1 when the target is not found, or when a module of it does not parse
/// (after printing the rest).
pub fn handle_doc(opts: &super::DocArgs, include_dirs: &[PathBuf]) {
    let mut env = make_env(include_dirs);
    // Documenting reads what is there; it fetches nothing.
    env.set_install_on_demand(false);
    let cwd = std::env::current_dir().unwrap_or_default();
    let report = match crate::api_doc::document(
        &env,
        &opts.target,
        &cwd,
        crate::api_doc::DocOptions {
            private: opts.private,
        },
    ) {
        Ok(report) => report,
        Err(e) => die(opts.json, &e, "doc"),
    };
    if opts.json {
        print_json(&report);
    } else {
        let text = if opts.brief {
            crate::api_doc::render_brief(&report)
        } else {
            crate::api_doc::render_text(&report)
        };
        // A reader that stops early (`petal doc ui | head`) closes the pipe:
        // the output just ends.
        use std::io::Write;
        let mut stdout = std::io::stdout().lock();
        let _ = stdout.write_all(text.as_bytes()).and_then(|_| stdout.flush());
    }
    let failed: Vec<&crate::api_doc::ModuleApi> =
        report.modules.iter().filter(|m| m.error.is_some()).collect();
    for module in &failed {
        eprintln!(
            "Error: {} does not parse: {}",
            module.name,
            module.error.as_deref().unwrap_or_default()
        );
    }
    if !failed.is_empty() {
        process::exit(1);
    }
}

/// Run the full front end (module resolution included). Returns the compiled
/// Program.
fn compile_source(
    source: &str,
    input: &SourceInput,
    include_dirs: &[PathBuf],
) -> crate::program::Program {
    compile_source_with_env(source, input, include_dirs).1
}

/// [`compile_source`], keeping the `Env` it compiled in: for a view that
/// also reports what that `Env` registers (the natives table).
fn compile_source_with_env(
    source: &str,
    input: &SourceInput,
    include_dirs: &[PathBuf],
) -> (Env, crate::program::Program) {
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
) -> Result<ProgramId, crate::error::LoadError> {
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
        // The IR loader is a deserializer, not the front end; it has no phase
        // of its own, and reported "parse" before the phase channel existed.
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
/// ([`Env::check_program`]) — its findings are printed to stderr the same
/// way, and an error among them, or a program that does not lower, ends the
/// command before the first line runs, whether or not the line at fault
/// would have been reached. So a script `petal lint` rejects does not
/// start, and one that starts is one `petal lint` passes.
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
        eprint_warnings(program);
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
                    &crate::error::LoadError::from_attributed_diagnostics(
                        crate::error::Phase::Check,
                        &errors,
                    ),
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

/// Write the Env's trace buffer to `path` as pretty-printed JSON.
fn write_trace_to_file(env: &Env, pid: ProgramId, path: &str) {
    let Some(program) = env.get_program(pid) else {
        eprintln!("write_trace: program {} not found", pid.0);
        return;
    };
    let json = env.trace().to_json(program, env.heap());
    match serde_json::to_string_pretty(&json) {
        Ok(s) => {
            // A trace is the tool's output, not project source: it goes to
            // the disk even under a session, where the caller can open it.
            if let Err(e) = std::fs::write(path, s) {
                eprintln!("Failed to write trace to {}: {}", path, e);
            }
        }
        Err(e) => eprintln!("Failed to serialize trace: {}", e),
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

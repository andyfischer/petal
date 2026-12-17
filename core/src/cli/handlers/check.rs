//! The compile check of one program: the first stage of `petal lint`.

use std::path::PathBuf;

use crate::cli::{
    SourceInput, bare_errors, error_json_value, error_text, load_error_json, render_load_error,
};
use crate::diagnostic::program_diagnostics_json;
use crate::program::Program;

use super::packages::requires_json;
use super::{load_into, make_env, source_origin};

/// A program's compile findings, warnings and errors, as text for stderr.
/// Empty when there are none.
pub(super) fn diagnostics_text(program: &Program) -> String {
    crate::check::render_diagnostics(program, &program.warnings, bare_errors())
}

/// What the compile check of one program found: `petal lint`'s first stage.
pub(in crate::cli) struct CheckStage {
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
pub(in crate::cli) fn check_program_stage(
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
    // emitter's IR can be CI-validated the same way source is.
    let loaded = if ir {
        // The IR loader has no phase of its own; its errors are tagged "parse".
        env.load_program_ir(source).map_err(|e| {
            if json {
                error_json_value(&e, "parse")
            } else {
                serde_json::Value::String(error_text(&e))
            }
        })
    } else {
        let text = if joined.is_joined() {
            &joined.text
        } else {
            source
        };
        load_into(&mut env, text, source_input).map_err(|mut e| {
            if joined.is_joined() {
                joined.relocate_load_error(&mut e, &host);
            }
            if json {
                load_error_json(&e, serde_json::Value::Null)
            } else {
                serde_json::Value::String(error_text(&render_load_error(&e, source)))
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
            obj["warnings"] = program_diagnostics_json(program);
            stage.json = obj;
        } else {
            stage.text.push_str(&diagnostics_text(program));
            stage.text.push_str(&error_text(e));
            stage.text.push('\n');
        }
        return stage;
    }
    if json {
        let mut obj = serde_json::json!({ "warnings": program_diagnostics_json(program) });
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

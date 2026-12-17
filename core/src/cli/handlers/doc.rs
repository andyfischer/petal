//! `petal doc`.

use std::io::Write;
use std::path::PathBuf;
use std::process;

use crate::api_doc::{self, DocOptions, ModuleApi};
use crate::cli::{DocArgs, die, print_json};

use super::make_env;

/// `petal doc [--json | --brief] [--private] <target>`: the documented
/// public surface of a package, a module or a file (`crate::api_doc`). Exits
/// 1 when the target is not found, or when a module of it does not parse
/// (after printing the rest).
pub(in crate::cli) fn handle_doc(opts: &DocArgs, include_dirs: &[PathBuf]) {
    let mut env = make_env(include_dirs);
    // Documenting reads what is there; it fetches nothing.
    env.set_install_on_demand(false);
    let cwd = std::env::current_dir().unwrap_or_default();
    let report = match api_doc::document(
        &env,
        &opts.target,
        &cwd,
        DocOptions {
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
            api_doc::render_brief(&report)
        } else {
            api_doc::render_text(&report)
        };
        // A reader that stops early (`petal doc ui | head`) closes the pipe:
        // the output just ends.
        let mut stdout = std::io::stdout().lock();
        let _ = stdout
            .write_all(text.as_bytes())
            .and_then(|_| stdout.flush());
    }
    let failed: Vec<&ModuleApi> = report
        .modules
        .iter()
        .filter(|m| m.error.is_some())
        .collect();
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

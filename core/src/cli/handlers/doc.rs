//! `petal doc`.

use std::io::Write;
use std::path::PathBuf;
use std::process;

use crate::api_doc::{self, DocOptions, ModuleApi};
use crate::cli::{DocArgs, die, print_json};

use super::make_env;

/// `petal doc [--json | --brief | --all] [--private] <target>`: the documented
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
        // A name that is none of those may be a builtin (`petal doc split`)
        // or a heading in the guides.
        Err(e) if e.starts_with("no file, package or module") => {
            match builtin_or_section(&env, &opts.target, &cwd, opts) {
                Some(Found::Builtin(report)) => report,
                Some(Found::Section(text)) if !opts.json => {
                    print_text(&text);
                    return;
                }
                _ => die(
                    opts.json,
                    &format!(
                        "{e}. For a guide, a builtin or a heading by that name, see \
                         'petal help {}'",
                        opts.target
                    ),
                    "doc",
                ),
            }
        }
        Err(e) => die(opts.json, &e, "doc"),
    };
    if opts.json {
        print_json(&report);
    } else {
        let text = if opts.brief {
            api_doc::render_brief(&report)
        } else if !opts.all && api_doc::wants_overview(&report) {
            // A package of several modules is too long to read whole:
            // its doc and contents, and how to read one part.
            api_doc::render_overview(&report)
        } else {
            api_doc::render_text(&report)
        };
        print_text(&text);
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

/// Print `text` to stdout. A reader that stops early (`petal doc ui | head`)
/// closes the pipe: the output just ends.
fn print_text(text: &str) {
    let mut stdout = std::io::stdout().lock();
    let _ = stdout
        .write_all(text.as_bytes())
        .and_then(|_| stdout.flush());
}

enum Found {
    Builtin(api_doc::DocReport),
    Section(String),
}

/// What a name that is no file, package or module may still be: a builtin
/// (`petal doc split`), whose item is documented as a package's would be,
/// or else a heading in the guides, printed as `petal help <name>` would.
fn builtin_or_section(
    env: &crate::env::Env,
    name: &str,
    cwd: &std::path::Path,
    opts: &DocArgs,
) -> Option<Found> {
    let doc_opts = DocOptions {
        private: opts.private,
    };
    if let Some(report) = api_doc::document_builtin(env, name, cwd, doc_opts) {
        return Some(Found::Builtin(report));
    }
    crate::cli::help::heading_section(name).map(|text| Found::Section(format!("{text}\n")))
}

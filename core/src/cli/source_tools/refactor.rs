//! `petal refactor`.

use std::path::{Path, PathBuf};
use std::process;

use crate::cli::RefactorArgs;

use super::diff::unified_diff;

/// `petal refactor <operation> <file> …` — plan the change, report it,
/// and write it unless `--dry-run`. The plan is already proven when it comes
/// back (`crate::apply_change::finish`), so there is nothing left to refuse
/// here: exit 0 means every file was written (or, under `--dry-run`, would
/// be), and exit 1 means nothing was touched.
pub(in crate::cli) fn handle_refactor(args: &RefactorArgs, include_dirs: &[PathBuf]) {
    use crate::apply_change::{self, CONVERT_TO_VAR, ChangeOptions, OPERATIONS, Request};

    let Some(name) = args.operation.as_deref() else {
        println!("usage: petal refactor <operation> <file> [<options>]\n\noperations:");
        for op in OPERATIONS {
            println!("   {:<16} {}", op.name, op.summary);
        }
        println!("\nSee 'petal help refactor'.");
        return;
    };
    let Some(op) = apply_change::operation(name) else {
        eprintln!(
            "Unknown operation '{name}' (expected {}). See 'petal help refactor'.",
            OPERATIONS
                .iter()
                .map(|op| format!("'{}'", op.name))
                .collect::<Vec<_>>()
                .join(", ")
        );
        process::exit(1);
    };
    let usage = || -> ! {
        eprintln!("Usage: {}", op.usage);
        process::exit(1);
    };
    let Some(file) = args.file.as_deref() else {
        usage();
    };
    let request = match op.name {
        CONVERT_TO_VAR => match &args.target {
            Some(target) => Request::ConvertToVar {
                target: target.clone(),
            },
            None => {
                eprintln!("{name} needs --target <path>: which binding to convert");
                usage();
            }
        },
        _ => unreachable!("every operation in OPERATIONS is handled"),
    };

    let opts = ChangeOptions {
        include_dirs: include_dirs.to_vec(),
        from: args.from.clone(),
    };
    let plan = match apply_change::plan(Path::new(file), &request, &opts) {
        Ok(plan) => plan,
        Err(e) => {
            eprintln!("{name}: {e}");
            process::exit(1);
        }
    };

    // Importers are found by canonical path. Name them the way the target
    // was named where that is possible: relative to the working directory.
    let cwd = std::env::current_dir()
        .ok()
        .map(|d| crate::module::canonical_path(&d));
    let shown = |path: &Path| -> String {
        cwd.as_deref()
            .and_then(|d| path.strip_prefix(d).ok())
            .unwrap_or(path)
            .display()
            .to_string()
    };

    // The diff is the dry run's product, so it alone goes to stdout; the
    // account of what was done goes to stderr either way.
    eprintln!("{name}: {}", plan.summary);
    for f in &plan.files {
        eprintln!("  {}: {}", shown(&f.path), f.detail);
    }
    match &plan.importers {
        None => eprintln!("  importers: none considered, the binding is not exported"),
        Some(report) => {
            eprintln!(
                "  importers: {} found, {}",
                report.importers.len(),
                report.how
            );
            for i in &report.importers {
                eprintln!("    {} ({}): {}", shown(&i.path), i.form, i.detail);
            }
        }
    }
    for note in &plan.notes {
        eprintln!("  note: {note}");
    }

    if args.dry_run {
        for f in &plan.files {
            print!(
                "{}",
                unified_diff(&shown(&f.path), &f.before, &f.after, name)
            );
        }
        eprintln!(
            "dry run: {} file(s) would change; nothing was written",
            plan.files.len()
        );
        return;
    }
    if let Err(e) = plan.write() {
        eprintln!("{name}: {e}");
        process::exit(1);
    }
    eprintln!("wrote {} file(s)", plan.files.len());
}

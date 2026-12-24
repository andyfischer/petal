//! `petal test`.

use std::path::PathBuf;
use std::process;
use std::time::Duration;

use crate::cli::TestArgs;
use crate::test_runner as runner;

/// `petal test`: run the test blocks under the given paths
/// (`crate::test_runner`), print the report, and exit 1 unless all passed.
pub(in crate::cli) fn handle_test(opts: &TestArgs, include_dirs: &[PathBuf]) {
    let run_opts = runner::Options {
        include_dirs: include_dirs.to_vec(),
        filter: opts.filter.clone(),
        timeout: match opts.timeout {
            Some(0.0) => None,
            Some(s) => Some(Duration::from_secs_f64(s)),
            None => Some(Duration::from_secs(60)),
        },
        list: opts.list,
        trace_steps: if opts.why { super::why::WHY_STEPS } else { crate::why::FAILURE_STEPS },
        setup: None,
    };
    if opts.host.is_none() {
        let file = match opts.paths.as_slice() {
            [one] => Some(one.as_str()),
            _ => None,
        };
        crate::cli::hosts::set_load_hints("test", file);
    }
    let run_opts = match opts.host.as_deref() {
        // Validated when the arguments were parsed.
        Some(name) => match crate::cli::hosts::find(name) {
            Ok(host) => run_opts.with_setup(host.test_setup),
            Err(message) => {
                eprintln!("{message}");
                process::exit(1);
            }
        },
        None => run_opts,
    };
    let files = match opts.inline.as_deref() {
        Some(code) => vec![runner::run_source("<inline>", None, code, &run_opts)],
        None => runner::run_paths(&opts.paths, &run_opts),
    };
    if !runner::print_report(&files, opts.json, opts.show_output) {
        process::exit(1);
    }
}

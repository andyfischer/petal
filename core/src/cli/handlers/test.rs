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

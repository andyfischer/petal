//! `petal run`.

use std::path::PathBuf;
use std::process;

use crate::cli::{RunOpts, SourceInput, error_json_value, print_json};
use crate::env::Env;
use crate::program::ProgramId;
use crate::static_audit::StaticAuditMode;

use super::emits::{emit_trace_report, merge_spec_emits, print_emit_trace_text};
use super::run_state::{StoredState, warn_state_not_stored};
use super::{load_checked_or_die, make_env, printed_text, stack_or_die};

pub(in crate::cli) fn handle_run(
    opts: &RunOpts,
    source: &str,
    source_input: &SourceInput,
    include_dirs: &[PathBuf],
) {
    let &RunOpts {
        json,
        ir,
        dup_stats,
        profile,
        effect_audit,
        memo_report,
        static_audit,
        observe,
        trace_emits,
        seed,
        ..
    } = opts;
    let record_trace = opts.record_trace.as_deref();
    let mut env = make_env(include_dirs);
    // Prints go to stdout as they happen, except under `--json`: there stdout
    // is one JSON object, and what the program printed is its `output` field.
    env.set_echo(!json);
    // The flag wins over PETAL_SEED, which `Env::new` already applied.
    if let Some(seed) = seed {
        env.set_seed(seed);
    }
    match opts.policy {
        Some(policy) => env.set_policy(policy),
        // Memo records and cached static values pay off on a later run, and
        // a single run has none. `--runs` does, as a host's frame loop does.
        None if std::env::var_os("PETAL_POLICY").is_none() && opts.runs.is_none() => {
            env.set_policy(env.policy().with_memo(false).with_static_cache(false));
        }
        None => {}
    }
    if record_trace.is_some() {
        env.trace_mut().enable();
    }
    if opts.why.is_some() {
        crate::why::trace_for_why(&mut env);
    }
    let rng_state = env.rng_state();
    // What these record is recorded as it happens, so each is switched on
    // before the run.
    if observe {
        env.observations_mut().enable();
    }
    if trace_emits {
        env.enable_emit_trace(true);
    }
    if profile {
        if let Some(us) = opts.profile_slow_us {
            env.profile_mut().slow_native = std::time::Duration::from_secs_f64(us / 1e6);
        }
        env.profile_mut().set_enabled(true);
        if let SourceInput::File(path) = source_input {
            let base = std::path::Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned());
            env.profile_mut().entry_name = base;
        }
    }
    if dup_stats {
        env.set_heap_stats(true);
    }
    if effect_audit {
        env.set_effect_audit(true);
    }
    let static_audit_on = static_audit != StaticAuditMode::Off;
    if static_audit_on {
        env.set_static_audit(static_audit);
    }
    // A static-only build calls no host native, so the script need not link
    // against this host's.
    if static_audit == StaticAuditMode::StaticOnly {
        env.set_check_only(true);
    }
    let file = match source_input {
        SourceInput::File(path) => Some(path.as_str()),
        _ => None,
    };
    crate::cli::hosts::set_load_hints("run", file);
    let stored_state = StoredState::from_run_opts(opts);
    let pid = load_checked_or_die(&mut env, json, ir, source, source_input);
    let sid = stack_or_die(&mut env, json, pid);
    match &stored_state {
        Some(state) => state.load(&mut env, json, pid, sid),
        // Under `--runs` state does carry, from each run to the next.
        None if opts.runs.is_none() && !opts.no_state => warn_state_not_stored(&env, pid),
        None => {}
    }
    // `--report emits` also reports each emit's `EmitKey` and the raw native
    // arguments, from a speculative baseline of the fresh stack (it changes
    // nothing): what `propose-edit` addresses. Only for a single run with
    // no stored state, whose emits the baseline reproduces.
    let spec_emits = (trace_emits
        && opts.runs.is_none()
        && stored_state.is_none())
        .then(|| crate::propose_edit::baseline_emits(&mut env, &mut crate::dm::NoHost, sid, seed.unwrap_or(0)))
        .flatten();
    #[allow(clippy::disallowed_methods, reason = "the CLI runs natively")]
    let run_started = std::time::Instant::now();
    let mut run_result = env.run(sid);
    // `--runs n`: the remaining runs, on the same stack, until one fails.
    for _ in 1..opts.runs.unwrap_or(1) {
        if run_result.is_err() {
            break;
        }
        run_result = env.reset_stack(sid).and_then(|()| env.run(sid));
    }
    // A static value that could not be kept is rebuilt on every run, which
    // is correct and slow; say which one.
    for warning in env.take_static_warnings(sid) {
        eprintln!("warning: {warning}");
    }
    // A native a `speculate` call declined to make, once per call site.
    for warning in env.take_runtime_warnings(sid) {
        eprintln!("warning: {warning}");
    }
    let run_elapsed = run_started.elapsed();

    // Read before anything else touches the env, so the values are the ones
    // the run finished (or died) with.
    let observed = observe.then(|| {
        let mut map = env.get_observations_json(pid, sid);
        if opts.vars {
            map.retain(|k, v| !k.starts_with("__") && v.as_str() != Some("<function>"));
        }
        map
    });

    if let Some(path) = record_trace {
        write_trace_to_file(&env, pid, path);
    }

    if profile {
        eprint!("{}", env.profile_report(pid, Some(run_elapsed), 15));
    }

    if effect_audit {
        eprint!("{}", env.effect_audit_report());
    }

    if memo_report {
        eprint!("{}", env.memo_report(sid));
    }

    // A static term that touched a dynamic input fails the run, after the
    // rest of its output (and after the runtime error, if it also raised).
    let static_audit_failed = static_audit_on && {
        let report = env.static_audit_report();
        eprint!("{report}");
        report.has_failures()
    };

    if dup_stats {
        eprintln!("{}", env.dup_stats());
        eprintln!("{}", env.alloc_stats());
    }

    let emits = trace_emits.then(|| {
        let mut report = emit_trace_report(&env, pid);
        if let Some(spec) = &spec_emits {
            merge_spec_emits(&mut report, spec);
        }
        report
    });
    if let Some(report) = &emits
        && !json
    {
        print_emit_trace_text(report);
    }

    // Only a run that finished is saved: one that died stopped partway through
    // its updates, and the file keeps what the last good run left.
    if let Some(state) = &stored_state
        && run_result.is_ok()
    {
        state.save(&env, json, pid, sid);
    }

    // An `expect` that did not hold was recorded and the run carried on:
    // say so now, and fail the command after the rest of its output.
    let expect_failures = env.take_expect_failures(sid);
    for failure in &expect_failures {
        eprintln!("expectation failed: {failure}");
    }

    if json {
        // One JSON document on stdout: a failed run's is its error object,
        // with the reports and the output beside the error.
        let mut obj = match &run_result {
            Err(e) => error_json_value(e, "runtime"),
            Ok(_) => serde_json::json!({}),
        };
        obj["output"] = printed_text(&env.take_output()).into();
        if let Some(map) = observed {
            obj["observations"] = serde_json::Value::Object(map);
        }
        if let Some(mut report) = emits {
            obj["channels"] = report["channels"].take();
        }
        print_json(&obj);
        if run_result.is_err() {
            process::exit(1);
        }
    } else {
        // What the run did, then how it ended.
        if let Some(map) = observed {
            print_observations(&map);
        }
        if let Some(query) = &opts.why {
            println!();
            super::why::print_why(&env, pid, query, opts.why_steps.unwrap_or(super::why::WHY_STEPS), source_input);
        }
        if let Err(e) = run_result {
            eprintln!("{}", crate::cli::error_text(&e));
            print_failure_trace(opts, source, source_input, include_dirs, rng_state, stored_state.as_ref(), &e, run_elapsed);
            process::exit(1);
        }
    }
    if static_audit_failed || !expect_failures.is_empty() {
        process::exit(1);
    }
}

/// Under a runtime error: the values it came from, or how to ask for them.
#[allow(clippy::too_many_arguments, reason = "everything the run was started with")]
fn print_failure_trace(
    opts: &RunOpts,
    source: &str,
    source_input: &SourceInput,
    include_dirs: &[PathBuf],
    rng_state: u64,
    stored: Option<&StoredState>,
    error: &str,
    elapsed: std::time::Duration,
) {
    if opts.error_format != crate::cli::ErrorFormat::Full || opts.why.is_some() {
        return;
    }
    let file = super::why::file_argument(source_input);
    let runs = opts.runs.map(|n| format!(" --runs {n}")).unwrap_or_default();
    let state = opts.state_from.as_ref().map(|f| format!(" --from {f}")).unwrap_or_default();
    let ask = format!("`petal why error{runs}{state} {file}`");
    let answer = (elapsed < crate::why::RERUN_LIMIT)
        .then(|| super::why::explain_failure(opts, source, source_input, include_dirs, rng_state, stored, error))
        .flatten();
    match answer {
        Some(answer) => {
            eprintln!("Where the values came from:");
            eprint!("{}", answer.render("  "));
            if answer.cut {
                eprintln!("  … more: {ask}");
            }
        }
        None => eprintln!("Where the values came from: {ask}"),
    }
}

/// Print the `--report observe` dump: a blank line, a header, and one aligned `name = value` line per observed binding.
///
/// The blank line and header set the dump apart from the program's own output
/// on stdout. Names are sorted so two runs diff cleanly; values are compact
/// JSON, so a string is quoted and cannot be mistaken for a bare name.
fn print_observations(map: &serde_json::Map<String, serde_json::Value>) {
    println!();
    if map.is_empty() {
        println!("Observed values: none.");
        return;
    }
    let mut entries: Vec<(&String, String)> = map
        .iter()
        .map(|(k, v)| (k, serde_json::to_string(v).unwrap_or_default()))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    let width = entries.iter().map(|(k, _)| k.len()).max().unwrap_or(0);
    println!("Observed values ({}):", entries.len());
    for (name, value) in entries {
        println!("  {:<width$} = {}", name, value, width = width);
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

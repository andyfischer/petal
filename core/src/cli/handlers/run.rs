//! `petal run`: running a script, its `--state-storage` file, the `--report observe`
//! dump and the `--report emits` report.

use std::path::PathBuf;
use std::process;

use crate::cli::{RunOpts, SourceInput, die, error_json_value, print_json};
use crate::env::Env;
use crate::program::{Program, ProgramId};
use crate::source_map::ENTRY_FILE;
use crate::stack::StackKey;

use super::{load_checked_or_die, make_env, printed_text, stack_or_die, write_trace_to_file};

pub(in crate::cli) fn handle_run(
    opts: &RunOpts,
    source: &str,
    source_input: &SourceInput,
    include_dirs: &[PathBuf],
) {
    let &RunOpts {
        json,
        trace,
        ir,
        dup_stats,
        profile,
        effect_audit,
        static_audit,
        observe,
        trace_emits,
        seed,
        ..
    } = opts;
    let record_trace = opts.record_trace.as_deref();
    if trace || std::env::var("PETAL_DEBUG").is_ok() {
        unsafe {
            std::env::set_var("PETAL_TRACE", "1");
        }
    }
    let mut env = make_env(include_dirs);
    // `petal run` is the one host whose stdout is the program's: prints go
    // there as they happen (an embedder's `Env` collects them instead).
    // The `observe` and `emits` reports go to stdout too: under `--json` that
    // makes stdout one JSON object, with what the program printed in `output`.
    let json_report = json && (observe || trace_emits);
    env.set_echo(!json_report);
    // Seed before the first run so the whole session replays; the flag wins
    // over PETAL_SEED (which `Env::new` already applied).
    if let Some(seed) = seed {
        env.set_seed(seed);
    }
    match opts.policy {
        Some(policy) => env.set_policy(policy),
        // `petal run` runs the script once and exits, so a memo record made
        // here is never replayed: recording is all cost, and for a recursive
        // program a large one. Unless a policy was asked for by name, the
        // run keeps the rest of the default policy and leaves memoization
        // off. A host that runs a script every frame keeps it on.
        // The same goes for the static-value cache: a value kept for the
        // next run is kept for nothing, and classifying the program to
        // decide what to keep is a cost on every start.
        // `--runs` is a host's frame loop, where both pay their way.
        None if std::env::var_os("PETAL_POLICY").is_none() && opts.runs.is_none() => {
            env.set_policy(env.policy().with_memo(false).with_static_cache(false));
        }
        None => {}
    }
    if record_trace.is_some() {
        env.trace_mut().enable();
    }
    // Enable before the run, not after: observation records writes as they
    // happen, so a buffer switched on afterwards has nothing in it.
    if observe {
        env.observations_mut().enable();
    }
    // Same rule for emit attribution — recording happens at the emit.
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
    // The counters are a runtime switch (off in a release build until asked
    // for), so this has to precede the run.
    if dup_stats {
        env.set_heap_stats(true);
    }
    if effect_audit {
        env.set_effect_audit(true);
    }
    let static_audit_on = static_audit != crate::static_audit::StaticAuditMode::Off;
    if static_audit_on {
        env.set_static_audit(static_audit);
    }
    // A static-only build calls no host native, so the script need not link
    // against this host's: that is the point of it.
    if static_audit == crate::static_audit::StaticAuditMode::StaticOnly {
        env.set_check_only(true);
    }
    let session_state = session_state(opts, json);
    let pid = load_checked_or_die(&mut env, json, ir, source, source_input);
    let sid = stack_or_die(&mut env, json, pid);
    match (opts.state_storage.as_deref(), &session_state) {
        (Some(path), _) => load_state_storage(&mut env, json, pid, sid, path),
        (None, Some(state)) => state.load(&mut env, json, pid, sid),
        // Under `--runs` state does carry, from each run to the next.
        (None, None) if opts.runs.is_none() && !opts.no_state => {
            warn_state_not_stored(&env, pid)
        }
        (None, None) => {}
    }
    // `--report emits` also reports each emit's `EmitKey` and the raw native
    // arguments, from a speculative baseline of the fresh stack (it changes
    // nothing): what `propose-edit` addresses. Only for a single run with
    // no stored state, whose emits the baseline reproduces.
    let spec_emits = (trace_emits
        && opts.runs.is_none()
        && opts.state_storage.is_none()
        && session_state.is_none())
        .then(|| crate::propose_edit::baseline_emits(&mut env, &mut crate::dm::NoHost, sid, seed.unwrap_or(0)))
        .flatten();
    #[allow(clippy::disallowed_methods, reason = "the CLI runs natively")]
    let run_started = std::time::Instant::now();
    let mut run_result = env.run(sid);
    // `--runs n`: the remaining runs, on the same stack, each from the top.
    // The first one that fails ends the session, as it would end a frame.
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

    // Snapshot the observed values now. The map is a snapshot by contract, and
    // reading it here — before anything else touches the env — keeps the
    // reported values the ones the run finished (or died) with.
    let observed = observe.then(|| env.get_observations_json(pid, sid));

    if let Some(path) = record_trace {
        write_trace_to_file(&env, pid, path);
    }

    if profile {
        // Names are resolved here rather than in `VmProfile` because the native
        // table is the `Env`'s, not the profile's.
        let report = env.profile_report(pid, Some(run_elapsed), 15);
        eprint!("{report}");
    }

    if effect_audit {
        eprint!("{}", env.effect_audit_report());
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
    if let Some(path) = opts.state_storage.as_deref()
        && run_result.is_ok()
    {
        save_state_storage(&env, json, pid, sid, path);
    } else if let Some(state) = &session_state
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

    if json_report {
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
        // The dump comes before the error report: the values are what the
        // run *did*, the error is how it ended. Reading them in that order
        // is reading the program's story forward.
        if let Some(map) = observed {
            print_observations(&map);
        }
        if let Err(e) = run_result {
            die(json, &e, "runtime");
        }
    }
    if static_audit_failed || !expect_failures.is_empty() {
        process::exit(1);
    }
}

/// `petal run` without `--state-storage`, on a script that declares `state`:
/// say on stderr that it will not carry over. Every other host of a Petal
/// script (petal-sdl, garden) keeps `state` from frame to frame, and the guides
/// introduce it as "1 on the first run, 2 on the second" — which, from the
/// command line, is only true with a storage file.
fn warn_state_not_stored(env: &Env, pid: ProgramId) {
    let names = env.declared_state_names(pid);
    if names.is_empty() {
        return;
    }
    eprintln!(
        "warning: this script declares `state` ({}), and 'petal run' does not keep state \
         between runs: every run starts from the initial values. Re-run with \
         --state-storage <file> to save state to a file and load it on the next run.",
        crate::env::state_name_list(&names)
    );
}

/// The session state a run loads and saves: under an active session (and
/// without `--state-storage`, which names a file instead, or `--no-state`),
/// the one `--state` names. `--state` with no session is refused.
fn session_state(opts: &RunOpts, json: bool) -> Option<SessionState> {
    let session = crate::cli::session::active();
    if session.is_none() && opts.state_name.is_some() {
        die(
            json,
            "--state names a state kept in a session; run in one with --session <name> or \
             PETAL_SESSION, or use --state-storage <file>",
            "state-storage",
        );
    }
    if opts.state_storage.is_some() || opts.no_state {
        return None;
    }
    Some(SessionState {
        session: session?,
        key: opts
            .state_name
            .clone()
            .unwrap_or_else(|| crate::cli::session::DEFAULT_STATE.to_string()),
        frozen: std::cell::Cell::new(false),
    })
}

/// A session's named state, for one run (see [`session_state`]).
struct SessionState {
    session: std::sync::Arc<dyn crate::cli::session::ActiveSession>,
    key: String,
    /// Set by [`load`](Self::load): a frozen state is replayed, never saved.
    frozen: std::cell::Cell<bool>,
}

impl SessionState {
    fn label(&self) -> String {
        format!("session state '{}'", self.key)
    }

    fn load(&self, env: &mut Env, json: bool, pid: ProgramId, sid: StackKey) {
        let label = self.label();
        match self.session.load_state(&self.key) {
            Ok(None) => {}
            Ok(Some((bytes, frozen))) => {
                self.frozen.set(frozen);
                let text = String::from_utf8_lossy(&bytes);
                let advice = format!(
                    "Replace it with 'petal session state save {0}', or remove it with \
                     'petal session state rm {0}' to start from the script's initial values.",
                    self.key
                );
                load_state_text(env, json, pid, sid, &label, &advice, &text);
            }
            Err(e) => die(json, &format!("Cannot load {label}: {e}"), "state-storage"),
        }
    }

    fn save(&self, env: &Env, json: bool, pid: ProgramId, sid: StackKey) {
        // A script with no `state` has nothing to keep; storing an empty
        // document would only bump the session's rev on every run.
        if env.declared_state_names(pid).is_empty() {
            return;
        }
        if self.frozen.get() {
            eprintln!("{} is frozen: the run replayed it and it was not saved", self.label());
            return;
        }
        let Some(text) = state_document(env, pid, sid) else {
            return;
        };
        if let Err(e) = self.session.save_state(&self.key, text.as_bytes()) {
            die(json, &format!("Cannot save {}: {e}", self.label()), "state-storage");
        }
    }
}

/// `--state-storage <file>`, before the run: put the file's state into the
/// stack. A file that does not exist yet, or is empty, is a first run. One that
/// cannot be used ends the command before the script runs, so a bad file is
/// never run past and then overwritten.
fn load_state_storage(env: &mut Env, json: bool, pid: ProgramId, sid: StackKey, path: &str) {
    let fail = |why: String| -> ! {
        die(
            json,
            &format!(
                "Cannot load state storage '{path}': {why}. Use a different file, or delete \
                 this one to start from the script's initial values."
            ),
            "state-storage",
        )
    };
    let text = match crate::source_fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => fail(format!("it cannot be read ({e})")),
    };
    let label = format!("state storage '{path}'");
    load_state_text(env, json, pid, sid, &label, FILE_ADVICE, &text);
}

const FILE_ADVICE: &str =
    "Use a different file, or delete this one to start from the script's initial values.";

/// Put a state document (`label` names where it came from) into the stack.
/// Empty text is a first run. One that cannot be used ends the command with
/// `advice`.
fn load_state_text(
    env: &mut Env,
    json: bool,
    pid: ProgramId,
    sid: StackKey,
    label: &str,
    advice: &str,
    text: &str,
) {
    let fail = |why: String| -> ! {
        die(json, &format!("Cannot load {label}: {why}. {advice}"), "state-storage")
    };
    if text.trim().is_empty() {
        return;
    }
    let document: serde_json::Value = match serde_json::from_str(text) {
        Ok(document) => document,
        Err(e) => fail(format!("it is not valid JSON ({e})")),
    };
    match env.load_state_storage(pid, sid, &document) {
        Ok(load) => {
            if !load.dropped.is_empty() {
                eprintln!(
                    "warning: {label} holds state this script does not declare \
                     ({}); it is not loaded and will be removed from the file.",
                    crate::env::state_name_list(&load.dropped)
                );
            }
        }
        Err(e) => fail(e),
    }
}

/// `--state-storage <file>`, after a run that finished: write every state slot
/// back, creating the file. A value JSON cannot hold (a function, a host
/// handle) is warned about and left out, so its `state` starts from its initial
/// value next run.
fn save_state_storage(env: &Env, json: bool, pid: ProgramId, sid: StackKey, path: &str) {
    let Some(text) = state_document(env, pid, sid) else {
        return;
    };
    let why = crate::source_fs::EditReason::new("run --state-storage", "save state after a run");
    if let Err(e) = crate::source_fs::write(path, text, &why) {
        die(
            json,
            &format!("Cannot write state storage '{path}': {e}"),
            "state-storage",
        );
    }
}

/// The stack's state as the JSON document state storage holds, warning
/// about each value that cannot be kept.
fn state_document(env: &Env, pid: ProgramId, sid: StackKey) -> Option<String> {
    let save = env.save_state_storage(pid, sid);
    for (name, what) in &save.skipped {
        eprintln!(
            "warning: state `{name}` holds {what}, which cannot be saved to state storage; it \
             will start from its initial value on the next run."
        );
    }
    let mut text = serde_json::to_string_pretty(&save.document).ok()?;
    text.push('\n');
    Some(text)
}

/// Print the `--report observe` dump: a blank
/// line, a header, and one aligned `name = value` line per observed binding.
///
/// The blank line and header matter — the dump shares stdout with whatever the
/// program itself printed, and an unheralded list of assignments would read as
/// more program output. Names are sorted so two runs of the same program diff
/// cleanly; values are compact JSON, so a string is quoted and cannot be
/// mistaken for a bare name.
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

/// Build the `--report emits` report: for every channel the run emitted into,
/// each value with its resolved attribution — the frame `pick_frame` chose,
/// the callee name, the call span, and per-argument edit info. This is the
/// "observe" half of the direct-manipulation protocol
/// (docs/features/direct-manipulation.md); `propose-edit` is the "act" half, and the
/// `emit` indices in this report are what it addresses.
fn emit_trace_report(env: &Env, pid: ProgramId) -> serde_json::Value {
    use crate::provenance::{self, CallSite};

    let Some(program) = env.get_program(pid) else {
        return serde_json::json!({ "channels": {} });
    };
    let mut channels = serde_json::Map::new();
    for sym in env.output_channels() {
        let name = env.symbol_name(sym).unwrap_or("<unnamed>").to_string();
        let values = env.output_buffer(sym);
        let origins = env.output_origins(sym);
        let emits: Vec<serde_json::Value> = values
            .iter()
            .enumerate()
            .map(|(i, value)| {
                let mut entry = serde_json::json!({
                    "index": i,
                    "value": crate::value::value_to_json_lossy(value, env.heap()),
                });
                // Origins are index-aligned with values; a run with tracing
                // off (or an emit with nothing to attribute) reports the value
                // alone, which is a legitimate answer.
                let site = origins
                    .get(i)
                    .and_then(|o| provenance::pick_frame(program, &o.chain, ENTRY_FILE))
                    .and_then(|term| CallSite::resolve(program, term));
                if let Some(site) = site {
                    entry["term"] = serde_json::json!(site.term.0);
                    entry["callee"] = serde_json::json!(site.callee);
                    entry["span"] = span_json(&site.span);
                    entry["args"] = serde_json::Value::Array(
                        site.args
                            .iter()
                            .map(|a| arg_site_json(program, a))
                            .collect(),
                    );
                }
                entry
            })
            .collect();
        channels.insert(name, serde_json::Value::Array(emits));
    }
    serde_json::json!({ "channels": channels })
}

/// Add `key` and `native_args` from the speculative baseline to each emit of
/// the `--report emits` report, channel by channel, when the baseline emitted
/// as many values on that channel as the run did (otherwise the indices
/// might not name the same emits, and the channel is left as it was).
fn merge_spec_emits(report: &mut serde_json::Value, spec: &[(String, serde_json::Value)]) {
    let Some(channels) = report.get_mut("channels").and_then(|c| c.as_object_mut()) else {
        return;
    };
    for (name, emits) in channels.iter_mut() {
        let Some(emits) = emits.as_array_mut() else { continue };
        let ours: Vec<&serde_json::Value> = spec.iter().filter(|(n, _)| n == name).map(|(_, e)| e).collect();
        if ours.len() != emits.len() {
            continue;
        }
        for (e, s) in emits.iter_mut().zip(ours) {
            e["key"] = s["key"].clone();
            e["native_args"] = s["native_args"].clone();
        }
    }
}

/// One argument of a resolved call, as the report's JSON: where it is written,
/// how editable it is, and where an edit would land.
fn arg_site_json(program: &Program, arg: &crate::provenance::ArgSite) -> serde_json::Value {
    use crate::provenance::ArgKind;
    serde_json::json!({
        "index": arg.index,
        "kind": match arg.kind {
            ArgKind::Literal => "literal",
            ArgKind::Binding => "binding",
            ArgKind::Computed => "computed",
        },
        "value": arg.value.as_ref().map(static_value_json),
        "span": span_json(&arg.span),
        "editable_span": span_json(&arg.editable_span(program)),
    })
}

/// A `SourceSpan` as JSON (`null` for an unmapped one): 1-based line/column
/// plus char offsets, both ends.
pub(super) fn span_json(span: &Option<crate::source_map::SourceSpan>) -> serde_json::Value {
    match span {
        Some(s) => serde_json::json!({
            "start": { "line": s.start.line, "column": s.start.column, "offset": s.start.offset },
            "end": { "line": s.end.line, "column": s.end.column, "offset": s.end.offset },
        }),
        None => serde_json::Value::Null,
    }
}

/// A scalar `StaticValue` as a JSON value; composites render as source text.
fn static_value_json(v: &crate::static_value::StaticValue) -> serde_json::Value {
    use crate::static_value::StaticValue;
    match v {
        StaticValue::Str(s) => serde_json::json!(s),
        StaticValue::Int(n) => serde_json::json!(n),
        StaticValue::Float(f) => serde_json::json!(f),
        StaticValue::Bool(b) => serde_json::json!(b),
        StaticValue::Nil => serde_json::Value::Null,
        other => serde_json::json!(other.to_source()),
    }
}

/// Human-readable `--report emits` output: a header per channel, one line per
/// emit with its callee and line, and an indented line per editable argument.
fn print_emit_trace_text(report: &serde_json::Value) {
    let empty = serde_json::Map::new();
    let channels = report
        .get("channels")
        .and_then(|c| c.as_object())
        .unwrap_or(&empty);
    println!();
    if channels.is_empty() {
        println!("Emitted values: none.");
        return;
    }
    for (name, emits) in channels {
        let emits = emits.as_array().map(Vec::as_slice).unwrap_or(&[]);
        println!(
            "Channel '{}' ({} emit{}):",
            name,
            emits.len(),
            if emits.len() == 1 { "" } else { "s" }
        );
        for e in emits {
            let idx = e.get("index").and_then(|v| v.as_u64()).unwrap_or(0);
            let callee = e
                .get("callee")
                .and_then(|v| v.as_str())
                .unwrap_or("<unattributed>");
            let line = e
                .pointer("/span/start/line")
                .and_then(|v| v.as_u64())
                .map(|l| format!(" [line {}]", l))
                .unwrap_or_default();
            let value = e.get("value").map(|v| v.to_string()).unwrap_or_default();
            println!("  [{}] {}{} <- {}", idx, callee, line, value);
            if let Some(raw) = e.get("native_args").and_then(|v| v.as_array()) {
                let raw: Vec<String> = raw.iter().map(|v| v.to_string()).collect();
                println!("      native args: [{}]", raw.join(", "));
            }
            for a in e
                .get("args")
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
            {
                let ai = a.get("index").and_then(|v| v.as_u64()).unwrap_or(0);
                let kind = a.get("kind").and_then(|v| v.as_str()).unwrap_or("?");
                let av = a.get("value").filter(|v| !v.is_null());
                let at = a
                    .pointer("/editable_span/start/line")
                    .and_then(|v| v.as_u64())
                    .map(|l| format!(" (edit line {})", l))
                    .unwrap_or_default();
                match av {
                    Some(v) => println!("      arg {}: {} = {}{}", ai, kind, v, at),
                    None => println!("      arg {}: {}", ai, kind),
                }
            }
        }
    }
}

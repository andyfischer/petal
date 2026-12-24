//! `petal why`, and the trace `petal run` adds to an error.

use std::path::PathBuf;
use std::process;

use crate::cli::{RunOpts, SourceInput, die, print_json};
use crate::env::Env;
use crate::program::{Program, ProgramId, base_fn_name};
use crate::why::{Answer, FAILURE_STEPS, Why, repeatable, trace_for_why};

use super::run_state::StoredState;
use super::{load_into, make_env, source_origin};

/// How many steps `petal why` prints, unless `--steps` says otherwise.
pub(in crate::cli) const WHY_STEPS: usize = 40;
/// Whether `query` names something in the program. Anything else is taken as
/// text the program prints.
fn names_something(program: &Program, query: &str) -> bool {
    let name = query.rsplit('.').next().unwrap_or(query);
    query == "error"
        || query.rsplit_once(':').is_some_and(|(f, l)| f.ends_with(".ptl") && l.parse::<u32>().is_ok())
        || program.named_terms().iter().any(|n| n == name)
        || program.functions.iter().any(|f| {
            f.name.as_deref().map(base_fn_name) == Some(name) || f.params.iter().any(|p| p == name)
        })
}

/// How the answer names the entry file.
pub(super) fn entry_name(input: &SourceInput) -> String {
    match source_origin(input) {
        Some(p) => p.file_name().map_or_else(|| "main".into(), |n| n.to_string_lossy().into_owned()),
        None => "<code>".to_string(),
    }
}

/// The file as a suggested command writes it.
pub(super) fn file_argument(input: &SourceInput) -> String {
    match input {
        SourceInput::File(p) => p.clone(),
        SourceInput::Inline(_) => "-e '<code>'".to_string(),
    }
}

/// Print the answer to `--why <query>` about the run `env` just traced.
/// Ends the process when nothing matches.
pub(super) fn print_why(env: &Env, pid: ProgramId, query: &str, steps: usize, input: &SourceInput) {
    let answer = answer_or_die(env, pid, query, steps, false, input);
    print!("{}", answer.render(""));
    if answer.cut {
        println!("… cut at {steps} steps; `--steps {}` shows more", steps * 4);
    }
    if env.trace().dropped() > 0 {
        eprintln!("note: the run was too long to trace whole; only its last part was searched");
    }
}

pub(super) fn answer_or_die(
    env: &Env,
    pid: ProgramId,
    query: &str,
    steps: usize,
    json: bool,
    input: &SourceInput,
) -> Answer {
    let program = env.get_program(pid).expect("program");
    let why = Why::new(program, env.heap(), env.trace(), &entry_name(input));
    why.ask(query, steps).unwrap_or_else(|| {
        let file = file_argument(input);
        let mut message = format!("Nothing in this run matches '{query}'.");
        let names = near_names(program, query);
        if !names.is_empty() {
            message.push_str(&format!(" Names like it: {}.", names.join(", ")));
        }
        message.push_str(&format!(
            "\nAsk about a name (`petal why total {file}`), a name in a function (`petal why \
             pay.rate {file}`), a line (`petal why {}:12 {file}`) or text the program printed \
             (`petal why \"Total 950\" {file}`).",
            entry_name(input)
        ));
        die(json, &message, "why")
    })
}

fn near_names(program: &Program, query: &str) -> Vec<String> {
    let wanted = query.rsplit('.').next().unwrap_or(query).to_lowercase();
    let mut names = program.named_terms();
    names.retain(|n| {
        let n = n.to_lowercase();
        !n.starts_with("__") && wanted.len() > 1 && (n.contains(&wanted) || (n.len() > 2 && wanted.contains(&n)))
    });
    names.truncate(6);
    names
}

/// The trace to print under a run's error: the program is run again with
/// tracing on, quietly, and only when that repeats the failure and does
/// nothing outside the program. `None` when it can't be had.
pub(super) fn explain_failure(
    opts: &RunOpts,
    source: &str,
    input: &SourceInput,
    include_dirs: &[PathBuf],
    rng_state: u64,
    stored: Option<&StoredState>,
    error: &str,
) -> Option<Answer> {
    if opts.ir {
        return None;
    }
    let mut env = make_env(include_dirs);
    env.set_rng_state(rng_state);
    trace_for_why(&mut env);
    let pid = load_into(&mut env, source, input).ok()?;
    if !repeatable(&env, pid) {
        return None;
    }
    let sid = env.create_stack(pid).ok()?;
    if let Some(state) = stored {
        state.load(&mut env, false, pid, sid);
    }
    let mut result = env.run(sid);
    for _ in 1..opts.runs.unwrap_or(1) {
        if result.is_err() {
            break;
        }
        result = env.reset_stack(sid).and_then(|()| env.run(sid));
    }
    if result.err().as_deref() != Some(error) {
        return None;
    }
    let failure = env.trace().failure()?;
    let program = env.get_program(pid)?;
    let why = Why::new(program, env.heap(), env.trace(), &entry_name(input));
    Some(why.failure(failure, FAILURE_STEPS)).filter(|a| !a.nodes.is_empty())
}

/// `petal why <query> <file>`: run the program quietly and answer. The options
/// are `petal run`'s, so the run asked about is the run that was seen.
pub(in crate::cli) fn handle_why(
    opts: &RunOpts,
    query: &str,
    source: &str,
    input: &SourceInput,
    include_dirs: &[PathBuf],
) {
    let json = opts.json;
    let mut env = make_env(include_dirs);
    if let Some(seed) = opts.seed {
        env.set_seed(seed);
    }
    trace_for_why(&mut env);
    let stored = StoredState::from_run_opts(opts);
    let pid = super::load_checked_or_die(&mut env, json, opts.ir, source, input);
    if !names_something(env.get_program(pid).expect("program"), query) {
        env.trace_mut().stop_after_print(query);
    }
    let sid = super::stack_or_die(&mut env, json, pid);
    if let Some(state) = &stored {
        state.load(&mut env, json, pid, sid);
    }
    let mut result = env.run(sid);
    for _ in 1..opts.runs.unwrap_or(1) {
        if result.is_err() {
            break;
        }
        result = env.reset_stack(sid).and_then(|()| env.run(sid));
    }
    // A run that failed still has every value up to the failure.
    if let Err(e) = &result
        && query != "error"
    {
        eprintln!("note: the run failed: {}", e.lines().next().unwrap_or_default());
    }
    if query == "error" && result.is_ok() {
        die(json, "The run did not fail, so there is no error to explain.", "why");
    }
    let steps = opts.why_steps.unwrap_or(WHY_STEPS);
    if json {
        let answer = answer_or_die(&env, pid, query, steps, true, input);
        print_json(&answer.to_json());
    } else {
        print_why(&env, pid, query, steps, input);
    }
    if stored.is_some_and(|s| s.saves()) {
        eprintln!("note: `petal why` does not save state");
    }
    process::exit(0);
}

//! `petal solve` and `petal propose-edit`, its old name: the goal half of
//! direct manipulation.

use std::path::PathBuf;

use crate::cli::{ProposeEditOpts, SourceInput, die, print_json};
use crate::env::Env;
use crate::source_map::ENTRY_FILE;
use crate::stack::StackKey;

use super::emits::span_json;
use super::{load_checked_or_die, make_env, source_origin, stack_or_die};

/// `petal propose-edit` — the goal half of direct manipulation: run the
/// program with emit tracing, pick the call that produced the addressed emit,
/// and propose source edits that make each addressed argument evaluate to its
/// requested value. Several `--arg`/`--to` pairs form a batch resolved
/// consistently. See docs/features/direct-manipulation.md for the protocol.
pub(in crate::cli) fn handle_propose_edit(
    opts: &ProposeEditOpts,
    source: &str,
    source_input: &SourceInput,
    include_dirs: &[PathBuf],
) {
    use crate::direct_manipulation::{
        ManipulationGoal, VarPolicy, apply_edits, propose_edits_batch,
    };
    use crate::provenance;

    if let Some(v2) = &opts.v2 {
        return handle_propose_edit_v2(v2, source, source_input, include_dirs);
    }
    let &ProposeEditOpts {
        json,
        emit,
        apply,
        ref channel,
        ref goals,
        ref configurable,
        ref pinned,
        v2: _,
    } = opts;
    let mut env = make_env(include_dirs);
    // The program's prints come out ahead of the proposals, as under `petal run`.
    env.set_echo(true);
    env.enable_emit_trace(true);
    // The per-term trace supplies the values the arithmetic solver inverts
    // against; without it only statically-known siblings can be used.
    env.trace_mut().enable();
    let pid = load_checked_or_die(&mut env, json, false, source, source_input);
    let sid = stack_or_die(&mut env, json, pid);
    if let Err(e) = env.run(sid) {
        die(json, &e, "runtime");
    }

    let sym = env.intern_symbol(channel);
    let origins = env.output_origins(sym);
    if origins.is_empty() {
        let known: Vec<String> = env
            .output_channels()
            .iter()
            .filter_map(|&s| env.symbol_name(s).map(str::to_string))
            .collect();
        die(
            json,
            &format!(
                "channel '{}' recorded no emits; channels with emits: {}",
                channel,
                if known.is_empty() {
                    "none".to_string()
                } else {
                    known.join(", ")
                }
            ),
            "goal",
        );
    }
    let Some(origin) = origins.get(emit) else {
        die(
            json,
            &format!(
                "channel '{}' has {} emit(s), no index {}",
                channel,
                origins.len(),
                emit
            ),
            "goal",
        );
    };

    let program = env.get_program(pid).expect("program");
    let Some(term) = provenance::pick_frame(program, &origin.chain, ENTRY_FILE) else {
        die(json, "the emit carries no attributable call chain", "goal");
    };

    let manipulation_goals: Vec<ManipulationGoal> = goals
        .iter()
        .map(|(arg_index, to)| ManipulationGoal {
            term,
            arg_index: *arg_index,
            new_value: crate::propose_edit::parse_goal_value(to),
        })
        .collect();
    let mut policy = std::collections::HashMap::new();
    for name in pinned {
        policy.insert(name.clone(), VarPolicy::Static);
    }
    // Configurable wins on conflict: naming a variable both ways means the
    // caller most recently decided to tune it.
    for name in configurable {
        policy.insert(name.clone(), VarPolicy::Configurable);
    }

    let per_goal =
        match propose_edits_batch(program, &manipulation_goals, Some(env.trace()), &policy) {
            Ok(ps) => ps,
            Err(e) => die(json, &e.message, "goal"),
        };

    let applied = if apply {
        // Every goal has to be narrowed to exactly one proposal — ambiguity
        // is the caller's to resolve, and a refused goal has nothing to write.
        let mut chosen = Vec::new();
        for ((arg_index, _), ps) in goals.iter().zip(&per_goal) {
            match &ps[..] {
                [p] => chosen.push(p.edit.clone()),
                [] => die(
                    json,
                    &format!("--arg {} has no proposal to apply", arg_index),
                    "apply",
                ),
                _ => die(
                    json,
                    &format!(
                        "--arg {} still has {} proposals; narrow with --configurable / --static before --apply",
                        arg_index,
                        ps.len()
                    ),
                    "apply",
                ),
            }
        }
        let Some(path) = source_origin(source_input) else {
            die(
                json,
                "--apply needs a file path (not inline code or stdin)",
                "apply",
            );
        };
        let edited = match apply_edits(source, &chosen) {
            Ok(s) => s,
            Err(e) => die(json, &e.message, "apply"),
        };
        let why = crate::source_fs::EditReason::new("propose-edit --apply", "apply the chosen edit");
        if let Err(e) = crate::source_fs::write(&path, &edited, &why) {
            die(
                json,
                &format!("writing '{}': {}", path.display(), e),
                "apply",
            );
        }
        true
    } else {
        false
    };

    let proposals_json =
        |ps: &[crate::direct_manipulation::EditProposal]| -> Vec<serde_json::Value> {
            ps.iter()
                .map(|p| {
                    serde_json::json!({
                        "description": p.description,
                        "variable": p.variable,
                        "shared": p.shared,
                        "config": p.config,
                        "span": span_json(&Some(p.edit.span)),
                        "new_text": p.edit.new_text,
                    })
                })
                .collect()
        };

    if json {
        let goals_json: Vec<serde_json::Value> = goals
            .iter()
            .zip(&per_goal)
            .map(|((arg_index, to), ps)| {
                serde_json::json!({
                    "arg": arg_index,
                    "goal": to,
                    "proposals": proposals_json(ps),
                })
            })
            .collect();
        let mut out = serde_json::json!({
            "channel": channel,
            "emit": emit,
            "goals": goals_json,
            "applied": applied,
        });
        // A single goal also reports through the original flat keys, so
        // existing harnesses keep parsing.
        if let ([(arg_index, to)], [ps]) = (goals.as_slice(), &per_goal[..]) {
            out["arg"] = serde_json::json!(arg_index);
            out["goal"] = serde_json::json!(to);
            out["proposals"] = serde_json::Value::Array(proposals_json(ps));
        }
        print_json(&out);
        return;
    }

    let multi = goals.len() > 1;
    let mut any_ambiguous = false;
    for ((arg_index, to), ps) in goals.iter().zip(&per_goal) {
        if multi {
            println!("goal: arg {} -> {}", arg_index, to);
        }
        let indent = if multi { "  " } else { "" };
        if ps.is_empty() {
            println!(
                "{indent}No edit can satisfy this goal: the argument does not trace to editable text."
            );
            continue;
        }
        println!(
            "{indent}{} proposal{}:",
            ps.len(),
            if ps.len() == 1 { "" } else { "s" }
        );
        for (i, p) in ps.iter().enumerate() {
            let shared = if p.shared {
                "  [shared: other code reads this]"
            } else {
                ""
            };
            println!("{indent}  {}. {}{}", i + 1, p.description, shared);
        }
        any_ambiguous |= ps.len() > 1;
    }
    if applied {
        println!("Applied.");
    } else if any_ambiguous {
        println!("Narrow with --configurable <var> / --static <var>, or apply one by hand.");
    }
}

/// `petal propose-edit` (the default engine): direct manipulation on a fresh stack. The
/// seed is pinned (`--seed`, else `PETAL_SEED`, else 0) and echoed, so the
/// emit indices agree with `petal run --report emits --seed N`.
fn handle_propose_edit_v2(
    opts: &crate::propose_edit::V2Opts,
    source: &str,
    source_input: &SourceInput,
    include_dirs: &[PathBuf],
) {
    let json = opts.json;
    let mut env = make_env(include_dirs);
    env.set_seed(crate::propose_edit::effective_seed(opts.seed));
    let pid = load_checked_or_die(&mut env, json, false, source, source_input);
    let sid = stack_or_die(&mut env, json, pid);
    // `--frames N`: run N frames for real first, each from the top with
    // `state` carrying (as `run --runs N` does), so a goal can address a
    // value that lives in state. The checkpoint is the stack ready to run
    // frame N + 1, whose speculative runs see the state frozen as frame N
    // left it. The script's prints are not echoed (`make_env` leaves echo
    // off): stdout is the report.
    if opts.frames > 0 {
        for frame in 0..opts.frames {
            let ran = if frame == 0 { env.run(sid) } else { env.reset_stack(sid).and_then(|()| env.run(sid)) };
            if let Err(e) = ran {
                die(json, &format!("frame {} of --frames {}: {e}", frame + 1, opts.frames), "runtime");
            }
        }
        if let Err(e) = env.reset_stack(sid) {
            die(json, &e, "runtime");
        }
    }
    let entry = source_origin(source_input);
    if opts.solve && opts.goals.is_empty() && opts.wants.is_empty() {
        return list_names(opts, &mut env, sid, entry);
    }
    let report = match crate::propose_edit::propose(&mut env, &mut crate::dm::NoHost, pid, sid, opts, entry) {
        Ok(report) => report,
        Err(e) => die(json, &e.message, e.phase),
    };
    if json {
        print_json(&report);
    } else if opts.solve {
        crate::propose_edit::print_solve(&report, &this_command());
    } else {
        crate::propose_edit::print_text(&report);
    }
    if opts.solve && !crate::propose_edit::reached(&report) {
        std::process::exit(1);
    }
}

/// `petal solve main.ptl`: what a goal can name.
fn list_names(opts: &crate::propose_edit::V2Opts, env: &mut Env, sid: StackKey, entry: Option<PathBuf>) {
    let listed = match crate::propose_edit::list_names(env, &mut crate::dm::NoHost, sid, opts.seed, entry) {
        Ok(l) => l,
        Err(e) => die(opts.json, &e.message, e.phase),
    };
    if opts.json {
        return print_json(&listed);
    }
    println!("Say what the output should be with --want. What it names now:");
    for n in listed["names"].as_array().into_iter().flatten() {
        let text = |k: &str| n[k].as_str().unwrap_or("").to_string();
        println!("  {}: {}  ({})", text("name"), text("fields"), text("place"));
    }
    for c in listed["channels"].as_array().into_iter().flatten() {
        println!("  {}[N]: {} record(s)", c["channel"].as_str().unwrap_or("?"), c["records"]);
    }
    println!("{}", listed["hint"].as_str().unwrap_or(""));
}

/// The command line this process was started with, less `--apply` and
/// `--pick`, quoted for a shell.
fn this_command() -> String {
    let mut words = vec!["petal".to_string()];
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--apply" => {}
            "--pick" => {
                args.next();
            }
            _ if a.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=,+".contains(c)) && !a.is_empty() => words.push(a),
            _ if a.contains(['"', '$', '`', '\\', '!']) => words.push(format!("'{}'", a.replace('\'', "'\\''"))),
            _ => words.push(format!("\"{a}\"")),
        }
    }
    words.join(" ")
}

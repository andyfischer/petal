//! CLI golden tests for `petal propose-edit` (direct manipulation,
//! docs/internals/direct-manipulation-design.md §4.2).
//!
//! These shell out to the built `petal` binary. They freeze the `--json`
//! shape (the key sets of the report, its goals, alternatives, changes,
//! edits, collateral, candidates and diagnostics), because the study
//! harness and the MCP server read it: a new field means adding its key
//! here, a renamed one is a break. They also cover the `--explain` text,
//! `--apply --pick` writing the file, the v1 output under `--v1` (unchanged),
//! the engine selection rules (the current engine by default, the legacy
//! one only with `--v1`; `--v2` is an unknown flag), and the `key` /
//! `native_args` that `run --report emits` gained.

mod common;

use std::collections::BTreeSet;
use std::path::PathBuf;

use serde_json::Value;

/// `place(i)` computes a position through a helper; v1 cannot see into it.
const HELPER: &str = "\
import io
let gap = tunable(30.0)
fn place(i)
  return 20 + i * gap
end
for i in range(0, 4) do
  push_output(symbol(\"shapes\"), place(i))
end
";

/// The v1 example of docs/features/direct-manipulation.md.
const V1_SKETCH: &str = "\
import io
let offset = 10
let x = 20
push_output(symbol(\"shapes\"), x + offset)
push_output(symbol(\"shapes\"), \"label\")
";

/// A fresh scratch file holding `src`.
fn scratch(name: &str, src: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("petal-cli-dm-v2-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{name}.ptl"));
    std::fs::write(&path, src).unwrap();
    path
}

fn run(args: &[&str]) -> (String, String, bool) {
    let out = common::petal().args(args).output().expect("runs petal");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.success(),
    )
}

fn run_json(args: &[&str]) -> Value {
    let (stdout, stderr, ok) = run(args);
    assert!(ok, "petal {args:?} failed\nstdout:\n{stdout}\nstderr:\n{stderr}");
    serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("not JSON ({e}):\n{stdout}"))
}

fn keys(v: &Value) -> BTreeSet<String> {
    v.as_object().unwrap_or_else(|| panic!("not an object: {v}")).keys().cloned().collect()
}

fn set(ks: &[&str]) -> BTreeSet<String> {
    ks.iter().map(|k| k.to_string()).collect()
}

fn helper_json(extra: &[&str]) -> Value {
    let path = scratch("helper", HELPER);
    let p = path.to_str().unwrap();
    let mut args = vec!["propose-edit", "--json", "--channel", "shapes", "--emit", "2", "--native-arg", "1", "--by", "25"];
    args.extend_from_slice(extra);
    args.push(p);
    run_json(&args)
}

#[test]
fn json_shape_is_frozen() {
    let r = helper_json(&["--explain"]);
    assert_eq!(
        keys(&r),
        set(&[
            "engine", "policy", "seed", "frames", "collateral_weights", "goals", "alternatives", "candidates",
            "diagnostics", "explain", "applied",
        ])
    );
    assert_eq!(r["collateral_weights"], serde_json::json!({}));
    assert_eq!(r["engine"], "v2");
    assert_eq!(r["policy"], "ranked");
    assert_eq!(r["seed"], 0);
    assert!(r["applied"].is_null());

    let g = &r["goals"][0];
    assert_eq!(
        keys(g),
        set(&[
            "channel", "emit", "kind", "index", "path", "key", "callee", "line", "to", "by", "at_most", "at_least",
            "within", "baseline", "target", "tolerance", "holds_at_baseline",
        ])
    );
    assert_eq!(g["kind"], "native_arg");
    assert_eq!(g["baseline"], 80.0);
    assert_eq!(g["target"], 105.0);
    assert_eq!(keys(&g["key"]), set(&["chain_hash", "path_hash", "occurrence"]));

    let alts = r["alternatives"].as_array().unwrap();
    assert!(!alts.is_empty());
    let a = &alts[0];
    assert_eq!(
        keys(a),
        set(&[
            "rank", "engine", "verified", "description", "kind", "score", "score_parts", "max_error", "misses",
            "achieved", "predicted", "iterations", "config_only", "stateful", "regime_changed",
            "rng_order_changed", "rng_difference", "changes", "edits", "collateral", "rejections",
        ])
    );
    assert_eq!(
        keys(&a["score_parts"]),
        set(&["edit", "collateral", "count", "respelled", "regime", "rng", "error"])
    );
    assert_eq!(keys(&a["collateral"]), set(&["norm", "items"]));
    let item = &a["collateral"]["items"][0];
    assert_eq!(
        keys(item),
        set(&["channel", "callee", "line", "max_move", "key", "emit", "arg", "path", "moved", "label", "weight"])
    );
    assert_eq!(item["weight"], 1.0);

    // The top alternative: the config literal, through the helper.
    assert_eq!(a["rank"], 1);
    assert_eq!(a["verified"], true);
    assert_eq!(a["config_only"], true);
    let c = &a["changes"][0];
    assert_eq!(
        keys(c),
        set(&[
            "term", "file", "path", "line", "span", "binding", "function", "site", "config", "old", "new",
            "old_text", "new_text", "respelled",
        ])
    );
    assert_eq!(c["binding"], "gap");
    assert_eq!(c["old_text"], "30.0");
    assert_eq!(c["new_text"], "42.5");
    assert_eq!(c["line"], 2);
    assert_eq!(keys(&c["span"]), set(&["file", "start", "end"]));
    let e = &a["edits"][0];
    assert_eq!(keys(e), set(&["file", "path", "span", "new_text"]));
    assert_eq!(e["new_text"], "42.5");
    assert_eq!(a["achieved"][0], 105.0);

    // The helper's own literal is the runner-up.
    assert!(
        alts.iter().any(|a| a["verified"] == true && a["changes"][0]["function"] == "place"),
        "no verified alternative edits the helper: {alts:#?}"
    );

    let cand = &r["candidates"][0];
    assert_eq!(
        keys(cand),
        set(&[
            "term", "file", "line", "span", "value", "is_int", "binding", "function", "site", "config", "hint", "origin",
            "distance", "focus", "in_goal_frame", "flags", "loaded", "eligible", "ineligible_reason", "quality", "column",
            "weight", "clock_coupled",
        ])
    );
    assert_eq!(
        keys(&cand["flags"]),
        set(&["through_var", "through_state", "state_init", "through_rng", "structural", "hint_bound", "through_const"])
    );
    assert_eq!(
        keys(&r["diagnostics"]),
        set(&[
            "runs", "wall_ms", "suppressed", "budget_exhausted", "stopped_by", "max_runs", "max_wall_ms", "warnings",
            "discovered", "eligible", "screened", "measured", "truncated", "subsets_predicted", "subsets_verified",
            "rejected_runs", "rejections",
        ])
    );
    assert!(r["diagnostics"]["runs"].as_u64().unwrap() > 0);
    assert!(r["explain"].as_array().is_some_and(|l| !l.is_empty()));
}

#[test]
fn explain_text_lists_the_pipeline_and_candidates() {
    let path = scratch("explain", HELPER);
    let (stdout, stderr, ok) = run(&[
        "propose-edit", "--channel", "shapes", "--emit", "2", "--native-arg", "1", "--to", "105",
        "--explain", path.to_str().unwrap(),
    ]);
    assert!(ok, "{stderr}");
    assert!(stdout.starts_with("engine v2 · seed 0 · "), "{stdout}");
    assert!(stdout.contains("goal: shapes[2] native-arg 1 (push_output, line 7): 80 -> 105"), "{stdout}");
    assert!(stdout.contains("1. [verified, config] set `gap` to 42.5 (line 2)"), "{stdout}");
    assert!(stdout.contains("line 2 `gap`: 30.0 -> 42.5"), "{stdout}");
    assert!(stdout.contains("\nexplain:\n"), "{stdout}");
    assert!(stdout.contains("discovered "), "{stdout}");
    assert!(stdout.contains("\ncandidates ("), "{stdout}");
    // The loop bound is reported, and why it is not offered.
    assert!(stdout.contains("excluded: structural"), "{stdout}");
}

#[test]
fn apply_needs_a_pick_then_writes_the_file() {
    let path = scratch("apply", HELPER);
    let p = path.to_str().unwrap();
    let base = ["propose-edit", "--channel", "shapes", "--emit", "2", "--native-arg", "1", "--to", "105", "--apply"];

    let mut args = base.to_vec();
    args.push(p);
    let (_, stderr, ok) = run(&args);
    assert!(!ok, "several alternatives and no --pick must refuse");
    assert!(stderr.contains("--pick"), "{stderr}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), HELPER, "a refusal writes nothing");

    let mut args = base.to_vec();
    args.extend_from_slice(&["--pick", "2", "--json", p]);
    let r = run_json(&args);
    assert_eq!(r["applied"]["pick"], 2);
    assert_eq!(r["applied"]["files"][0], p);
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(written.contains("return 45 + i * gap"), "{written}");
    assert!(written.contains("let gap = tunable(30.0)"), "{written}");

    // The written program meets the goal.
    let (stdout, _, ok) = run(&["run", "--report", "emits", "--json", p]);
    assert!(ok);
    let t: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(t["channels"]["shapes"][2]["value"], 105.0);
}

#[test]
fn apply_with_one_alternative_needs_no_pick() {
    let path = scratch("apply-one", HELPER);
    let p = path.to_str().unwrap();
    let r = run_json(&[
        "propose-edit", "--json", "--channel", "shapes", "--emit", "2", "--native-arg", "1", "--to", "105",
        "--allow", "gap", "--apply", p,
    ]);
    assert_eq!(r["alternatives"].as_array().unwrap().len(), 1, "{r:#}");
    assert_eq!(r["applied"]["pick"], 1);
    assert!(std::fs::read_to_string(&path).unwrap().contains("let gap = tunable(42.5)"));
}

#[test]
fn arg_goals_and_selectors() {
    let path = scratch("arg", HELPER);
    let r = run_json(&[
        "propose-edit", "--json", "--channel", "shapes", "--emit", "2", "--arg", "1", "--by", "25",
        "--allow", "fn:place", path.to_str().unwrap(),
    ]);
    assert_eq!(r["goals"][0]["kind"], "arg");
    let alts = r["alternatives"].as_array().unwrap();
    assert_eq!(alts.len(), 1, "{r:#}");
    assert_eq!(alts[0]["changes"][0]["function"], "place");
    assert_eq!(alts[0]["changes"][0]["new_text"], "45");

    let r = run_json(&[
        "propose-edit", "--json", "--channel", "shapes", "--emit", "2", "--native-arg", "1", "--by", "25",
        "--deny", "config", path.to_str().unwrap(),
    ]);
    assert!(r["alternatives"].as_array().unwrap().iter().all(|a| a["changes"]
        .as_array()
        .unwrap()
        .iter()
        .all(|c| c["binding"] != "gap")));

    // `knob` is an alias of `config`: the same knobs, the same answer.
    let by = |sel: &str| {
        run_json(&[
            "propose-edit", "--json", "--channel", "shapes", "--emit", "2", "--native-arg", "1", "--by", "25",
            "--allow", sel, path.to_str().unwrap(),
        ])["alternatives"]
            .clone()
    };
    let knob = by("knob");
    assert_eq!(knob, by("config"));
    assert!(knob.as_array().unwrap().iter().all(|a| a["config_only"] == true), "{knob:#}");
}

#[test]
fn goals_on_two_emits_select_v2() {
    let path = scratch("two", HELPER);
    let r = run_json(&[
        "propose-edit", "--json", "--channel", "shapes", "--emit", "0", "--arg", "1", "--to", "3", "--emit", "1",
        "--arg", "1", "--to", "5", path.to_str().unwrap(),
    ]);
    assert_eq!(r["engine"], "v2");
    assert_eq!(r["goals"].as_array().unwrap().len(), 2);
    assert_eq!(r["goals"][1]["emit"], 1);
    let top = &r["alternatives"][0];
    assert_eq!(top["verified"], true, "{r:#}");
    assert_eq!(top["achieved"], serde_json::json!([3.0, 5.0]));
}

#[test]
fn v1_output_is_unchanged_under_v1() {
    let path = scratch("v1", V1_SKETCH);
    let p = path.to_str().unwrap();
    let (stdout, stderr, ok) = run(&["propose-edit", "--v1", "--channel", "shapes", "--emit", "0", "--arg", "1", "--to", "42.5", p]);
    assert!(ok, "{stderr}");
    assert_eq!(
        stdout,
        "2 proposals:\n  1. set `x` to 32.5 (line 3)\n  2. set `offset` to 22.5 (line 2)\n\
         Narrow with --configurable <var> / --static <var>, or apply one by hand.\n"
    );
    // Without an engine flag, v1-shaped requests get the current engine (the
    // default). It keeps int literals ints unless
    // told otherwise, so with --allow-respell it reaches v1's answers,
    // verified.
    let (default, stderr, ok) = run(&[
        "propose-edit", "--channel", "shapes", "--emit", "0", "--arg", "1", "--to", "42.5", "--allow-respell", p,
    ]);
    assert!(ok, "{stderr}");
    assert!(default.starts_with("engine v2 · seed 0 · "), "{default}");
    assert!(default.contains("1. [verified] set `x` to 32.5 (line 3)"), "{default}");
    assert!(default.contains("2. [verified] set `offset` to 22.5 (line 2)"), "{default}");
    // v1's --static reads as --deny under the default engine.
    let r = run_json(&[
        "propose-edit", "--json", "--channel", "shapes", "--emit", "0", "--arg", "1", "--to", "42", "--static", "x", p,
    ]);
    assert_eq!(r["engine"], "v2");
    let alts = r["alternatives"].as_array().unwrap();
    assert!(!alts.is_empty(), "{r:#}");
    assert!(alts.iter().all(|a| a["changes"].as_array().unwrap().iter().all(|c| c["binding"] != "x")), "{r:#}");
    assert_eq!(alts[0]["changes"][0]["binding"], "offset");

    let r = run_json(&["propose-edit", "--v1", "--json", "--channel", "shapes", "--emit", "0", "--arg", "1", "--to", "42.5", p]);
    assert_eq!(keys(&r), set(&["channel", "emit", "goals", "applied", "arg", "goal", "proposals"]));
    assert_eq!(r["proposals"][0]["variable"], "x");

    let (stdout, _, ok) = run(&[
        "propose-edit", "--v1", "--channel", "shapes", "--emit", "0", "--arg", "1", "--to", "42.5", "--static", "x",
        "--apply", p,
    ]);
    assert!(ok);
    assert!(stdout.ends_with("Applied.\n"), "{stdout}");
    assert!(std::fs::read_to_string(&path).unwrap().contains("let offset = 22.5"));
}

#[test]
fn v2_only_flags_are_refused_under_v1() {
    let path = scratch("refuse", HELPER);
    let (_, stderr, ok) = run(&[
        "propose-edit", "--v1", "--channel", "shapes", "--emit", "0", "--native-arg", "1", "--to", "3",
        path.to_str().unwrap(),
    ]);
    assert!(!ok);
    assert!(stderr.contains("--native-arg is not supported by the legacy --v1 engine"), "{stderr}");

    // `--v2`, the old name of the default engine, was removed: it is an
    // unknown flag like any other.
    let (_, stderr, ok) = run(&[
        "propose-edit", "--v2", "--channel", "shapes", "--emit", "0", "--native-arg", "1", "--to", "3",
        path.to_str().unwrap(),
    ]);
    assert!(!ok);
    assert!(stderr.contains("--v2"), "{stderr}");

    let (_, stderr, ok) = run(&[
        "propose-edit", "--channel", "shapes", "--emit", "0", "--native-arg", "1", "--to", "3", "--allow", "a b",
        path.to_str().unwrap(),
    ]);
    assert!(!ok);
    assert!(stderr.contains("unknown selector"), "{stderr}");
}

#[test]
fn best_effort_answers_once_or_fails_without_writing() {
    // `x` and `offset` tie (top-level bindings): +12 is split, 6 each.
    let path = scratch("best-effort", V1_SKETCH);
    let p = path.to_str().unwrap();
    let r = run_json(&["propose-edit", "--json", "--best-effort", "--channel", "shapes", "--emit", "0", "--arg", "1", "--to", "42", p]);
    assert_eq!(r["policy"], "best_effort");
    let alts = r["alternatives"].as_array().unwrap();
    assert_eq!(alts.len(), 1, "{r:#}");
    assert_eq!(alts[0]["kind"], "best_effort");
    let mut moved: Vec<String> = alts[0]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| format!("{}→{}", c["old_text"].as_str().unwrap(), c["new_text"].as_str().unwrap()))
        .collect();
    moved.sort();
    assert_eq!(moved, vec!["10→16", "20→26"]);

    // Out of reach: the bounded knob tops out at 50; `--apply` writes nothing.
    let src = "import io\nlet x = tunable(20, 0, 40)\npush_output(symbol(\"shapes\"), x + 10)\n";
    let path = scratch("best-effort-unreachable", src);
    let p = path.to_str().unwrap();
    let (stdout, _, ok) =
        run(&["propose-edit", "--json", "--best-effort", "--apply", "--channel", "shapes", "--emit", "0", "--value", "--to", "90", p]);
    assert!(!ok);
    let r: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(r["phase"], "goal");
    assert!(r["message"].as_str().unwrap().starts_with("no edit reaches the goals"), "{r:#}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), src);
}

#[test]
fn errors_are_reported_with_a_phase() {
    let path = scratch("errors", HELPER);
    let p = path.to_str().unwrap();
    let (stdout, _, ok) = run(&["propose-edit", "--json", "--channel", "shapes", "--emit", "9", "--value", "--to", "1", p]);
    assert!(!ok);
    let r: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(r["phase"], "goal");
    assert!(r["message"].as_str().unwrap().contains("has 4 emit(s), no index 9"));

    let (_, stderr, ok) = run(&["propose-edit", "--channel", "nope", "--emit", "0", "--value", "--to", "1", p]);
    assert!(!ok);
    assert!(stderr.contains("channels with emits: shapes"), "{stderr}");
}

#[test]
fn non_numeric_goal_falls_back_to_v1() {
    let path = scratch("string", V1_SKETCH);
    let r = run_json(&[
        "propose-edit", "--json", "--channel", "shapes", "--emit", "1", "--arg", "1", "--to", "hi",
        path.to_str().unwrap(),
    ]);
    assert_eq!(r["engine"], "v1");
    assert_eq!(r["alternatives"][0]["engine"], "v1");
    assert_eq!(r["alternatives"][0]["verified"], false);
    assert_eq!(r["alternatives"][0]["edits"][0]["new_text"], "\"hi\"");
}

#[test]
fn seed_is_pinned_and_echoed() {
    let src = "import io\nlet r = random() * 100\npush_output(symbol(\"s\"), r + 5)\n";
    let path = scratch("seed", src);
    let p = path.to_str().unwrap();
    let a = run_json(&["propose-edit", "--json", "--seed", "4", "--channel", "s", "--emit", "0", "--value", "--by", "1", p]);
    let b = run_json(&["propose-edit", "--json", "--seed", "4", "--channel", "s", "--emit", "0", "--value", "--by", "1", p]);
    assert_eq!(a["seed"], 4);
    assert_eq!(a["goals"][0]["baseline"], b["goals"][0]["baseline"]);
    // The random draw cannot receive feedback; the offset takes the change.
    let top = &a["alternatives"][0];
    assert_eq!(top["verified"], true, "{a:#}");
    assert_eq!(top["changes"][0]["old_text"], "5");

    // run --report emits with the same seed sees the same value.
    let t = run_json(&["run", "--report", "emits", "--json", "--seed", "4", p]);
    assert_eq!(t["channels"]["s"][0]["value"], a["goals"][0]["baseline"]);
}

#[test]
fn trace_emits_reports_keys_and_native_args() {
    let path = scratch("trace", HELPER);
    let t = run_json(&["run", "--report", "emits", "--json", path.to_str().unwrap()]);
    let emits = t["channels"]["shapes"].as_array().unwrap();
    assert_eq!(emits.len(), 4);
    for (i, e) in emits.iter().enumerate() {
        assert_eq!(keys(&e["key"]), set(&["chain_hash", "path_hash", "occurrence"]));
        assert_eq!(e["native_args"][1], 20.0 + 30.0 * i as f64);
    }
    // One call site in a loop: the keys differ by the loop path.
    assert_ne!(emits[0]["key"], emits[1]["key"]);
    let (text, _, _) = run(&["run", "--report", "emits", path.to_str().unwrap()]);
    assert!(text.contains("      native args: [0, 50.0]"), "{text}");
}

#[test]
fn max_wall_is_configurable_and_the_report_names_the_budget_that_ended_it() {
    // Within both budgets: converged, with the defaults echoed.
    let r = helper_json(&[]);
    let d = &r["diagnostics"];
    assert_eq!(d["stopped_by"], "converged", "{d:#}");
    assert_eq!(d["budget_exhausted"], false);
    assert_eq!(d["max_runs"], 200);
    assert_eq!(d["max_wall_ms"], 5000.0);

    // A run budget too small to measure anything.
    let r = helper_json(&["--max-runs", "2"]);
    assert_eq!(r["diagnostics"]["stopped_by"], "runs", "{:#}", r["diagnostics"]);

    // A wall clock that is over before the first run.
    let r = helper_json(&["--max-wall", "0.000001"]);
    assert_eq!(r["diagnostics"]["stopped_by"], "wall", "{:#}", r["diagnostics"]);
    assert_eq!(r["diagnostics"]["max_wall_ms"], 0.001);

    // A longer budget is taken as given.
    let r = helper_json(&["--max-wall", "30"]);
    assert_eq!(r["diagnostics"]["max_wall_ms"], 30000.0);

    let path = scratch("max-wall-text", HELPER);
    let p = path.to_str().unwrap();
    let text = |extra: &[&str]| {
        let mut args = vec!["propose-edit", "--channel", "shapes", "--emit", "2", "--native-arg", "1", "--by", "25"];
        args.extend_from_slice(extra);
        args.push(p);
        let (stdout, stderr, ok) = run(&args);
        assert!(ok, "{stderr}");
        stdout.lines().next().unwrap_or("").to_string()
    };
    assert!(text(&[]).ends_with("· converged within budget"), "{}", text(&[]));
    let wall = text(&["--max-wall", "0.000001"]);
    assert!(wall.contains("stopped: wall clock (0 s; raise --max-wall)"), "{wall}");
    let runs = text(&["--max-runs", "2"]);
    assert!(runs.contains("stopped: run budget (2 runs; raise --max-runs)"), "{runs}");

    let (_, stderr, ok) = run(&[
        "propose-edit", "--channel", "shapes", "--emit", "2", "--native-arg", "1", "--by", "25", "--max-wall", "0", p,
    ]);
    assert!(!ok);
    assert!(stderr.contains("--max-wall takes a positive number of seconds"), "{stderr}");
}

#[test]
fn one_literal_is_selected_by_position_or_term_id() {
    // Level data in an imported file, with no `tunable` marker on any of it.
    let dir = std::env::temp_dir().join(format!("petal-cli-dm-v2-{}-at", std::process::id()));
    std::fs::create_dir_all(dir.join("core")).unwrap();
    std::fs::write(dir.join("core/level.ptl"), "pub let rows = [\n  {x: 10, y: 5},\n  {x: 40, y: 7},\n]\n").unwrap();
    let main = dir.join("main.ptl");
    std::fs::write(
        &main,
        "import io\nimport ./core/level\nfor r in level.rows do\n  push_output(symbol(\"shapes\"), r.x * 2 + r.y)\nend\n",
    )
    .unwrap();
    let m = main.to_str().unwrap();
    let goal = ["propose-edit", "--json", "--channel", "shapes", "--emit", "1", "--native-arg", "1", "--by", "6"];
    let with = |extra: &[&str]| {
        let mut args = goal.to_vec();
        args.extend_from_slice(extra);
        args.push(m);
        run_json(&args)
    };
    let only = |r: &Value| -> Vec<String> {
        r["alternatives"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["changes"][0]["old_text"].as_str().unwrap().to_string())
            .collect()
    };
    // Both numbers of the second row can take the drag.
    assert_eq!(only(&with(&[])), ["40", "7"]);
    // `at:FILE:LINE:COL`, anywhere inside the literal's text (`40` is
    // columns 7-8 of line 3); a path suffix names the file.
    assert_eq!(only(&with(&["--allow", "at:core/level.ptl:3:8"])), ["40"]);
    assert_eq!(only(&with(&["--allow", "at:level.ptl:3:14"])), ["7"]);
    assert_eq!(only(&with(&["--deny", "at:core/level.ptl:3:7"])), ["7"]);
    // `term:N`, the `term` the report gives each candidate and change.
    let r = with(&[]);
    let seven = r["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["value"] == 7.0)
        .map(|c| c["term"].as_u64().unwrap())
        .unwrap();
    assert_eq!(only(&with(&["--allow", &format!("term:{seven}")])), ["7"]);
    // A column between literals selects nothing.
    let (stdout, _, ok) = run(&[&goal[..], &["--allow", "at:core/level.ptl:3:6", m]].concat());
    assert!(!ok);
    assert!(stdout.contains("not among the allowed parameters"), "{stdout}");

    // `at:LINE:COL` is the entry file: `20` in `place`, a literal no knob marks.
    let path = scratch("at-entry", HELPER);
    let r = run_json(&[
        "propose-edit", "--json", "--channel", "shapes", "--emit", "2", "--native-arg", "1", "--by", "25", "--allow",
        "at:4:10", path.to_str().unwrap(),
    ]);
    assert_eq!(only(&r), ["20"]);

    for bad in ["at:3", "at:x:3", "at:f.ptl:0:1", "at::3:4", "term:x"] {
        let (_, stderr, ok) = run(&[&goal[..], &["--allow", bad, m]].concat());
        assert!(!ok, "{bad}");
        assert!(stderr.contains(&format!("selector `{bad}`")), "{bad}: {stderr}");
    }
}

#[test]
fn a_literal_is_named_by_its_argument_or_field() {
    let src = "\
import io
fn thorns(x, y)
  push_output(symbol(\"s\"), x * 2 + y)
end
fn spawn(cfg)
  push_output(symbol(\"s\"), cfg.speed)
end
let rows = [{x: 1, y: 2}, {x: 30, y: 4}]
thorns(rows[1].x, 4)
thorns(5, y: 9)
spawn({speed: tunable(12)})
";
    let path = scratch("site", src);
    let p = path.to_str().unwrap();
    let sites = |emit: &str| -> Vec<(String, Value)> {
        let r = run_json(&["propose-edit", "--json", "--alternatives", "5", "--channel", "s", "--emit", emit, "--value", "--by", "2", p]);
        r["alternatives"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|a| a["changes"].as_array().unwrap().clone())
            .map(|c| (c["old_text"].as_str().unwrap().to_string(), c["site"].clone()))
            .collect()
    };
    let has = |got: &[(String, Value)], text: &str, site: &str| {
        assert!(got.iter().any(|(t, s)| t == text && s == site), "no `{text}` at {site}: {got:?}");
    };
    // An element of a list of records, under the binding that holds it.
    has(&sites("0"), "30", "rows[1].x");
    // A positional argument takes the callee's parameter name.
    has(&sites("0"), "4", "thorns(y:)");
    // A named argument its written name.
    let one = sites("1");
    has(&one, "5", "thorns(x:)");
    has(&one, "9", "thorns(y:)");
    // A field of a record argument, through `tunable(...)`.
    has(&sites("2"), "12", "spawn(cfg:).speed");

    let (stdout, stderr, ok) = run(&["propose-edit", "--explain", "--channel", "s", "--emit", "1", "--value", "--by", "2", p]);
    assert!(ok, "{stderr}");
    assert!(stdout.contains("line 10 thorns(x:): 5 -> "), "{stdout}");
    assert!(stdout.contains(" thorns(y:) "), "the candidate table names it too: {stdout}");

    // A binding's own literal has no site; the binding names it.
    let r = helper_json(&[]);
    assert!(r["alternatives"][0]["changes"][0]["site"].is_null(), "{r:#}");
}

#[test]
fn apply_takes_the_only_verified_alternative_without_a_pick() {
    // `x` reaches 42.5 only as a float, which it may not become; `y` can.
    // So there are two alternatives, and only one is verified.
    let src = "import io\nlet x = 20\nlet y = 2.5\npush_output(symbol(\"s\"), x + y)\n";
    let path = scratch("apply-verified", src);
    let p = path.to_str().unwrap();
    let r = run_json(&["propose-edit", "--json", "--channel", "s", "--emit", "0", "--value", "--to", "43", p]);
    let alts = r["alternatives"].as_array().unwrap();
    let verified: Vec<_> = alts.iter().filter(|a| a["verified"] == true).collect();
    assert!(alts.len() > 1 && verified.len() == 1, "{r:#}");

    let (stdout, stderr, ok) =
        run(&["propose-edit", "--channel", "s", "--emit", "0", "--value", "--to", "43", "--apply", p]);
    assert!(ok, "{stderr}");
    let rank = verified[0]["rank"].clone();
    let line = stdout.lines().last().unwrap();
    assert!(line.starts_with(&format!("Applied alternative {rank}, the only verified one, (")), "{stdout}");
    assert!(line.contains(verified[0]["description"].as_str().unwrap()), "{stdout}");
    let written = std::fs::read_to_string(&path).unwrap();
    assert_ne!(written, src);
    let t = run_json(&["run", "--report", "emits", "--json", p]);
    assert_eq!(t["channels"]["s"][0]["value"], 43.0);
}

#[test]
fn frames_run_first_so_a_goal_can_address_a_value_in_state() {
    // The boss appears from frame 3 on: a fresh stack has no emit to drag.
    let src = "\
import io
state n = 0
n = n + 1
let speed = tunable(3)
print(\"frame\")
if n > 2 then
  push_output(symbol(\"boss\"), n * speed + 10)
end
";
    let path = scratch("frames", src);
    let p = path.to_str().unwrap();
    let goal = ["--channel", "boss", "--emit", "0", "--value", "--to", "40"];
    let (stdout, _, ok) = run(&[&["propose-edit", "--json"][..], &goal, &[p]].concat());
    assert!(!ok);
    assert!(stdout.contains("channel 'boss' recorded no emits"), "{stdout}");

    // After two frames, frame 3 is the one solved, with `n` frozen at 2 + 1.
    let r = run_json(&[&["propose-edit", "--json", "--frames", "2"][..], &goal, &[p]].concat());
    assert_eq!(r["frames"], 2);
    assert_eq!(r["goals"][0]["baseline"], 19.0, "{r:#}");
    let top = &r["alternatives"][0];
    assert_eq!(top["verified"], true, "{r:#}");
    assert_eq!(top["changes"][0]["binding"], "speed");
    assert_eq!(top["changes"][0]["new_text"], "10");

    let (stdout, stderr, ok) = run(&[&["propose-edit", "--frames", "2"][..], &goal, &[p]].concat());
    assert!(ok, "{stderr}");
    assert!(stdout.starts_with("engine v2 · seed 0 · after 2 frames · "), "{stdout}");
    assert!(!stdout.contains("frame\n"), "the frames' prints are not echoed: {stdout}");

    // `--apply` writes it; three frames of the edited program reach the goal.
    let r = run_json(&[&["propose-edit", "--json", "--frames", "2", "--apply", "--pick", "1"][..], &goal, &[p]].concat());
    assert_eq!(r["applied"]["pick"], 1);
    assert!(std::fs::read_to_string(&path).unwrap().contains("let speed = tunable(10)"));

    let (_, stderr, ok) = run(&[&["propose-edit", "--v1", "--frames", "2"][..], &goal, &[p]].concat());
    assert!(!ok);
    assert!(stderr.contains("--frames is not supported by the legacy --v1 engine"), "{stderr}");
}

/// An `assert` between two literals is a constraint the solve respects; the
/// report says which assertion rejected the runs that crossed it.
#[test]
fn failed_assert_is_reported() {
    let src = "\
import io
fn beetle(x0, x1)
  assert(x1 >= x0)
  return {from: x0, to: x1}
end
let b = beetle(3.5, 5.5)
push_output(symbol(\"shapes\"), b.to)
";
    let path = scratch("beetle", src);
    let p = path.to_str().unwrap();
    let goal = ["--channel", "shapes", "--emit", "0", "--value", "--to", "2.5", "--tol", "0.01"];
    let r = run_json(&[&["propose-edit", "--json"][..], &goal, &[p]].concat());
    let a = &r["alternatives"][0];
    assert_eq!(a["verified"], false, "{r:#}");
    let rej = &a["rejections"][0];
    assert_eq!(
        keys(rej),
        set(&["summary", "message", "file", "path", "line", "column", "condition", "runs", "tried"])
    );
    assert_eq!(rej["summary"], "assertion failed at beetle.ptl:3 (x1 >= x0)");
    assert_eq!(rej["condition"], "x1 >= x0");
    assert_eq!(rej["line"], 3);
    assert_eq!(rej["path"], p);
    assert_eq!(keys(&rej["tried"][0]), set(&["term", "line", "old_text", "value"]));
    assert_eq!(rej["tried"][0]["old_text"], "5.5");
    assert!(r["diagnostics"]["rejected_runs"].as_u64().unwrap() >= rej["runs"].as_u64().unwrap());

    let (stdout, stderr, ok) = run(&[&["propose-edit"][..], &goal, &[p]].concat());
    assert!(ok, "{stderr}");
    assert!(stdout.contains("       rejected: assertion failed at beetle.ptl:3 (x1 >= x0) · "), "{stdout}");
    assert!(stdout.contains(", first at `5.5` -> "), "{stdout}");
}

/// C6: `--at-most` / `--at-least` / `--within` goals. A range that holds at
/// the baseline asks for nothing; one that does not is solved to just
/// inside its bound, and the report and the description say which.
#[test]
fn range_goals_on_the_command_line() {
    let src = "\
import io
let lift = tunable(3.4)
push_output(symbol(\"coins\"), {x: 2.0, y: lift})
";
    let path = scratch("ranges", src);
    let p = path.to_str().unwrap();
    let goal = |flag: &str, v: &str| -> Vec<String> {
        ["propose-edit", "--json", "--channel", "coins", "--emit", "0", "--value", "--field", "y", flag, v, p]
            .iter()
            .map(|s| s.to_string())
            .collect()
    };
    let json = |args: Vec<String>| run_json(&args.iter().map(String::as_str).collect::<Vec<_>>());

    let r = json(goal("--at-most", "3"));
    let g = &r["goals"][0];
    assert_eq!(g["at_most"], 3.0);
    assert!(g["to"].is_null() && g["by"].is_null() && g["at_least"].is_null() && g["within"].is_null());
    assert!(g["target"].is_null(), "a range has no point target: {g}");
    assert_eq!(g["holds_at_baseline"], false);
    let top = &r["alternatives"][0];
    assert_eq!(top["verified"], true, "{r:#}");
    assert!(top["achieved"][0].as_f64().unwrap() <= 3.0, "{top:#}");
    assert_eq!(top["misses"][0], 0.0);
    let d = top["description"].as_str().unwrap();
    assert!(d.contains("coins[0].y ≤ 3 (was 3.4, now"), "{d}");

    let r = json(goal("--at-least", "4"));
    assert_eq!(r["goals"][0]["at_least"], 4.0);
    assert!(r["alternatives"][0]["achieved"][0].as_f64().unwrap() >= 4.0, "{r:#}");

    let r = json(goal("--within", "-1..2.5"));
    assert_eq!(r["goals"][0]["within"], serde_json::json!([-1.0, 2.5]));
    let y = r["alternatives"][0]["achieved"][0].as_f64().unwrap();
    assert!((-1.0..=2.5).contains(&y), "{r:#}");

    // Already holds: nothing proposed, and the report says why.
    let r = json(goal("--at-most", "5"));
    assert_eq!(r["goals"][0]["holds_at_baseline"], true);
    assert!(r["alternatives"].as_array().unwrap().is_empty(), "{r:#}");
    let w = r["diagnostics"]["warnings"].to_string();
    assert!(w.contains("the goal already holds at the baseline (coins[0].y = 3.4 ≤ 5)"), "{w}");
    let mut text = goal("--at-most", "5");
    text.retain(|a| a != "--json");
    let (stdout, stderr, ok) = run(&text.iter().map(String::as_str).collect::<Vec<_>>());
    assert!(ok, "{stderr}");
    assert!(stdout.contains("goal: coins[0] value.y (push_output, line 3): 3.4 -> ≤ 5 (already holds)"), "{stdout}");
    assert!(stdout.contains("Nothing to change: the goal already holds."), "{stdout}");

    // One kind per goal; both bounds are a band.
    let base = ["propose-edit", "--channel", "coins", "--emit", "0", "--value", "--field", "y"];
    let (_, stderr, ok) = run(&[&base[..], &["--at-least", "0", "--at-most", "5", p]].concat());
    assert!(!ok);
    assert!(stderr.contains("for both bounds use --within LO..HI"), "{stderr}");
    let (_, stderr, ok) = run(&[&base[..], &["--within", "5..1", p]].concat());
    assert!(!ok);
    assert!(stderr.contains("the low end is above the high end"), "{stderr}");
    let (_, stderr, ok) = run(&[&base[..], &["--within", "5", p]].concat());
    assert!(!ok);
    assert!(stderr.contains("--within takes LO..HI"), "{stderr}");
    let (_, stderr, ok) = run(&["propose-edit", "--v1", "--channel", "coins", "--emit", "0", "--arg", "1", "--at-most", "1", p]);
    assert!(!ok);
    assert!(stderr.contains("--at-most is not supported by the legacy --v1 engine"), "{stderr}");
}

/// A platform (`solid`) and coins: `plat_y` moves the dragged coin and the
/// platform under it, `coin_h` the dragged coin and the four others.
const PLATFORM: &str = "\
import io
let plat_y = 300
let coin_h = 20
push_output(symbol(\"solid\"), {x: 0, y: plat_y})
push_output(symbol(\"coin\"), {x: 10, y: plat_y - coin_h})
for i in range(1, 5) do
  push_output(symbol(\"coin\"), {x: 40 + i * 30, y: 260 - coin_h})
end
";

fn platform_json(extra: &[&str]) -> Value {
    let path = scratch("platform", PLATFORM);
    let p = path.to_str().unwrap();
    let mut args = vec!["propose-edit", "--json", "--channel", "coin", "--emit", "0", "--value", "--field", "y", "--by", "-10"];
    args.extend_from_slice(extra);
    args.push(p);
    run_json(&args)
}

fn top_binding(r: &Value) -> String {
    let a = &r["alternatives"][0];
    assert_eq!(a["verified"], true, "{a:#}");
    assert_eq!(a["changes"].as_array().map(Vec::len), Some(1), "{a:#}");
    a["changes"][0]["binding"].as_str().unwrap_or("?").to_string()
}

/// S3 (side-scroller study #38-#40): `--collateral solid=10` says platforms matter more
/// than coins. Moving one platform beats moving four coins by default; with
/// the weight, the coins' literal wins, and the platform's alternative pays
/// the weight nearly in full (not `ln 10`).
#[test]
fn collateral_weights_change_the_top_alternative() {
    let plain = platform_json(&[]);
    assert_eq!(top_binding(&plain), "plat_y");
    assert_eq!(plain["collateral_weights"], serde_json::json!({}));

    let heavy = platform_json(&["--collateral", "solid=10"]);
    assert_eq!(top_binding(&heavy), "coin_h");
    assert_eq!(heavy["collateral_weights"], serde_json::json!({"solid": 10.0}));
    let plat = heavy["alternatives"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["changes"].as_array().map(Vec::len) == Some(1) && a["changes"][0]["binding"] == "plat_y")
        .expect("plat_y alone is still listed");
    let solid = &plat["collateral"]["items"][0];
    assert_eq!((solid["channel"].as_str(), solid["weight"].as_f64()), (Some("solid"), Some(10.0)));
    let c = plat["score_parts"]["collateral"].as_f64().unwrap();
    assert!((c - 10.0).abs() < 1e-6, "one platform at weight 10 costs 1 + 9: {c}");

    // A tenfold weight costs tenfold, and a discount on coins also flips it.
    let heavier = platform_json(&["--collateral", "solid=100"]);
    let plat = heavier["alternatives"].as_array().unwrap().iter().find(|a| a["changes"][0]["binding"] == "plat_y").unwrap();
    assert!((plat["score_parts"]["collateral"].as_f64().unwrap() - 100.0).abs() < 1e-6, "{plat:#}");
    assert_eq!(top_binding(&platform_json(&["--collateral", "coin=0.1"])), "coin_h");

    // Repeated and comma-separated, the last weight of a channel wins; the
    // text names the weights.
    let r = platform_json(&["--collateral", "solid=3,coin=1", "--collateral", "solid=10"]);
    assert_eq!(r["collateral_weights"], serde_json::json!({"solid": 10.0, "coin": 1.0}));
    let path = scratch("platform-text", PLATFORM);
    let (stdout, stderr, ok) = run(&[
        "propose-edit", "--channel", "coin", "--emit", "0", "--value", "--field", "y", "--by", "-10", "--collateral",
        "solid=10,nope=2", path.to_str().unwrap(),
    ]);
    assert!(ok, "{stderr}");
    assert!(stdout.contains("collateral weights: solid=10, nope=2 (other channels 1)"), "{stdout}");
    assert!(stdout.contains("collateral weight for channel `nope`: no emit on it"), "{stdout}");

    for bad in ["solid", "solid=-1", "=2", "solid=x", "solid=inf"] {
        let (_, stderr, ok) = run(&[
            "propose-edit", "--channel", "coin", "--emit", "0", "--value", "--by", "1", "--collateral", bad,
            path.to_str().unwrap(),
        ]);
        assert!(!ok && stderr.contains("--collateral takes CHANNEL=WEIGHT"), "{bad}: {stderr}");
    }
}

/// Integer division hides a step of 1, 2, 4 or 8 in a large int
/// (`base * 400 / (400 + armor)` gives 38 from 396 to 425): `solve` probes
/// such an int with steps up to a quarter of it, in screening and in the
/// measured column, and finds the constant.
#[test]
fn solve_finds_a_large_int_behind_integer_division() {
    let src = "\
let HALVES = 400
fn damage(base, armor)
  {amount: base * HALVES / (HALVES + armor)}
let answer = damage(50, 120)
print(answer)
";
    let file = scratch("int_division.ptl", src);
    let f = file.to_str().unwrap();
    let (out, err, ok) = run(&["solve", f, "--want", "answer.amount = 40", "--allow", "HALVES"]);
    assert!(ok, "solve failed:\n{out}\n{err}");
    // (A program without imports prints the old value blank: `line:1  HALVES   -> 528`.)
    assert!(out.lines().any(|l| l.contains("HALVES") && l.contains(" -> ")), "HALVES not moved:\n{out}");
    assert!(out.contains("answer.amount: 38 -> 40"), "goal not reached:\n{out}");
}

/// A program of one file has no file table; the report still names the file
/// and the old value, and the edit is written.
#[test]
fn solve_edits_a_program_that_imports_nothing() {
    let path = scratch("one-file", "let speed = 4\nlet pos = speed * 10\n");
    let p = path.to_str().unwrap();
    let (stdout, stderr, ok) = run(&["solve", p, "--want", "pos = 60", "--apply"]);
    assert!(ok, "{stderr}");
    assert!(stdout.contains("one-file.ptl:1  speed  4 -> 6"), "{stdout}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "let speed = 6\nlet pos = speed * 10\n");
}

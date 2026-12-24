//! `petal solve`: goals by name, several literals moved together, and
//! answers that say how close they came (`petal::propose_edit`,
//! `petal::dm::joint`).

use petal::dm::NoHost;
use petal::propose_edit::{V2Opts, V2Parser, list_names, propose, reached};
use petal::{env::Env, program::ProgramId, stack::StackKey};
use serde_json::Value as Json;

/// The test programs leave out the import they all need.
const IO: &str = "import io; ";

fn load(src: &str) -> (Env, ProgramId, StackKey) {
    let mut env = Env::new();
    env.set_seed(0);
    let pid = env.load_program(&format!("{IO}{}", src.trim_start())).expect("compiles");
    let sid = env.create_stack(pid).expect("stack");
    (env, pid, sid)
}

fn opts(args: &[&str]) -> Result<V2Opts, String> {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let mut p = V2Parser::new();
    p.opts.solve = true;
    let mut i = 0;
    while i < args.len() {
        assert!(p.flag(&args, &mut i)?, "not a flag: {}", args[i]);
        i += 1;
    }
    p.finish()
}

fn try_solve(src: &str, args: &[&str]) -> Result<Json, String> {
    let (mut env, pid, sid) = load(src);
    let o = opts(args)?;
    propose(&mut env, &mut NoHost, pid, sid, &o, None).map_err(|e| e.message)
}

/// The report of a solve that has to reach its goals.
fn solve(src: &str, args: &[&str]) -> Json {
    let r = try_solve(src, args).unwrap_or_else(|e| panic!("{e}"));
    assert!(reached(&r), "{r:#}");
    r
}

fn best(r: &Json) -> &Json {
    &r["alternatives"][0]
}

fn changed(r: &Json) -> Vec<String> {
    let mut v: Vec<String> =
        best(r)["changes"].as_array().unwrap().iter().map(|c| c["binding"].as_str().unwrap_or("?").to_string()).collect();
    v.sort();
    v
}

fn achieved(r: &Json) -> Vec<f64> {
    best(r)["achieved"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect()
}

/// `src` with the best answer's edits in it.
fn edited(src: &str, r: &Json) -> String {
    let mut edits: Vec<(usize, usize, String)> = best(r)["edits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            let at = |k: &str| e["span"][k]["offset"].as_u64().unwrap() as usize;
            (at("start"), at("end"), e["new_text"].as_str().unwrap().to_string())
        })
        .collect();
    edits.sort_by_key(|e| std::cmp::Reverse(e.0));
    let mut out = format!("{IO}{}", src.trim_start());
    for (a, b, text) in edits {
        out.replace_range(a..b, &text);
    }
    out[IO.len()..].to_string()
}

const SHAPES: &str = r#"
let GAP = 30.0
let LEFT = 10.0
fn shape(id, i)
  push_output(symbol("drawing"), {id: id, x: LEFT + i * GAP, y: 5.0, r: 2.0})
shape("moon", 1)
shape("earth", 2)
shape("mars", 3)
"#;

#[test]
fn a_record_is_named_by_its_id() {
    let r = solve(SHAPES, &["--want", "moon.x = 52"]);
    assert_eq!(achieved(&r), vec![52.0]);
    assert_eq!(r["goals"][0]["name"], "moon.x");
    // What else moved has its name too.
    let moved: Vec<&str> =
        best(&r)["collateral"]["items"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(moved, ["earth", "mars"]);
}

#[test]
fn a_kept_record_does_not_move() {
    let r = solve(SHAPES, &["--want", "mars.x = 130", "--keep", "moon", "--allow", "GAP", "--allow", "LEFT"]);
    assert_eq!(changed(&r), ["GAP", "LEFT"]);
    let a = achieved(&r);
    assert!((a[0] - 130.0).abs() <= 0.13, "{a:?}");
    assert!((a[1] - 40.0).abs() <= 0.04, "moon.x is kept: {a:?}");
    // moon.x, moon.y and moon.r.
    assert_eq!(r["goals"].as_array().unwrap().iter().filter(|g| g["keep"] == "moon").count(), 3);
}

#[test]
fn places_symbols_bindings_and_prints_can_be_named() {
    let r = solve(SHAPES, &["--want", "drawing[2].x -= 3", "--allow", "LEFT"]);
    assert_eq!(achieved(&r), vec![97.0]);

    let src = "let D = 3.0\npush_output(symbol(\"out\"), {name: symbol(\"hub\"), pts: [{x: D}, {x: D * 2}]})\n";
    assert_eq!(achieved(&solve(src, &["--want", "hub.pts[-1].x = 10"])), vec![10.0]);

    let src = "let W = 4.0\nfn area(h)\n  let size = W * h\n  size + 1\nlet TOTAL = area(3.0)\n";
    assert_eq!(achieved(&solve(src, &["--want", "TOTAL = 25", "--allow", "W"])), vec![25.0]);
    assert_eq!(achieved(&solve(src, &["--want", "area.size = 30", "--allow", "W"])), vec![30.0]);

    let src = "let CX = 20.0\nprint(\"header\")\nprint(\"<circle id=\\\"dot\\\" cx=\\\"{CX * 2}\\\" r=\\\"3\\\"/>\")\nprint(\"at 7, {CX + 1}\")\n";
    assert_eq!(achieved(&solve(src, &["--want", "dot.cx = 90"])), vec![90.0]);
    assert_eq!(achieved(&solve(src, &["--want", "print[3].2 = 51"])), vec![51.0]);
}

#[test]
fn unknown_and_ambiguous_names_say_what_there_is() {
    let e = try_solve(SHAPES, &["--want", "moom.x = 3"]).unwrap_err();
    assert!(e.contains("moon: x 40, y 5, r 2"), "{e}");
    assert!(e.contains("`petal solve <file> --want \"moon.x = 100\"`"), "{e}");

    let e = try_solve(SHAPES, &["--want", "moon.cx = 3"]).unwrap_err();
    assert!(e.contains("there is no `cx` there; it has x 40, y 5, r 2"), "{e}");

    let e = try_solve(SHAPES, &["--want", "moon = 3"]).unwrap_err();
    assert!(e.contains("`moon` is not a number") && e.contains("--want \"moon.x = 100\""), "{e}");

    let twice = format!("{SHAPES}shape(\"moon\", 5)\n");
    let e = try_solve(&twice, &["--want", "moon.x = 3"]).unwrap_err();
    assert!(e.contains("ambiguous") && e.contains("drawing[0].x") && e.contains("drawing[3].x"), "{e}");
    solve(&twice, &["--want", "drawing[3].x = 163"]);

    let (mut env, _, sid) = load(SHAPES);
    let l = list_names(&mut env, &mut NoHost, sid, None, None).unwrap();
    assert_eq!(l["names"].as_array().unwrap().len(), 3);
    assert_eq!(l["names"][1]["fields"], "x 70, y 5, r 2");
}

/// Two joints of an arm, and a second arm that shares both angles: four
/// numbers, four goals, every goal curved in most of them.
const ARMS: &str = r#"
let FIRST = 27.0
let GROWTH = 1.34
let LEAD = 0.17
let TWIST = 0.29
fn moon(id, i, phase)
  let a = (phase + LEAD + i * TWIST) * 2 * pi()
  let arm = FIRST * pow(GROWTH, i)
  push_output(symbol("drawing"), {id: id, x: 400.0 + arm * cos(a), y: 300.0 + arm * sin(a)})
moon("io", 0, 0.8)
moon("europa", 1, 0.3)
moon("ganymede", 2, 0.6)
"#;

#[test]
fn four_numbers_move_together() {
    let mut args = vec!["--want", "ganymede.x = 452", "--want", "ganymede.y = 248", "--keep", "europa"];
    // Any numbers will do, the calls' own included.
    solve(ARMS, &args);
    for knob in ["FIRST", "GROWTH", "LEAD", "TWIST"] {
        args.extend(["--allow", knob]);
    }
    let r = solve(ARMS, &args);
    assert_eq!(changed(&r), ["FIRST", "GROWTH", "LEAD", "TWIST"]);
    assert_eq!(best(&r)["kind"], "joint");
    assert!(best(&r)["max_error"].as_f64().unwrap() <= 1.0);
    // The answer, written down and run from scratch, holds without any
    // further edit.
    let again = solve(&edited(ARMS, &r), &["--want", "ganymede.x = 452", "--want", "ganymede.y = 248"]);
    assert!(again["alternatives"].as_array().unwrap().is_empty(), "{again:#}");
}

#[test]
fn a_local_minimum_is_left_by_a_restart() {
    // From P = 1 downhill leads into the dip near 1.6, which is not 0; the
    // answer is across the hill, near 5.
    let src = r#"
let P = 1.0
let dip = 4.0 - 3.0 * exp(-pow(P - 1.6, 2.0) * 4.0) - 4.0 * exp(-pow(P - 5.0, 2.0))
push_output(symbol("out"), {id: "probe", v: dip})
"#;
    let r = solve(src, &["--want", "probe.v = 0.02", "--tol", "0.01", "--allow", "P"]);
    let p: f64 = best(&r)["changes"][0]["new"].as_f64().unwrap();
    assert!((4.5..5.5).contains(&p), "P = {p}");
}

#[test]
fn goals_out_of_reach_are_reported_as_missed() {
    let src = r#"
let A = 0.4
push_output(symbol("out"), {id: "p", x: 10.0 * cos(A), y: 10.0 * sin(A)})
"#;
    let r = try_solve(
        src,
        &["--want", "p.x = 20", "--want", "p.y = 0", "--allow", "A", "--apply", "--max-runs", "600"],
    )
    .unwrap();
    assert!(!reached(&r), "{r:#}");
    assert!(r["applied"].is_null(), "a miss is not written");
    let x = achieved(&r)[0];
    assert!((9.9..=10.0).contains(&x), "the closest there is: {x}");
    assert!(best(&r)["misses"][0].as_f64().unwrap() >= 9.9);
}

#[test]
fn asserts_and_tunable_ranges_bound_a_joint_solve() {
    let src = r#"
let R = tunable(20.0, min: 5.0, max: 60.0)
let A = 0.3
assert(A < 1.2)
push_output(symbol("out"), {id: "p", x: R * cos(A), y: R * sin(A)})
"#;
    let r = solve(src, &["--want", "p.x = 30", "--want", "p.y = 40"]);
    let a = achieved(&r);
    assert!((a[0] - 30.0).abs() < 0.04 && (a[1] - 40.0).abs() < 0.05, "{a:?}");
    let far = try_solve(src, &["--want", "p.x = 60", "--want", "p.y = 80", "--max-runs", "800", "--allow", "R", "--allow", "A"]).unwrap();
    assert!(!reached(&far), "R stops at 60: {far:#}");
}

#[test]
fn ranges_and_whole_numbers_solve() {
    let src = r#"
let N = 7
let W = 12.5
push_output(symbol("out"), {id: "row", end: N * W, step: W})
"#;
    let r = solve(src, &["--want", "row.end = 120", "--want", "row.step in 10..14"]);
    let a = achieved(&r);
    assert!((a[0] - 120.0).abs() <= 0.12 && (10.0..=14.0).contains(&a[1]), "{a:?}");
}

#[test]
fn a_round_goal_is_met_by_a_whole_number() {
    // 615.6 is as close as an int literal gets: near enough for "616".
    let src = "let N = 10\npush_output(symbol(\"out\"), {id: \"p\", x: N * 16.2})\n";
    let r = solve(src, &["--want", "p.x = 616", "--allow", "N"]);
    assert_eq!(best(&r)["changes"][0]["new_text"], "38");
    assert!((best(&r)["misses"][0].as_f64().unwrap() - 0.4).abs() < 1e-9);
}

#[test]
fn keeping_without_wanting_is_an_error() {
    assert!(opts(&["--keep", "moon"]).unwrap_err().contains("--want"));
    assert!(opts(&[]).is_ok(), "no goals at all lists the names");
}

#[test]
fn a_list_or_record_is_allowed_by_its_name() {
    let src = r#"
let STEPS = [9.0, 8.0]
let K = {wide: 2.0, high: 3.0}
push_output(symbol("out"), {id: "p", w: STEPS[0] * K.wide, h: STEPS[1] * K.high})
"#;
    let r = solve(src, &["--want", "p.w = 20", "--want", "p.h = 30", "--allow", "STEPS"]);
    let sites: Vec<&str> =
        best(&r)["changes"].as_array().unwrap().iter().map(|c| c["site"].as_str().unwrap()).collect();
    assert_eq!(sites, ["STEPS[0]", "STEPS[1]"]);
    let r = solve(src, &["--want", "p.w = 20", "--deny", "STEPS"]);
    assert_eq!(best(&r)["changes"][0]["site"], "K.wide");
    solve(src, &["--want", "p.h = 30", "--allow", "K.high"]);
    // A field's name alone will do, as the source writes it.
    let r = solve(src, &["--want", "p.w = 20", "--allow", "wide"]);
    assert_eq!(best(&r)["changes"][0]["site"], "K.wide");
    // So it will where a computed variable has the same name.
    let shadowed = r#"
let K = {wide: 2.0, high: 3.0}
fn width(k, n)
  let wide = k.wide * n
  wide + 1.0
end
push_output(symbol("out"), {id: "p", w: width(K, 4.0), h: K.high})
"#;
    let r = solve(shadowed, &["--want", "p.w = 20", "--allow", "wide"]);
    assert_eq!(best(&r)["changes"][0]["site"], "K.wide");
    assert!(!r["diagnostics"]["warnings"].to_string().contains("names no number"), "{r:#}");
    // A name that is in nothing is said to be.
    let r = try_solve(src, &["--want", "p.w = 20", "--deny", "STEP"]).unwrap();
    assert!(r["diagnostics"]["warnings"].to_string().contains("--deny STEP names no number"), "{r:#}");
}

#[test]
fn a_goal_nothing_moves_is_named() {
    let r = try_solve(SHAPES, &["--want", "moon.x = 50", "--want", "moon.y = 9", "--allow", "GAP"]).unwrap();
    assert!(!reached(&r));
    assert!(r["diagnostics"]["warnings"].to_string().contains("no number that may change moves drawing[0].y"), "{r:#}");
    assert!(r["diagnostics"]["runs"].as_u64().unwrap() < 60);
}

#[test]
fn a_star_is_every_record_or_item() {
    let r = solve(SHAPES, &["--want", "*.x in 0..80", "--want", "moon.x = 20", "--allow", "GAP", "--allow", "LEFT"]);
    let a = achieved(&r);
    assert_eq!(a.len(), 4);
    assert!(a[..3].iter().all(|x| (0.0..=80.0).contains(x)) && (a[3] - 20.0).abs() <= 0.02, "{a:?}");
    assert_eq!(r["goals"][1]["group"], "*.x");

    let src = "let S = 10.0\npush_output(symbol(\"out\"), {id: \"leaf\", points: [{x: S}, {x: S * 3}, {x: S * 5}]})\n";
    let r = solve(src, &["--want", "leaf.points[*].x <= 40", "--allow", "S"]);
    assert!(achieved(&r).iter().all(|x| *x <= 40.0));
    let e = try_solve(src, &["--want", "bud-*.x <= 40"]).unwrap_err();
    assert!(e.contains("a name like `bud-*`") && e.contains("leaf: points[3]"), "{e}");
}

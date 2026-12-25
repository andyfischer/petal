//! `petal run --host ui-headless` and `petal test --host ui-headless`: a
//! `ui` app runs and is tested with nothing but the `petal` binary.

mod common;

use common::{fresh_dir, petal_in};

const COUNTER: &str = "\
import ui
import bloom: button

state count = 0

fn bump(n)
  n + 1

clear(:202430)
draw_text(\"Count: {count}\", 20, 20, 24, :ffffff)
if button(rect(20, 60, 100, 32), \"Add\") then count = bump(count)

test \"bump adds one\" do
  expect_eq(bump(2), 3)
end
";

const TODO: &str = "\
import ui

state draft = \"\"
state var items = []

draft ++= text_input()
if key_pressed(\"backspace\") && len(draft) > 0 then draft = slice(draft, 0, len(draft) - 1)
if key_pressed(\"return\") && draft != \"\" then
  set items = push(get items, draft)
  draft = \"\"
draw_text(\"> {draft}\", 20, 20, 18, :ffffff)
for i in range(len(get items)) do
  draw_text((get items)[i], 20, 60 + i * 24, 16, :d0d0d0)
";

fn app(tag: &str, name: &str, source: &str) -> std::path::PathBuf {
    let dir = fresh_dir(tag);
    std::fs::write(dir.join(name), source).unwrap();
    dir
}

#[test]
fn run_alone_refuses_a_ui_app_and_names_the_command_that_runs_it() {
    let dir = app("ui-host-refuse", "app.ptl", "import ui\nclear(:000000)\n");
    let (_, err, code) = petal_in(&dir, &["run", "app.ptl"]);
    assert_ne!(code, 0);
    assert!(err.contains("the program imports `ui`"), "{err}");
    assert!(
        err.contains("petal run --host ui-headless app.ptl"),
        "{err}"
    );
    // Not the package's insides, nor what it brings in.
    for internal in ["ui/_base", "ui/_native", "ui/input", "query", "petal-sdl"] {
        assert!(!err.contains(internal), "{internal}: {err}");
    }

    let dir = app("ui-host-refuse-bloom", "app.ptl", COUNTER);
    let (_, err, code) = petal_in(&dir, &["run", "app.ptl"]);
    assert_ne!(code, 0);
    assert!(err.contains("the program imports `bloom`"), "{err}");
    assert!(!err.contains("text_layout"), "{err}");
    assert!(
        err.contains("petal run --host ui-headless app.ptl"),
        "{err}"
    );
}

#[test]
fn a_headless_run_prints_the_text_each_frame_draws_and_folds_repeats() {
    let dir = app("ui-host-frames", "app.ptl", COUNTER);
    let (out, err, code) = petal_in(
        &dir,
        &["run", "--host", "ui-headless", "--frames", "4", "app.ptl"],
    );
    assert_eq!(code, 0, "{err}");
    assert!(
        out.starts_with("frame 0\n  text \"Count: 0\" at 20,20 size 24 width 115\n"),
        "{out}"
    );
    assert!(out.contains("  text \"Add\" at "), "{out}");
    assert!(out.contains("  state count=0\n"), "{out}");
    assert!(out.ends_with("frames 1-3: same as frame 0\n"), "{out}");
}

#[test]
fn a_scenario_clicks_a_bloom_button_by_its_label() {
    let dir = app("ui-host-click", "app.ptl", COUNTER);
    std::fs::write(
        dir.join("s.json"),
        r#"{"frames": 8, "events": [{"at": 2, "click_target": "Add"}, {"at": 4, "click_target": "Add"}]}"#,
    )
    .unwrap();
    let (out, err, code) = petal_in(
        &dir,
        &[
            "run",
            "--host",
            "ui-headless",
            "--scenario",
            "s.json",
            "app.ptl",
        ],
    );
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("text \"Count: 2\""), "{out}");

    // `--json`: one record per frame, as petal-ui-run writes them.
    let (out, _, code) = petal_in(
        &dir,
        &[
            "run",
            "--host",
            "ui-headless",
            "--scenario",
            "s.json",
            "--json",
            "app.ptl",
        ],
    );
    assert_eq!(code, 0);
    let last: serde_json::Value = serde_json::from_str(out.lines().last().unwrap()).unwrap();
    assert_eq!(last["frame"], 7);
    assert_eq!(last["state"]["count"], 2);
}

#[test]
fn a_scenario_types_text_and_presses_keys() {
    let dir = app("ui-host-keys", "app.ptl", TODO);
    std::fs::write(
        dir.join("s.json"),
        r#"{"frames": 6, "events": [{"at": 1, "text": "milkk"}, {"at": 2, "key": "backspace"}, {"at": 3, "key": "return"}]}"#,
    )
    .unwrap();
    let (out, err, code) = petal_in(
        &dir,
        &[
            "run",
            "--host",
            "ui-headless",
            "--scenario",
            "s.json",
            "app.ptl",
        ],
    );
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("frame 1: input text \"milkk\" (whole)\n  text \"> milkk\" at "), "{out}");
    assert!(out.contains("frame 2: input key \"backspace\" (whole)\n  text \"> milk\" at "), "{out}");
    assert!(
        out.contains("  text \"milk\" at 20,60 size 16 width 38\n  state draft=\"\"\n  state items=[\"milk\"]\n"),
        "{out}"
    );
}

#[test]
fn a_letter_key_types_its_letter_and_an_unknown_field_is_an_error() {
    let dir = app("ui-host-letter", "app.ptl", TODO);
    std::fs::write(
        dir.join("s.json"),
        r#"{"frames": 4, "events": [{"at": 1, "key": "o"}, {"at": 2, "key_down": "shift"}, {"at": 2, "key": "k"}]}"#,
    )
    .unwrap();
    let args = ["run", "--host", "ui-headless", "--scenario", "s.json", "app.ptl"];
    let (out, err, code) = petal_in(&dir, &args);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("frame 1: input key \"o\" (whole)\n  text \"> o\" at "), "{out}");
    assert!(out.contains("frame 2: input key_down \"shift\", key \"k\" (whole)\n  text \"> oK\" at "), "{out}");
    std::fs::write(
        dir.join("s.json"),
        r#"{"events": [{"at": 1, "type": "hi"}]}"#,
    )
    .unwrap();
    let (_, err, code) = petal_in(&dir, &args);
    assert_eq!(code, 2);
    assert!(err.contains("unknown event field `type`"), "{err}");
}

#[test]
fn inline_code_runs_under_the_host() {
    let dir = fresh_dir("ui-host-inline");
    let code_text = "import ui\nstate n = 0\nn += 1\ndraw_text(\"n={n}\", 10, 10, 14, :ffffff)\n";
    let (out, err, code) = petal_in(
        &dir,
        &["run", "--host", "ui-headless", "--frames", "2", "-e", code_text],
    );
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("frame 1 (whole)\n  text \"n=2\" at 10,10 size 14 width 25"), "{out}");
}

#[test]
fn a_click_on_a_target_nothing_registered_fails_the_run() {
    let dir = app("ui-host-missing", "app.ptl", COUNTER);
    std::fs::write(
        dir.join("s.json"),
        r#"{"frames": 3, "events": [{"at": 1, "click_target": "Nope"}]}"#,
    )
    .unwrap();
    let (out, _, code) = petal_in(
        &dir,
        &[
            "run",
            "--host",
            "ui-headless",
            "--scenario",
            "s.json",
            "app.ptl",
        ],
    );
    assert_eq!(code, 1);
    assert!(
        out.contains("error scenario: no ui target named \"Nope\""),
        "{out}"
    );
}

#[test]
fn test_with_the_host_runs_a_ui_files_tests() {
    let dir = app("ui-host-test", "app.ptl", COUNTER);
    let (out, err, code) = petal_in(&dir, &["test", "app.ptl"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(
        out.contains("petal test --host ui-headless app.ptl"),
        "{out}"
    );

    let (out, err, code) = petal_in(&dir, &["test", "--host", "ui-headless", "app.ptl"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("1 passed"), "{out}");
}

#[test]
fn an_unknown_host_is_refused_with_the_ones_there_are() {
    let dir = app("ui-host-unknown", "app.ptl", COUNTER);
    let (_, err, code) = petal_in(&dir, &["run", "--host", "sdl", "app.ptl"]);
    assert_eq!(code, 1);
    assert!(
        err.contains("Unknown host 'sdl'. This petal has: ui-headless"),
        "{err}"
    );
}

const CLICK_ADD: &str = r#"{"frames": 4, "events": [{"at": 1, "click_target": "Add"}]}"#;

/// Under a session an app's state carries from run to run, and a frozen one is
/// a place every scenario can start from.
#[test]
fn a_session_keeps_an_apps_state_and_replays_a_frozen_one() {
    let dir = app("ui-host-session", "app.ptl", COUNTER);
    std::fs::write(dir.join("petal.toml"), "[package]\nname = \"proj\"\n").unwrap();
    std::fs::write(dir.join("s.json"), CLICK_ADD).unwrap();
    let petal = |args: &[&str]| {
        let mut all = vec!["--session", "s"];
        all.extend(args);
        let (out, err, code) = petal_in(&dir, &all);
        assert_eq!(code, 0, "{args:?}: {err}");
        (out, err)
    };
    let run = |extra: &[&str]| {
        let mut args = vec!["run", "--host", "ui-headless", "--scenario", "s.json"];
        args.extend(extra);
        args.push("app.ptl");
        petal(&args)
    };
    let (_, err, code) = petal_in(&dir, &["session", "start", "s"]);
    assert_eq!(code, 0, "{err}");

    let (out, _) = run(&[]);
    assert!(out.starts_with("frame 0\n  text \"Count: 0\""), "{out}");
    let (out, _) = run(&[]);
    assert!(out.starts_with("frame 0\n  text \"Count: 1\""), "{out}");
    assert!(out.contains("state count=2"), "{out}");

    petal(&["session", "state", "fork", "default", "two", "--freeze"]);
    for _ in 0..2 {
        let (out, err) = run(&["--state", "two"]);
        assert!(out.starts_with("frame 0\n  text \"Count: 2\""), "{out}");
        assert!(out.contains("state count=3"), "{out}");
        assert!(err.contains("frozen"), "{err}");
    }
    let (out, _) = run(&["--no-state"]);
    assert!(out.starts_with("frame 0\n  text \"Count: 0\""), "{out}");

    // A scenario that exists only in the session is found there.
    petal(&["session", "write", "only.json", "--content", r#"{"frames": 1}"#]);
    assert!(!dir.join("only.json").exists());
    let (out, _) = petal(&["run", "--host", "ui-headless", "--scenario", "only.json", "app.ptl"]);
    assert!(out.contains("Count: 2") && !out.contains("frame 1"), "{out}");
}

#[test]
fn state_storage_keeps_an_apps_state_and_a_failed_run_does_not_write_it() {
    let source = "import ui\nstate n = 0\nn += 1\nif n == 5 then print([1][9]) end\n";
    let dir = app("ui-host-storage", "app.ptl", source);
    let run = |frames: &str| {
        petal_in(
            &dir,
            &["run", "--host", "ui-headless", "--state-storage", "st.json", "--frames", frames, "app.ptl"],
        )
    };
    let (out, err, code) = run("2");
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("state n=2"), "{out}");
    let saved = std::fs::read_to_string(dir.join("st.json")).unwrap();
    // Frame 2 of this run is the fifth in all, and raises.
    let (out, _, code) = run("9");
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("frame 0\n  state n=3"), "{out}");
    assert_eq!(std::fs::read_to_string(dir.join("st.json")).unwrap(), saved);

    let (_, err, code) = petal_in(&dir, &["run", "--host", "ui-headless", "--state", "x", "app.ptl"]);
    assert_ne!(code, 0);
    assert!(err.contains("--session"), "{err}");
}

/// The events the parser takes, as its own error lists them, are all in the
/// help page.
#[test]
fn the_help_page_lists_every_scenario_event() {
    let dir = app("ui-host-events", "app.ptl", COUNTER);
    std::fs::write(dir.join("s.json"), r#"{"events": [{"at": 1, "nope": 1}]}"#).unwrap();
    let (_, err, code) = petal_in(&dir, &["run", "--host", "ui-headless", "--scenario", "s.json", "app.ptl"]);
    assert_eq!(code, 2, "{err}");
    let list = err.split("(expected one of ").nth(1).unwrap().split(')').next().unwrap();
    let (help, _, _) = petal_in(&dir, &["help", "run"]);
    for event in list.split(", ") {
        let (json, prose) = (format!("\"{event}\""), format!(" {event} "));
        assert!(help.contains(&json) || help.contains(&prose), "`{event}` is not in petal help run");
    }
}

/// An app in several files, as `petal help modules` says to write one.
fn shop(tag: &str) -> std::path::PathBuf {
    let dir = app(
        tag,
        "main.ptl",
        "import ui\nimport ./store: cart, add\n\
         if key_pressed(\"a\") then add() end\n\
         if key_pressed(\"down\") then focus_request(\"list\") end\n\
         for i in range(8) do draw_text(\"row {i}\", 0, i * 20, 14, :ffffff) end\n\
         draw_text(\"cart: {len(get cart)}\", 0, 200, 14, :ffffff)\n",
    );
    std::fs::write(
        dir.join("store.ptl"),
        "pub state var cart = []\npub fn add()\n  print(\"added\")\n  set cart = append(get cart, 1)\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("s.json"),
        r#"{"frames": 12, "events": [{"at": 2, "key": "a"}, {"at": 4, "key": "x"}, {"at": 6, "key": "down"}]}"#,
    )
    .unwrap();
    dir
}

#[test]
fn a_run_prints_what_each_frame_changed_with_its_input_the_focus_and_the_modules_state() {
    let dir = shop("ui-host-changes");
    let args = ["run", "--host", "ui-headless", "--scenario", "s.json", "main.ptl"];
    let (out, err, code) = petal_in(&dir, &args);
    assert_eq!(code, 0, "{err}");
    let (first, rest) = out.split_once("frame 1: same as frame 0\n").expect(&out);
    assert!(first.contains("text \"row 7\"") && first.ends_with("  state store.cart=[]\n"), "{first}");
    assert_eq!(
        rest,
        "frame 2: input key \"a\"\n\
         \x20 - text \"cart: 0\" at 0,200 size 14 width 59\n\
         \x20 + text \"cart: 1\" at 0,200 size 14 width 59\n\
         \x20 - state store.cart=[]\n\
         \x20 + state store.cart=[1]\n\
         \x20 print added\n\
         frame 3: same as frame 2\n\
         frame 4: input key \"x\"\n\
         \x20 (nothing changed)\n\
         frame 5: same as frame 4\n\
         frame 6: input key \"down\"\n\
         \x20 + focus \"list\"\n\
         frames 7-11: same as frame 6\n"
    );
    // The same module of a named package is the same state.
    std::fs::write(dir.join("petal.toml"), "[package]\nname = \"shop\"\n").unwrap();
    assert_eq!(petal_in(&dir, &args).0, out);
}

#[test]
fn a_run_prints_the_pointers_shape_only_while_it_is_not_the_default_one() {
    let dir = app(
        "ui-host-cursor",
        "app.ptl",
        "import ui\n\
         let r = rect(10, 10, 100, 20)\n\
         draw_text(\"Read\", 10, 10, 14, :ffffff)\n\
         draw_text(\"more\", 60, 10, 14, :ffffff)\n\
         if interact(r, \"link\").hover then set_cursor(\"pointer\") end\n",
    );
    std::fs::write(
        dir.join("s.json"),
        r#"{"frames": 9, "events": [{"at": 2, "mouse_move": [20, 20]}, {"at": 6, "mouse_move": [300, 300]}]}"#,
    )
    .unwrap();
    let args = ["run", "--host", "ui-headless", "--scenario", "s.json"];
    let (out, err, code) = petal_in(&dir, &[&args[..], &["app.ptl"]].concat());
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        out,
        "frame 0\n\
         \x20 text \"Read\" at 10,10 size 14 width 34\n\
         \x20 text \"more\" at 60,10 size 14 width 34\n\
         frame 1: same as frame 0\n\
         frame 2: input mouse_move [20,20]\n\
         \x20 + cursor \"pointer\"\n\
         frames 3-5: same as frame 2\n\
         frame 6: input mouse_move [300,300]\n\
         \x20 - cursor \"pointer\"\n\
         frames 7-8: same as frame 6\n"
    );

    // The records have the field on those frames alone.
    let (out, _, _) = petal_in(&dir, &[&args[..], &["--json", "app.ptl"]].concat());
    let records = out.lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap());
    let shapes: Vec<Option<String>> =
        records.map(|r| r.get("cursor").map(|c| c.as_str().unwrap().to_string())).collect();
    let hand = Some("pointer".to_string());
    assert_eq!(shapes[1..7], [None, hand.clone(), hand.clone(), hand.clone(), hand, None]);
}

#[test]
fn show_prints_the_frames_asked_for_whole() {
    let dir = shop("ui-host-show");
    let run = |extra: &[&str]| {
        let mut args = vec!["run", "--host", "ui-headless", "--scenario", "s.json"];
        args.extend(extra);
        args.push("main.ptl");
        petal_in(&dir, &args)
    };
    let (out, err, code) = run(&["--show", "2,last,40"]);
    assert_eq!(code, 0, "{err}");
    let heads: Vec<&str> = out.lines().filter(|l| l.starts_with("frame")).collect();
    assert_eq!(heads, ["frame 2: input key \"a\"", "frame 11"]);
    assert_eq!(out.matches("text \"row 7\"").count(), 2, "{out}");
    assert!(err.contains("frame 40: not run; the run ended with frame 11"), "{err}");

    // The records themselves, with --json.
    let (out, _, _) = run(&["--show", "6", "--json"]);
    let record: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!((&record["frame"], &record["focus"]), (&6.into(), &"list".into()));

    // A frame that failed is always printed.
    std::fs::write(dir.join("s.json"), r#"{"frames": 9, "events": [{"at": 3, "click_target": "Pay"}]}"#).unwrap();
    let (out, err, code) = run(&["--show", "7"]);
    assert_eq!(code, 1);
    assert!(out.starts_with("frame 3: input click_target \"Pay\"\n  error scenario: "), "{out}");
    assert!(err.contains("frame 7: not run; the run stopped at frame 3"), "{err}");

    let (_, err, code) = run(&["--show", "later"]);
    assert_eq!(code, 2);
    assert!(err.contains("--show takes frame numbers"), "{err}");
}

/// A label wider than its button, and two texts on one another.
#[test]
fn layout_reports_text_that_does_not_fit() {
    let d = app(
        "layout",
        "app.ptl",
        "import ui\nui_target(\"add\", rect(10, 10, 40, 20))\ndraw_text(\"Add an item\", 12, 12, 10, :ffffff)\n\
         draw_text(\"one\", 10, 60, 10, :ffffff)\ndraw_text(\"two\", 20, 62, 10, :ffffff)\n",
    );
    let run = |extra: &[&str]| {
        let mut args = vec!["run", "--host", "ui-headless", "--frames", "1"];
        args.extend_from_slice(extra);
        args.push("app.ptl");
        petal_in(&d, &args)
    };
    let (out, err, code) = run(&["--layout"]);
    assert_eq!((err.as_str(), code), ("", 0));
    assert_eq!(
        out,
        "frame 0\n\
         \x20 text \"Add an item\" at 12,12 size 10 width 66\n\
         \x20 text \"one\" at 10,60 size 10 width 18\n\
         \x20 text \"two\" at 20,62 size 10 width 18\n\
         \x20 layout: text \"Add an item\" runs 28 px out of target \"add\"\n\
         \x20 layout: text \"one\" and text \"two\" overlap by 8x8 px\n"
    );
    assert!(!run(&[]).0.contains("layout:"));
}

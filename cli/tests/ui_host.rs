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
        out.starts_with("frame 0\n  text \"Count: 0\" at 20,20 size 24\n"),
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
    assert!(out.contains("frame 1\n  text \"> milkk\" at "), "{out}");
    assert!(out.contains("frame 2\n  text \"> milk\" at "), "{out}");
    assert!(
        out.contains("  text \"milk\" at 20,60 size 16\n  state draft=\"\" items=[\"milk\"]"),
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
    assert!(out.contains("frame 1\n  text \"> o\" at "), "{out}");
    assert!(out.contains("frame 2\n  text \"> oK\" at "), "{out}");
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
    assert!(out.contains("frame 1\n  text \"n=2\" at 10,10 size 14"), "{out}");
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

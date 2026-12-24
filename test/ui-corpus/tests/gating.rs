//! The frame gate: a frame whose inputs are exactly what the last run read,
//! and whose last run settled, is skipped and its output retained.
//!
//! Two kinds of test. The first pins the gate's *semantics* on small scripts:
//! what makes a frame run (a read binding moving, a `state` write, the clock,
//! randomness, host data) and what does not. The second is the differential
//! oracle over the example corpus: every panel app, driven by a monkey
//! scenario, must produce the same commands and state frame-for-frame whether
//! the gate is on or off. A gate that skips a frame it should have run shows
//! up here as a stale frame.

use std::path::{Path, PathBuf};

mod common;
use common::{assert_corpus_is_live, par_corpus};

use petal::policy::RunPolicy;
use petal::run_deps::RunReason;
use petal_ui_headless::harness::Headless;
use petal_ui::host_data::fixture_provider;
use petal_ui_headless::scenario::Scenario;

fn ui(src: &str) -> Headless {
    Headless::with_ui(src).unwrap_or_else(|e| panic!("compile failed: {e}"))
}

/// Run `n` quiet frames and return how many of them ran the script.
fn quiet_runs(ui: &mut Headless, n: usize) -> u64 {
    let before = ui.frames_run;
    for _ in 0..n {
        ui.frame().unwrap();
    }
    ui.frames_run - before
}

#[test]
fn a_script_that_reads_nothing_runs_once_and_is_then_skipped() {
    let mut ui = ui("draw_rect({x: 0, y: 0, w: 10, h: 10}, {r: 1, g: 2, b: 3, a: 255})");
    ui.frame().unwrap();
    assert!(!ui.last_frame_skipped);
    assert_eq!(ui.last_run_reason, Some(RunReason::NoRecord));
    let first = ui.commands.clone();
    assert_eq!(quiet_runs(&mut ui, 10), 0, "nothing read, nothing changes");
    assert!(ui.last_frame_skipped);
    assert_eq!(ui.commands, first, "a skipped frame serves the retained output");
    assert_eq!(ui.frames_run, 1);
    assert_eq!(ui.frames_skipped, 10);
}

#[test]
fn the_gate_can_be_turned_off() {
    let mut ui = ui("draw_rect({x: 0, y: 0, w: 10, h: 10}, {r: 1, g: 2, b: 3, a: 255})");
    ui.set_policy(RunPolicy::REPLAY);
    ui.frame().unwrap();
    assert_eq!(quiet_runs(&mut ui, 5), 5);
    assert_eq!(ui.frames_skipped, 0);
}

#[test]
fn a_read_binding_moving_runs_the_frame_and_an_unread_one_does_not() {
    let mut ui = ui("let x = mouse_x()\n\
                     draw_rect({x: x, y: 0, w: 10, h: 10}, {r: 1, g: 2, b: 3, a: 255})");
    ui.mouse_move(5, 5);
    ui.frame().unwrap();
    assert_eq!(quiet_runs(&mut ui, 3), 0);

    // Vertical motion only: mouse_y is bound but never read.
    ui.mouse_move(5, 50);
    ui.frame().unwrap();
    assert!(ui.last_frame_skipped, "mouse_y was never read");

    ui.mouse_move(7, 50);
    ui.frame().unwrap();
    assert!(!ui.last_frame_skipped);
    let sym = ui.env.intern_symbol("mouse_x");
    assert_eq!(ui.last_run_reason, Some(RunReason::BindingChanged(sym)));
    assert!(matches!(
        ui.commands[0],
        petal_ui::draw::DrawCommand::Rect { x: 7, .. }
    ));
}

#[test]
fn hover_probes_run_only_when_the_pointer_moves() {
    let mut ui = ui("let r = {x: 0, y: 0, w: 50, h: 50}\n\
                     let c = if hovered(r) then {r: 9, g: 9, b: 9, a: 255} else {r: 1, g: 1, b: 1, a: 255} end\n\
                     draw_rect(r, c)");
    ui.mouse_move(100, 100);
    ui.frame().unwrap();
    assert_eq!(quiet_runs(&mut ui, 4), 0);
    ui.mouse_move(10, 10);
    ui.frame().unwrap();
    assert!(!ui.last_frame_skipped);
    assert!(matches!(
        ui.commands[0],
        petal_ui::draw::DrawCommand::Rect { r: 9, g: 9, b: 9, .. }
    ));
    assert_eq!(quiet_runs(&mut ui, 4), 0);
}

#[test]
fn a_state_write_that_changes_the_slot_keeps_the_frame_running() {
    let mut ui = ui("import vec2; state n = 0\n\
                     n = n + 1\n\
                     draw_text(\"{n}\", vec2(0, 0), 12, {r: 1, g: 1, b: 1, a: 255})");
    ui.frame().unwrap();
    assert_eq!(quiet_runs(&mut ui, 5), 5, "a counter never settles");
    assert_eq!(ui.last_run_reason, Some(RunReason::StateUnsettled));
    assert_eq!(ui.state_int("n"), Some(6));
}

#[test]
fn a_state_write_of_an_equal_value_settles() {
    // Rewritten every frame, but with the value it already holds.
    let mut ui = ui("import vec2; state n = 0\n\
                     n = mouse_x() * 0\n\
                     draw_text(\"{n}\", vec2(0, 0), 12, {r: 1, g: 1, b: 1, a: 255})");
    ui.frame().unwrap();
    // Frame 1 created the slot, so frame 2 runs once more; then it is quiet.
    ui.frame().unwrap();
    assert_eq!(quiet_runs(&mut ui, 5), 0);
}

#[test]
fn a_record_rebuilt_with_equal_contents_settles() {
    let mut ui = ui("import vec2; state r = {a: 1, b: \"x\"}\n\
                     r = {a: 1, b: \"x\"}\n\
                     draw_text(\"{r.a}\", vec2(0, 0), 12, {r: 1, g: 1, b: 1, a: 255})");
    ui.frame().unwrap();
    ui.frame().unwrap();
    assert_eq!(quiet_runs(&mut ui, 5), 0, "records compare by content for the gate");
}

#[test]
fn a_state_var_set_is_seen_through_the_cell() {
    let mut ui = ui("import vec2; state var n = 0\n\
                     if mouse_pressed(0) then set n = get n + 1 end\n\
                     draw_text(\"{get n}\", vec2(0, 0), 12, {r: 1, g: 1, b: 1, a: 255})");
    ui.frame().unwrap();
    ui.frame().unwrap();
    assert_eq!(quiet_runs(&mut ui, 3), 0);

    ui.click(5, 5).unwrap();
    assert_eq!(ui.state_int("n"), Some(1));
    // The release edge runs one more frame (mouse_buttons_pressed changed),
    // then the frame settles at the new value.
    ui.frame().unwrap();
    assert_eq!(quiet_runs(&mut ui, 3), 0);
    assert!(matches!(&ui.commands[0], petal_ui::draw::DrawCommand::Text { text, .. } if text == "1"));
}

#[test]
fn a_state_var_written_every_frame_never_settles() {
    let mut ui = ui("import vec2; state var n = 0\n\
                     set n = get n + 1\n\
                     draw_text(\"{get n}\", vec2(0, 0), 12, {r: 1, g: 1, b: 1, a: 255})");
    ui.frame().unwrap();
    assert_eq!(quiet_runs(&mut ui, 5), 5);
    assert_eq!(ui.state_int("n"), Some(6));
}

#[test]
fn an_in_place_accumulator_is_a_change() {
    // The top-level `state xs = []` + `xs = append(xs, …)` idiom is rewritten
    // to mutate the slot's list in place, so old and new share a heap id; the
    // gate must still see the write as a change.
    let mut ui = ui("import vec2; state xs = []\n\
                     if key_pressed(\"a\") then xs = append(xs, len(xs)) end\n\
                     draw_text(\"{len(xs)}\", vec2(0, 0), 12, {r: 1, g: 1, b: 1, a: 255})");
    ui.frame().unwrap();
    ui.frame().unwrap();
    assert_eq!(quiet_runs(&mut ui, 3), 0);
    ui.key("a").unwrap();
    assert!(!ui.last_frame_skipped);
    assert!(matches!(&ui.commands[0], petal_ui::draw::DrawCommand::Text { text, .. } if text == "1"));
    // Release edge, then quiet.
    ui.frame().unwrap();
    assert_eq!(quiet_runs(&mut ui, 3), 0);

    let mut acc = self::ui("import vec2; state xs = []\n\
                     xs = append(xs, 1)\n\
                     draw_text(\"{len(xs)}\", vec2(0, 0), 12, {r: 1, g: 1, b: 1, a: 255})");
    acc.frame().unwrap();
    assert_eq!(quiet_runs(&mut acc, 4), 4, "appending every frame never settles");
    assert!(matches!(&acc.commands[0], petal_ui::draw::DrawCommand::Text { text, .. } if text == "5"));
}

#[test]
fn the_clock_and_randomness_keep_a_frame_running() {
    let mut ui = ui("import vec2; draw_text(\"{time()}\", vec2(0, 0), 12, {r: 1, g: 1, b: 1, a: 255})");
    ui.frame().unwrap();
    assert_eq!(quiet_runs(&mut ui, 3), 3);
    let sym = ui.env.intern_symbol("time");
    assert_eq!(ui.last_run_reason, Some(RunReason::BindingChanged(sym)));

    let mut rng = self::ui("import vec2; draw_text(\"{random(0, 1)}\", vec2(0, 0), 12, {r: 1, g: 1, b: 1, a: 255})");
    rng.env.set_seed(1);
    rng.frame().unwrap();
    assert_eq!(quiet_runs(&mut rng, 3), 3);
    assert_eq!(rng.last_run_reason, Some(RunReason::RngConsumed));
}

#[test]
fn host_data_reads_re_run_when_the_host_reports_a_change() {
    let mut ui = ui("import vec2; let d = host_data(\"n\", \"\")\n\
                     draw_text(\"{d}\", vec2(0, 0), 12, {r: 1, g: 1, b: 1, a: 255})");
    let fixtures = |n: i64| {
        fixture_provider(&serde_json::json!([{ "kind": "n", "arg": "", "value": n }])).unwrap()
    };
    ui.set_data_provider(fixtures(1));
    ui.frame().unwrap();
    assert_eq!(quiet_runs(&mut ui, 3), 0, "a fixture does not change on its own");
    assert!(ui.env.run_deps(ui.stack_id()).is_some_and(|d| d.host_read()));

    ui.set_data_provider(fixtures(2));
    ui.frame().unwrap();
    assert_eq!(ui.last_run_reason, Some(RunReason::HostDataChanged));
    assert!(matches!(&ui.commands[0], petal_ui::draw::DrawCommand::Text { text, .. } if text == "2"));
    assert_eq!(quiet_runs(&mut ui, 3), 0);
}

#[test]
fn invalidate_forces_exactly_one_run() {
    let mut ui = ui("draw_rect({x: 0, y: 0, w: 10, h: 10}, {r: 1, g: 2, b: 3, a: 255})");
    ui.frame().unwrap();
    assert_eq!(quiet_runs(&mut ui, 2), 0);
    ui.invalidate();
    ui.frame().unwrap();
    assert_eq!(ui.last_run_reason, Some(RunReason::Forced));
    assert_eq!(quiet_runs(&mut ui, 2), 0);
}

#[test]
fn setting_state_from_the_host_forces_a_run() {
    let mut ui = ui("import vec2; state n = 0\n\
                     draw_text(\"{n}\", vec2(0, 0), 12, {r: 1, g: 1, b: 1, a: 255})");
    ui.frame().unwrap();
    ui.frame().unwrap();
    assert_eq!(quiet_runs(&mut ui, 2), 0);
    let (pid, sid) = (ui.program_id(), ui.stack_id());
    ui.env
        .set_state_from_json(pid, sid, "n", &serde_json::json!(7))
        .unwrap();
    ui.frame().unwrap();
    assert_eq!(ui.last_run_reason, Some(RunReason::Forced));
    assert!(matches!(&ui.commands[0], petal_ui::draw::DrawCommand::Text { text, .. } if text == "7"));
}

#[test]
fn a_failing_frame_is_gated_like_any_other() {
    let mut ui = ui("let x = mouse_x()\n\
                     if x > 10 then error(\"too far\") end\n\
                     draw_rect({x: x, y: 0, w: 10, h: 10}, {r: 1, g: 2, b: 3, a: 255})");
    ui.mouse_move(20, 0);
    assert!(ui.frame().is_err());
    // Same inputs, same failure: no point re-running.
    assert!(ui.frame().is_ok(), "a skipped frame reports no error");
    assert!(ui.last_frame_skipped);
    ui.mouse_move(5, 0);
    assert!(ui.frame().is_ok());
    assert!(!ui.last_frame_skipped);
}

// ── Clock values: `time()` knows when a question about it expires ────────
//
// `time()` is a float that knows it is moving (`petal::ramp`). A comparison
// or a rounding of it gives the gate a deadline, so the obvious code sleeps;
// `before`, `after`, `phase` and `progress` are that code with a name.

#[test]
fn a_plain_time_comparison_sleeps_until_it_flips() {
    // The toast, written the way a frame loop writes it.
    let mut ui = ui("state shown_at = -99.0\n\
                     if mouse_pressed(0) then shown_at = time() end\n\
                     if time() - shown_at < 2.0 then draw_rect({x: 0, y: 0, w: 10, h: 10}, {r: 1, g: 2, b: 3, a: 255}) end");
    ui.frame().unwrap();
    assert_eq!(quiet_runs(&mut ui, 30), 0, "no toast, no deadline");
    ui.click(5, 5).unwrap();
    assert_eq!(ui.commands.len(), 1, "the toast is up");
    let up = quiet_runs(&mut ui, 300);
    assert!(up <= 5, "ran {up} of 300 frames for one toast");
    assert!(ui.commands.is_empty(), "and it came down");
    assert_eq!(ui.last_run_reason, None);
}

#[test]
fn a_plain_blink_wakes_once_per_step() {
    let mut ui = ui("if int(time() * 2) % 2 == 0 then draw_rect({x: 0, y: 0, w: 2, h: 10}, {r: 1, g: 2, b: 3, a: 255}) end");
    ui.frame().unwrap();
    let runs = quiet_runs(&mut ui, 300);
    // Ten steps in five seconds. A deadline is set a hair early, so a frame
    // that lands just before a step runs too.
    assert!((9..=20).contains(&runs), "ran {runs} of 300 frames");
    assert_eq!(ui.last_run_reason, Some(RunReason::Deadline));
}

#[test]
fn a_moving_value_on_screen_runs_every_frame() {
    // Nothing to ask: the clock itself is drawn.
    let mut ui = ui("import vec2\ndraw_text(\"{time()}\", vec2(0, 0), 12, {r: 1, g: 1, b: 1, a: 255})");
    ui.frame().unwrap();
    assert_eq!(quiet_runs(&mut ui, 60), 60);
    let time = ui.env.intern_symbol("time");
    assert_eq!(ui.last_run_reason, Some(RunReason::BindingChanged(time)));
}

#[test]
fn a_time_stored_in_state_is_the_time_it_was() {
    let mut ui = ui("import vec2\nstate at = -1.0\n\
                     if mouse_pressed(0) then at = time() end\n\
                     draw_text(\"{at}\", vec2(0, 0), 12, {r: 1, g: 1, b: 1, a: 255})");
    ui.frame().unwrap();
    ui.click(5, 5).unwrap();
    // The run after the write sees the new state; then nothing moves.
    quiet_runs(&mut ui, 2);
    let shown = ui.commands.clone();
    assert_eq!(quiet_runs(&mut ui, 60), 0, "a stored time does not move");
    assert_eq!(ui.commands, shown);
}

#[test]
fn before_runs_again_at_its_deadline_and_not_between() {
    // A two-second toast: the script asks the clock a question whose answer
    // holds until a known time, so it runs once when the toast goes up and
    // once when it comes down, not on the 120 frames between.
    let mut ui = ui("state shown_at = -99.0\n\
                     if mouse_pressed(0) then shown_at = time() end\n\
                     if before(shown_at + 2.0) then draw_rect({x: 0, y: 0, w: 10, h: 10}, {r: 1, g: 2, b: 3, a: 255}) end");
    ui.frame().unwrap();
    assert_eq!(quiet_runs(&mut ui, 30), 0, "no toast, no deadline");
    ui.click(5, 5).unwrap();
    assert_eq!(ui.commands.len(), 1, "the toast is up");
    let up = quiet_runs(&mut ui, 300);
    assert!(up <= 5, "ran {up} of 300 frames for one toast");
    assert!(ui.commands.is_empty(), "and it came down");
    assert_eq!(ui.last_run_reason, None);
}

#[test]
fn phase_wakes_once_per_step() {
    // A caret blinking twice a second: 10 steps in 5 seconds, not 300 runs.
    let mut ui = ui("if phase(0.5) % 2 == 0 then draw_rect({x: 0, y: 0, w: 2, h: 10}, {r: 1, g: 2, b: 3, a: 255}) end");
    ui.frame().unwrap();
    let runs = quiet_runs(&mut ui, 300);
    assert!((9..=20).contains(&runs), "ran {runs} of 300 frames");
    assert_eq!(ui.last_run_reason, Some(RunReason::Deadline));
}

#[test]
fn progress_ticks_only_while_the_animation_runs() {
    // A 0.5 s fade after a click runs every frame for its 30 frames, then
    // stops for good.
    let mut ui = ui("state at = -99.0\n\
                     if mouse_pressed(0) then at = time() end\n\
                     let a = 1.0 - progress(at, 0.5)\n\
                     draw_rect({x: 0, y: 0, w: int(a * 100), h: 10}, {r: 1, g: 2, b: 3, a: 255})");
    ui.frame().unwrap();
    assert_eq!(quiet_runs(&mut ui, 30), 0, "nothing animating");
    ui.click(5, 5).unwrap();
    let fading = quiet_runs(&mut ui, 120);
    // At most the fade's 30 frames, and only those on which `int(a * 100)`
    // comes out different: the rounding has its own deadline.
    assert!((20..=34).contains(&fading), "ran {fading} of 120 frames");
    assert_eq!(quiet_runs(&mut ui, 60), 0, "the fade is over");
}

#[test]
fn deadline_gated_frames_reproduce_every_frame_runs() {
    let src = "state flash = -99.0\n\
               if mouse_pressed(0) then flash = time() end\n\
               let fade = 1.0 - progress(flash, 0.3)\n\
               let caret = phase(0.4) % 2 == 0\n\
               if before(flash + 1.0) then draw_rect({x: int(fade * 50), y: 0, w: 10, h: 10}, {r: 1, g: 2, b: 3, a: 255}) end\n\
               if caret then draw_rect({x: 0, y: 20, w: 2, h: 10}, {r: 1, g: 2, b: 3, a: 255}) end";
    let mut gated = ui(src);
    let mut every = ui(src);
    every.set_policy(RunPolicy::BASELINE);
    for f in 0..400 {
        if f == 40 || f == 130 || f == 300 {
            gated.click(5, 5).unwrap();
            every.click(5, 5).unwrap();
        } else {
            gated.frame().unwrap();
            every.frame().unwrap();
        }
        assert_eq!(gated.commands, every.commands, "frame {f}");
    }
    assert!(gated.frames_run < 150, "ran {} of 400", gated.frames_run);
}

#[test]
fn focus_and_drop_marks_do_not_read_the_frame_count() {
    // `focus_owner`, `drag_update` and the modal ask "was this set during this
    // run?". That used to read `frame_count()`, which made every app with a
    // text field or a list run every frame.
    let mut ui = ui("let fc = focus_owner()\n\
                     let ds = drag_update(drag_state(), 1, {x: 0, y: 0, w: 10, h: 10})\n\
                     draw_rect({x: 0, y: 0, w: 10, h: 10}, {r: 1, g: 2, b: 3, a: 255})");
    ui.frame().unwrap();
    ui.frame().unwrap();
    assert_eq!(quiet_runs(&mut ui, 30), 0);
}

#[test]
fn prelude_widgets_settle_on_a_quiet_frame() {
    // Widgets that animate toward a target (a toggle's knob) must stop
    // reading the clock once they arrive, or every panel with one would tick
    // forever.
    let mut ui = ui("state on = false\n\
                     state pos = 0.0\n\
                     pos = approach(pos, if on then 1.0 else 0.0 end, 16.0)\n\
                     if clicked({x: 0, y: 0, w: 40, h: 20}) then on = !on end\n\
                     draw_rect({x: int(pos * 20), y: 0, w: 20, h: 20}, {r: 1, g: 1, b: 1, a: 255})");
    ui.frame().unwrap();
    ui.frame().unwrap();
    assert_eq!(quiet_runs(&mut ui, 5), 0, "settled: nothing to animate");
    ui.click(5, 5).unwrap();
    // Animating toward 1.0: runs until it snaps.
    let animating = quiet_runs(&mut ui, 60);
    assert!(animating > 3 && animating < 60, "ran {animating} of 60 frames");
    assert_eq!(quiet_runs(&mut ui, 5), 0, "settled again");
    assert!(matches!(ui.commands[0], petal_ui::draw::DrawCommand::Rect { x: 20, .. }));
}

// ── Differential oracle over the example corpus ──────────────────────────


fn drive(app: &Path, includes: &[PathBuf], gate: bool, seed: u64, frames: usize) -> (Vec<String>, u64) {
    let size = (800, 600);
    let mut ui = petal_ui_corpus::panel(app, size.0, size.1, includes)
        .unwrap_or_else(|e| panic!("{}: {e}", app.display()));
    ui.env.set_seed(seed);
    // `fast` against `replay`: the same run with and without the gate.
    ui.set_policy(if gate { RunPolicy::FAST } else { RunPolicy::REPLAY });
    let scenario = Scenario::monkey(seed, frames, size);
    let mut records = Vec::with_capacity(frames);
    for frame in 0..frames {
        scenario.apply(&mut ui, frame);
        let outcome = ui.frame().map(|_| ());
        let record = serde_json::json!({
            "commands": ui.commands,
            "state": ui.state(),
            "error": outcome.err(),
        });
        records.push(record.to_string());
    }
    (records, ui.frames_skipped)
}

#[test]
fn gated_frames_reproduce_ungated_frames_across_the_corpus() {
    // One monkey seed over 45 frames, every app on its own core.
    let frames = 45;
    let seed = 1u64;
    let skipped = par_corpus(|app, includes| {
        let (full, _) = drive(app, includes, false, seed, frames);
        let (gated, skipped) = drive(app, includes, true, seed, frames);
        assert_corpus_is_live(app, &full);
        for (i, (a, b)) in full.iter().zip(&gated).enumerate() {
            assert!(
                a == b,
                "{} seed {seed}: frame {i} differs under the gate\nfull:  {}\ngated: {}",
                app.display(),
                &a[..a.len().min(400)],
                &b[..b.len().min(400)],
            );
        }
        skipped
    });
    let skipped_total: u64 = skipped.iter().map(|(_, skipped)| skipped).sum();
    assert!(skipped_total > 0, "the gate never skipped a frame across the corpus");
}

/// The clock bindings a script read on its last run. Reading one obliges the
/// gate to re-run every frame: they move on their own.
fn clock_reads(ui: &Headless) -> Vec<&str> {
    let Some(deps) = ui.env.run_deps(ui.stack_id()) else { return Vec::new() };
    let mut names: Vec<&str> = deps
        .bindings_read()
        .filter_map(|sym| ui.env.symbol_name(sym))
        .filter(|name| matches!(*name, "time" | "frame_count" | "dt"))
        .collect();
    names.sort_unstable();
    // An answer it got from the clock expires: it runs again then (a text
    // spinner stepping ten times a second), and sleeps in between.
    if ui.env.next_deadline(ui.stack_id()).is_some() {
        names.push("a deadline");
    }
    names
}

#[test]
fn a_quiet_corpus_idles_unless_it_reads_the_clock() {
    // With no input at all, an app that does not read the clock must settle
    // within a few dozen frames and then skip. All of them, not most: an app
    // that keeps running with nothing moving is asking for frames it does not
    // need, and each one found so far was a few lines to fix.
    //
    // An app that reads `time()`, `dt()` or `frame_count()`, or that waits on
    // a clock deadline (it runs when the deadline comes), cannot idle, and
    // is set aside. What decides that is the bindings the last run *read*, not
    // the reason the gate gave for running it. `run_needed` reports
    // `StateUnsettled` ahead of `BindingChanged`, so an app that integrates
    // the clock into `state` (`pulse = pulse + dt()`, every game here) names
    // no binding in its reason. Sorting by reason counted those 16 apps as
    // able to idle and failing to, which is how this test read "18 of 38"
    // while the gate was doing exactly what it should.
    //
    // Setting the clock readers aside is not a technicality — some of them
    // read it for no good reason, and that costs them the gate entirely. Four
    // Garden GPP apps and every screen of a downstream game UI read `frame_count()` as a
    // once-per-frame cache key. `bloom`'s focus ring did the same until it was
    // changed to a module `var`, which is what lets `bloom-gallery` and both
    // `screens-demo` drawers idle here. So the floor below is on the idle
    // count: a library that starts reading the clock on every frame takes the
    // apps built on it out of the first assertion and into the second.
    /// How one app behaved once left alone.
    enum Quiet {
        Idle,
        ClockDriven(String),
        Restless(String),
    }
    let settled = par_corpus(|app, includes| {
        let mut ui = petal_ui_corpus::panel(app, 800, 600, includes)
            .unwrap_or_else(|e| panic!("{}: {e}", app.display()));
        ui.env.set_seed(1);
        for _ in 0..90 {
            let _ = ui.frame();
        }
        let before = ui.frames_run;
        for _ in 0..30 {
            let _ = ui.frame();
        }
        if ui.frames_run == before {
            return Quiet::Idle;
        }
        let clocks = clock_reads(&ui);
        if clocks.is_empty() {
            Quiet::Restless(format!("{} ({:?})", app.display(), ui.last_run_reason))
        } else {
            Quiet::ClockDriven(format!("{} ({})", app.display(), clocks.join(", ")))
        }
    });
    let mut idle = 0;
    let mut clock_driven = Vec::new();
    let mut restless = Vec::new();
    for (_, quiet) in settled {
        match quiet {
            Quiet::Idle => idle += 1,
            Quiet::ClockDriven(app) => clock_driven.push(app),
            Quiet::Restless(app) => restless.push(app),
        }
    }
    eprintln!("{idle} idle; {} read the clock and cannot:", clock_driven.len());
    for app in &clock_driven {
        eprintln!("  {app}");
    }
    assert!(
        restless.is_empty(),
        "these apps read no clock yet still run after 90 quiet frames:\n  {}",
        restless.join("\n  ")
    );
    assert!(
        idle >= 20,
        "only {idle} apps idle after 90 quiet frames (22 did when this was written); \
         something shared has started reading the clock every frame"
    );
}

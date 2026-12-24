//! Direct manipulation v2 on a Garden panel (docs/internals/direct-manipulation-design.md
//! §4.4): a drag whose position flows through function
//! calls is solved by re-running the frame, the client can say which literals
//! may move, and the answer, applied, puts the shape where the pointer left it.

use std::fs;

use garden_script::{
    apply_rewrites_to, DragFilter, DragOutcomeV2, DragProperty, DragSelector, PanelCmd, PanelHost,
    SourceRewrite,
};

/// A panel on `src` (with the panel imports), traced and checkpointed the
/// way Petal IDE runs it, one frame in.
fn traced(src: &str) -> (PanelHost, String) {
    let source = format!("import ui; import garden; {src}");
    let mut host = PanelHost::from_source("sketch.ptl", &source).unwrap();
    host.set_trace_origins(true);
    host.set_dm_checkpoint(true);
    host.set_dimensions(400, 300);
    host.frame(0.0, 0).unwrap();
    (host, source)
}

fn cmds(host: &mut PanelHost) -> Vec<PanelCmd> {
    host.frame(0.0, 1).unwrap()
}

fn circle_x(cmd: &PanelCmd) -> f32 {
    match cmd {
        PanelCmd::Circle { cx, .. } => *cx,
        other => panic!("not a circle: {other:?}"),
    }
}

/// The top alternative of a v2 outcome, which must have verified.
fn top(outcome: &DragOutcomeV2) -> &[SourceRewrite] {
    match outcome {
        DragOutcomeV2::Alternatives { alternatives, .. } => {
            assert!(alternatives[0].verified, "{alternatives:#?}");
            &alternatives[0].rewrites
        }
        other => panic!("expected alternatives, got {other:?}"),
    }
}

/// Apply `rewrites` to `source`, reload the panel from it, and return the
/// next frame's commands.
fn apply(host: &mut PanelHost, source: &str, rewrites: &[SourceRewrite]) -> (String, Vec<PanelCmd>) {
    let edited = apply_rewrites_to(source, rewrites).unwrap();
    host.reload_source(&edited).unwrap();
    let cmds = cmds(host);
    (edited, cmds)
}

const HELPER: &str = "\n\
fn place(i)\n\
\x20 20 + i * 40\n\
end\n\
clear(0, 0, 0)\n\
for i in range(0, 4) do\n\
\x20 draw_circle(place(i), 50, 10, 200, 90, 90)\n\
end\n";

/// The acceptance case: the circle's x is `place(i)`, a call v1 refuses to
/// look into. v2 solves it into the helper's literals and the shape lands
/// 25px to the right.
#[test]
fn drag_through_helper_v2() {
    let (mut host, source) = traced(HELPER);
    let before = cmds(&mut host);
    // Command 0 is the clear; 2 is the second circle (i = 1, x = 60).
    assert_eq!(circle_x(&before[2]), 60.0);

    let outcome = host.propose_drag_edits_v2(2, 25.0, 0.0, &DragFilter::default());
    let rewrites = top(&outcome).to_vec();
    assert!(
        rewrites.iter().all(|r| r.span.start_line == 2 && r.file.is_none()),
        "the edit is in the helper's body (line 3): {rewrites:#?}"
    );
    let (_, after) = apply(&mut host, &source, &rewrites);
    let moved = circle_x(&after[2]) - circle_x(&before[2]);
    assert!((moved - 25.0).abs() <= 1.0, "moved by {moved}");
}

/// v1 could only solve the last shape a looping call drew, because the trace
/// holds the last iteration's values. v2 keys emits by occurrence, so the
/// first circle of the loop is as draggable as the last.
#[test]
fn any_iteration_of_a_loop_is_draggable() {
    let src = "let spacing = tunable(50)\n\
               let x0 = 20\n\
               clear(10, 10, 10)\n\
               for i in range(0, 3) do\n\
               \x20 draw_rect(x0 + i * spacing, 40, 30, 30, 200, 90, 90)\n\
               end\n";
    let (mut host, source) = traced(src);
    // The middle card (i = 1, at x = 70) — the one v1 refused.
    let outcome = host.propose_drag_edits_v2(2, 20.0, 0.0, &DragFilter::default());
    let rewrites = top(&outcome).to_vec();
    let (_, after) = apply(&mut host, &source, &rewrites);
    match &after[2] {
        PanelCmd::Rect { x, y, .. } => {
            assert!((x - 90).abs() <= 1, "x = {x}");
            assert_eq!(*y, 40, "the drag was horizontal");
        }
        other => panic!("{other:?}"),
    }
    // The config knob is preferred (softly): it is what moves.
    assert!(
        rewrites.iter().any(|r| r.config),
        "the config knob moves: {rewrites:#?}"
    );
}

/// The client's choice is exact: allowing only `x0` moves `x0`, even though
/// the engine would prefer the config knob.
#[test]
fn an_allow_list_chooses_the_variable() {
    let src = "let gap = tunable(30)\n\
               let x0 = 40\n\
               fn slot(i)\n\
               \x20 x0 + i * gap\n\
               end\n\
               clear(0, 0, 0)\n\
               for i in range(0, 3) do\n\
               \x20 draw_circle(slot(i), 60, 8, 255, 255, 255)\n\
               end\n";
    let (mut host, source) = traced(src);
    let start = host.begin_drag_v2(3, &DragFilter::default()).unwrap();
    let names: Vec<&str> = start
        .candidates
        .iter()
        .filter(|c| c.eligible && c.moves)
        .map(|c| c.label.as_str())
        .collect();
    assert!(names.contains(&"gap") && names.contains(&"x0"), "{:#?}", start.candidates);
    assert_eq!(start.base_x, vec![100.0], "slot(2) = 40 + 2 * 30");
    host.cancel_drag_v2();

    let only_x0 = DragFilter {
        allow: vec![DragSelector::parse("x0").unwrap()],
        deny: Vec::new(),
    };
    let outcome = host.propose_drag_edits_v2(3, 12.0, 0.0, &only_x0);
    let rewrites = top(&outcome).to_vec();
    assert_eq!(rewrites.len(), 1, "{rewrites:#?}");
    assert_eq!(rewrites[0].variable.as_deref(), Some("x0"));
    assert_eq!(rewrites[0].new_text, "52");
    let (edited, _) = apply(&mut host, &source, &rewrites);
    assert!(edited.contains("let x0 = 52"), "{edited}");
}

/// Several alternatives come back, ranked, each one verified on its own.
#[test]
fn alternatives_are_listed() {
    let src = "let a = 30\n\
               let b = 20\n\
               fn f()\n\
               \x20 a + b\n\
               end\n\
               draw_circle(f(), 60, 8, 255, 255, 255)\n";
    let (mut host, _) = traced(src);
    match host.propose_drag_edits_v2(0, 10.0, 0.0, &DragFilter::default()) {
        DragOutcomeV2::Alternatives { alternatives, .. } => {
            assert!(alternatives.len() >= 2, "{alternatives:#?}");
            let vars: Vec<Option<&str>> = alternatives
                .iter()
                .map(|a| a.rewrites[0].variable.as_deref())
                .collect();
            assert!(vars.contains(&Some("a")) && vars.contains(&Some("b")), "{vars:?}");
            assert!(alternatives.windows(2).all(|w| w[0].score <= w[1].score || !w[1].verified));
        }
        other => panic!("{other:?}"),
    }
}

/// A drag in progress is previewed with no runs, and the release agrees with
/// the preview.
#[test]
fn preview_then_finish() {
    let (mut host, source) = traced(HELPER);
    host.pin_dm_checkpoint();
    host.begin_drag_v2(2, &DragFilter::default()).unwrap();
    assert!(host.drag_v2_active());
    let preview = host.preview_drag_v2(25.0, 0.0);
    assert!(!preview.is_empty(), "something is predicted to move");
    let previewed = apply_rewrites_to(&source, &preview).unwrap();
    let outcome = host.finish_drag_v2(25.0, 0.0);
    assert!(!host.drag_v2_active(), "the release closes the drag");
    let rewrites = top(&outcome).to_vec();
    let finished = apply_rewrites_to(&source, &rewrites).unwrap();
    // Both edit the helper; the release's numbers are the verified ones.
    let helper_line = |s: &str| s.lines().nth(2).unwrap().to_string();
    assert_ne!(helper_line(&previewed), helper_line(&source));
    assert_ne!(helper_line(&finished), helper_line(&source));
    // A second release has nothing open.
    assert_eq!(host.finish_drag_v2(25.0, 0.0), DragOutcomeV2::Stale);
}

/// The checkpoint is the stack *before* the frame on screen ran: an animated
/// sketch re-runs to the position the user sees, not one frame further on.
#[test]
fn the_checkpoint_is_the_frame_on_screen() {
    let src = "state t = 0\n\
               t = t + 10\n\
               draw_circle(t + 20, 50, 8, 255, 255, 255)\n";
    let (mut host, _) = traced(src);
    let shown = cmds(&mut host);
    let start = host.begin_drag_v2(0, &DragFilter::default()).unwrap();
    assert_eq!(
        start.base_x,
        vec![circle_x(&shown[0]) as f64],
        "the re-run draws the frame on screen"
    );
    host.cancel_drag_v2();
}

/// A curve is drawn at the script's fractions and dragged from there. The
/// `pixel_snap` call before it leaves a marker among the frame's raw emits, not
/// among its commands; the drag still finds the circle's own emit.
#[test]
fn a_circle_at_a_fraction_drags_past_a_pixel_snap() {
    let src = "clear(0, 0, 0)\n\
               draw_circle(30, 50, 10, 90, 90, 200)\n\
               pixel_snap(nil)\n\
               let x = 100.4\n\
               draw_circle(x, 50, 10, 200, 90, 90)\n";
    let (mut host, source) = traced(src);
    let before = cmds(&mut host);
    assert_eq!(circle_x(&before[2]), 100.4);
    let start = host.begin_drag_v2(2, &DragFilter::default()).unwrap();
    assert!((start.base_x[0] - 100.4).abs() < 1e-4, "{:?}", start.base_x);
    let outcome = host.finish_drag_v2(25.0, 0.0);
    let (edited, after) = apply(&mut host, &source, &top(&outcome).to_vec());
    let moved = circle_x(&after[2]) - circle_x(&before[2]);
    assert!((moved - 25.0).abs() <= 1.0, "moved by {moved}: {edited}");
    assert_eq!(after[1], before[1], "the other circle stays");
}

/// The `rect`-taking overload: one record argument carries both axes, which
/// v1 cannot drag. v2 reads the native's record fields.
#[test]
fn a_record_positioned_rect_is_draggable() {
    let src = "let card = {x: 30, y: 40, w: 50, h: 20}\n\
               draw_rect(card, {r: 200, g: 90, b: 90})\n";
    let (mut host, source) = traced(src);
    let outcome = host.propose_drag_edits_v2(0, 15.0, -10.0, &DragFilter::default());
    let rewrites = top(&outcome).to_vec();
    let (edited, after) = apply(&mut host, &source, &rewrites);
    match &after[0] {
        PanelCmd::Rect { x, y, .. } => assert_eq!((*x, *y), (45, 30), "{edited}"),
        other => panic!("{other:?}"),
    }
}

/// Editing the program under an open drag (an edit not the drag's own)
/// makes its release stale rather
/// than writing spans that no longer describe the text.
#[test]
fn a_reload_under_the_drag_is_stale() {
    let (mut host, source) = traced(HELPER);
    host.begin_drag_v2(2, &DragFilter::default()).unwrap();
    host.reload_source(&source.replace("20 + i", "21 + i")).unwrap();
    assert_eq!(host.finish_drag_v2(25.0, 0.0), DragOutcomeV2::Stale);
}

/// A live drag reloads its own text under the drag on every move, and that
/// is not an edit made under it: the release still verifies, from the
/// press-time source, and leaves the program there for the host to write
/// the alternative it shows.
#[test]
fn a_live_drag_reloads_each_move_and_still_releases() {
    let (mut host, source) = traced(HELPER);
    host.pin_dm_checkpoint();
    host.begin_drag_v2(2, &DragFilter::default()).unwrap();
    assert_eq!(host.drag_v2_source(), Some(source.as_str()));
    let first = host.live_drag_v2(10.0, 0.0).unwrap();
    assert_ne!(first.text, source, "the first move already edits the source");
    assert!(host.drag_v2_active(), "the live reload keeps the drag");
    let live = host.live_drag_v2(25.0, 0.0).unwrap();
    assert_eq!(
        live.text,
        apply_rewrites_to(&source, &live.rewrites).unwrap(),
        "each move is rewritten from the press-time source, not the last move"
    );
    // The running program is the live text: the next frame is the real result.
    let shown = cmds(&mut host);
    assert_eq!(circle_x(&shown[2]), 85.0, "{}", live.text);
    // Reloading the drag's own text (a host's binding catching up) keeps it.
    host.reload_source(&live.text).unwrap();
    assert!(host.drag_v2_active());

    let outcome = host.finish_drag_v2(25.0, 0.0);
    let rewrites = top(&outcome).to_vec();
    let (edited, after) = apply(&mut host, &source, &rewrites);
    assert_eq!(circle_x(&after[2]), 85.0, "{edited}");
}

/// A live move that drags a literal across zero after `-` writes it
/// parenthesized (`x - (-14)`). That is still a literal patch, not a
/// recompile, so the release is not stale.
#[test]
fn a_live_drag_across_zero_still_releases() {
    let (mut host, source) = traced("let x = rigid(100)\nclear(0, 0, 0)\ndraw_circle(x - 6, 50, 10, 200, 90, 90)\n");
    host.begin_drag_v2(1, &DragFilter::default()).unwrap();
    let live = host.live_drag_v2(20.0, 0.0).unwrap();
    assert!(live.text.contains("x - (-14)"), "{}", live.text);
    assert_eq!(circle_x(&cmds(&mut host)[1]), 114.0);
    let outcome = host.finish_drag_v2(20.0, 0.0);
    let rewrites = top(&outcome).to_vec();
    let (edited, after) = apply(&mut host, &source, &rewrites);
    assert_eq!(circle_x(&after[1]), 114.0, "{edited}");
}

/// Cancelling a live drag takes its edit back: the program runs the
/// press-time source again.
#[test]
fn cancelling_a_live_drag_restores_the_press_time_source() {
    let (mut host, _) = traced(HELPER);
    host.begin_drag_v2(2, &DragFilter::default()).unwrap();
    host.live_drag_v2(25.0, 0.0).unwrap();
    assert_eq!(circle_x(&cmds(&mut host)[2]), 85.0);
    host.cancel_drag_v2();
    assert!(!host.drag_v2_active());
    assert_eq!(circle_x(&cmds(&mut host)[2]), 60.0);
}

/// Editing the program by other means under a live drag still makes its
/// release stale.
#[test]
fn an_external_edit_under_a_live_drag_is_stale() {
    let (mut host, source) = traced(HELPER);
    host.begin_drag_v2(2, &DragFilter::default()).unwrap();
    host.live_drag_v2(25.0, 0.0).unwrap();
    host.reload_source(&source.replace("clear(0, 0, 0)", "clear(0, 0, 1)")).unwrap();
    assert_eq!(host.finish_drag_v2(25.0, 0.0), DragOutcomeV2::Stale);
}

/// The sticky choice: picking an alternative makes the next drag prefer
/// the same literal, in its live preview and its ranking, until forgotten.
#[test]
fn a_picked_alternative_is_sticky() {
    let src = "let a = 30\n\
               let b = 20\n\
               fn f()\n\
               \x20 a + b\n\
               end\n\
               draw_circle(f(), 60, 8, 255, 255, 255)\n";
    let (mut host, source) = traced(src);
    let var = |alt: &garden_script::DragAlternative| alt.rewrites[0].variable.clone();
    let alternatives = match host.propose_drag_edits_v2(0, 10.0, 0.0, &DragFilter::default()) {
        DragOutcomeV2::Alternatives { alternatives, .. } => alternatives,
        other => panic!("{other:?}"),
    };
    let first = var(&alternatives[0]);
    let other = alternatives
        .iter()
        .find(|a| a.verified && var(a) != first)
        .expect("a second literal to pick")
        .clone();
    assert!(!alternatives.iter().any(|a| a.preferred));

    // Pick the other one: written from the press-time source, and sticky.
    host.prefer_drag_alternative(&other);
    assert!(!host.drag_preference().is_empty());
    let (picked, _) = apply(&mut host, &source, &other.rewrites);

    // The next drag (from the picked text) previews and ranks it first.
    host.begin_drag_v2(0, &DragFilter::default()).unwrap();
    let live = host.live_drag_v2(10.0, 0.0).unwrap();
    assert_eq!(live.rewrites[0].variable, var(&other), "the live preview prefers it");
    let next = match host.finish_drag_v2(10.0, 0.0) {
        DragOutcomeV2::Alternatives { alternatives, .. } => alternatives,
        other => panic!("{other:?}"),
    };
    assert_eq!(var(&next[0]), var(&other), "{next:#?}");
    assert!(next[0].preferred && next[0].verified);
    host.reload_source(&picked).unwrap();

    // Forgotten: back to the usual ranking.
    host.clear_drag_preference();
    assert!(host.drag_preference().is_empty());
    match host.propose_drag_edits_v2(0, 10.0, 0.0, &DragFilter::default()) {
        DragOutcomeV2::Alternatives { alternatives, .. } => {
            assert!(!alternatives.iter().any(|a| a.preferred));
            assert_eq!(var(&alternatives[0]), first);
        }
        other => panic!("{other:?}"),
    }
}

/// A shape placed by a helper in an imported module: the edit names that
/// file, so a host can write it where it lives.
#[test]
fn an_edit_in_an_imported_file_names_it() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("layout.ptl"),
        "pub fn column_x(i)\n  30 + i * 25\nend\n",
    )
    .unwrap();
    let entry = dir.path().join("main.ptl");
    fs::write(
        &entry,
        "import ui; import garden; import ./layout\n\
         for i in range(0, 3) do\n\
         \x20 draw_circle(layout.column_x(i), 50, 6, 255, 255, 255)\n\
         end\n",
    )
    .unwrap();
    let mut host = PanelHost::load(&entry).unwrap();
    host.set_trace_origins(true);
    host.set_dm_checkpoint(true);
    host.set_dimensions(300, 200);
    host.frame(0.0, 0).unwrap();
    let outcome = host.propose_drag_edits_v2(1, 10.0, 0.0, &DragFilter::default());
    let rewrites = top(&outcome);
    let file = rewrites[0].file.as_ref().expect("the edit is in the module");
    assert!(file.ends_with("layout.ptl"), "{file:?}");
    assert_eq!(rewrites[0].span.start_line, 1);
}

/// Shapes that are not a position pair say so.
#[test]
fn a_polygon_is_refused() {
    let (mut host, _) = traced("fill_polygon([[10, 10], [50, 10], [30, 40]], 255, 255, 255)\n");
    match host.propose_drag_edits_v2(0, 5.0, 5.0, &DragFilter::default()) {
        DragOutcomeV2::Refused { why, .. } => assert!(why.contains("no position"), "{why}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn selectors_parse() {
    assert_eq!(DragSelector::parse("gap"), Some(DragSelector::Variable("gap".into())));
    assert_eq!(DragSelector::parse("line:3"), Some(DragSelector::Line(2)));
    assert_eq!(DragSelector::parse("fn:slot"), Some(DragSelector::Function("slot".into())));
    assert_eq!(DragSelector::parse("config"), Some(DragSelector::ConfigOnly));
    assert_eq!(DragSelector::parse("knob"), Some(DragSelector::ConfigOnly));
    assert_eq!(DragSelector::ConfigOnly.label(), "config");
    assert_eq!(DragSelector::parse("line:0"), None);
    assert_eq!(DragSelector::parse("a b"), None);
    for s in ["gap", "line:3", "fn:slot", "config"] {
        assert_eq!(DragSelector::parse(s).unwrap().label(), s);
    }
}

/// The interaction budget: opening a drag on a sketch of a few hundred
/// shapes stays within the open cap (plus one probe and two baselines), a
/// preview makes no runs, and a release stays within its cap. Prints the
/// timings, and what the per-frame checkpoint costs, for the docs.
#[test]
fn a_drag_stays_interactive() {
    use std::time::{Duration, Instant};
    let src = "let gap = tunable(3)\n\
               let x0 = 10\n\
               fn cell(i)\n\
               \x20 let col = i % 20\n\
               \x20 let row = (i - col) / 20\n\
               \x20 [x0 + col * gap * 6, 20 + row * gap * 6]\n\
               end\n\
               clear(0, 0, 0)\n\
               for i in range(0, 300) do\n\
               \x20 let p = cell(i)\n\
               \x20 draw_circle(p[0], p[1], 4, 255, 255, 255)\n\
               end\n";
    let (mut host, _) = traced(src);
    let frame = |host: &mut PanelHost, on: bool| {
        host.set_dm_checkpoint(on);
        host.invalidate_frame();
        let t = Instant::now();
        for k in 0..20 {
            host.invalidate_frame();
            host.frame(0.0, 10 + k).unwrap();
        }
        t.elapsed() / 20
    };
    let plain = frame(&mut host, false);
    let armed = frame(&mut host, true);
    let t = Instant::now();
    let start = host.begin_drag_v2(45, &DragFilter::default()).unwrap();
    let open = t.elapsed();
    let t = Instant::now();
    let preview = host.preview_drag_v2(12.0, 6.0);
    let previewed = t.elapsed();
    let t = Instant::now();
    let outcome = host.finish_drag_v2(12.0, 6.0);
    let finish = t.elapsed();
    eprintln!(
        "frame {plain:?} (checkpoint armed {armed:?}); open {open:?} ({} runs); preview {previewed:?}; finish {finish:?}",
        start.runs
    );
    assert!(!preview.is_empty());
    assert!(matches!(outcome, DragOutcomeV2::Alternatives { .. }), "{outcome:?}");
    let cap = |wall: Duration| wall + Duration::from_millis(600);
    assert!(open < cap(garden_script::OPEN_WALL), "open took {open:?}");
    assert!(finish < cap(garden_script::FINISH_WALL), "finish took {finish:?}");
    assert!(previewed < Duration::from_millis(50), "a preview is linear: {previewed:?}");
}

/// The shipped demo (`examples/panels/drag-to-edit.ptl`): a loop card that
/// is not the last one, and a dot placed through a trig helper, both solve,
/// verify, and land where the drag left them.
#[test]
fn the_drag_to_edit_demo_solves() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/panels/drag-to-edit.ptl");
    let source = fs::read_to_string(&path).unwrap();
    let mut host = PanelHost::load(&path).unwrap();
    host.set_trace_origins(true);
    host.set_dm_checkpoint(true);
    host.set_dimensions(640, 420);
    host.frame(0.0, 0).unwrap();
    let before = cmds(&mut host);
    // The second card of section 3, and the third dot of section 5.
    let card = before
        .iter()
        .enumerate()
        .filter(|(_, c)| matches!(c, PanelCmd::Rect { w: 44, .. }))
        .nth(1)
        .unwrap()
        .0;
    let dot = before
        .iter()
        .enumerate()
        .filter(|(_, c)| matches!(c, PanelCmd::Circle { radius: 7.0, .. }))
        .nth(2)
        .unwrap()
        .0;
    let at = |cmds: &[PanelCmd], i: usize| match &cmds[i] {
        PanelCmd::Rect { x, y, .. } => (*x, *y),
        PanelCmd::Circle { cx, cy, .. } => (cx.round() as i32, cy.round() as i32),
        other => panic!("{other:?}"),
    };
    for (index, (dx, dy)) in [(card, (10, 0)), (dot, (12, -8))] {
        let outcome = host.propose_drag_edits_v2(index, dx as f64, dy as f64, &DragFilter::default());
        let rewrites = top(&outcome).to_vec();
        let (_, after) = apply(&mut host, &source, &rewrites);
        let (b, a) = (at(&before, index), at(&after, index));
        assert!(
            (a.0 - b.0 - dx).abs() <= 1 && (a.1 - b.1 - dy).abs() <= 1,
            "command {index} moved from {b:?} to {a:?}, wanted ({dx}, {dy}): {rewrites:#?}"
        );
        host.reload_source(&source).unwrap();
        cmds(&mut host);
    }
}

/// The drag-mode examples (`examples/panels/dm-v2/`): the main shape of each
/// solves, verifies, and lands where the drag left it, as the header says.
#[test]
fn the_drag_mode_examples_solve() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/panels/dm-v2");
    type Pick = fn(&[PanelCmd]) -> usize;
    let last_card: Pick = |c| c.iter().rposition(|c| matches!(c, PanelCmd::Rect { w: 56, .. })).unwrap();
    let tip: Pick = |c| c.iter().position(|c| matches!(c, PanelCmd::Circle { radius: 7.0, .. })).unwrap();
    let rightmost_leaf: Pick = |c| {
        c.iter()
            .enumerate()
            .filter_map(|(i, c)| match c {
                PanelCmd::Circle { cx, radius: 4.0, .. } => Some((*cx, i)),
                _ => None,
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap()
            .1
    };
    let last_button: Pick = |c| c.iter().rposition(|c| matches!(c, PanelCmd::Rect { h: 28, .. })).unwrap();
    let third_bar: Pick = |c| {
        c.iter()
            .enumerate()
            .filter(|(_, c)| matches!(c, PanelCmd::Rect { w: 36, .. }))
            .nth(2)
            .unwrap()
            .0
    };
    let marker: Pick = |c| c.iter().position(|c| matches!(c, PanelCmd::Circle { radius: 7.0, .. })).unwrap();
    let cases: [(&str, Pick, (i32, i32)); 6] = [
        ("01-helper-row.ptl", last_card, (20, 0)),
        ("02-clock-and-orbit.ptl", tip, (0, 80)),
        ("03-fractal-tree.ptl", rightmost_leaf, (15, 0)),
        ("04-flex-row.ptl", last_button, (20, 0)),
        ("05-projectile.ptl", marker, (40, 0)),
        ("06-bar-chart.ptl", third_bar, (0, -16)),
    ];
    let at = |cmds: &[PanelCmd], i: usize| match &cmds[i] {
        PanelCmd::Rect { x, y, .. } | PanelCmd::RectOutline { x, y, .. } | PanelCmd::Text { x, y, .. } => (*x, *y),
        PanelCmd::Circle { cx, cy, .. } => (cx.round() as i32, cy.round() as i32),
        other => panic!("{other:?}"),
    };
    for (file, pick, (dx, dy)) in cases {
        let path = dir.join(file);
        let source = fs::read_to_string(&path).unwrap();
        let mut host = PanelHost::load(&path).unwrap();
        host.set_trace_origins(true);
        host.set_dm_checkpoint(true);
        host.set_dimensions(633, 744);
        host.frame(0.0, 0).unwrap();
        let before = cmds(&mut host);
        let index = pick(&before);
        let outcome = host.propose_drag_edits_v2(index, dx as f64, dy as f64, &DragFilter::default());
        if let DragOutcomeV2::Alternatives { alternatives, .. } = &outcome {
            assert!(alternatives[0].verified, "{file}: {outcome:?}");
        }
        let rewrites = top(&outcome).to_vec();
        let (_, after) = apply(&mut host, &source, &rewrites);
        let (b, a) = (at(&before, index), at(&after, index));
        assert!(
            (a.0 - b.0 - dx).abs() <= 1 && (a.1 - b.1 - dy).abs() <= 1,
            "{file}: command {index} moved from {b:?} to {a:?}, wanted ({dx}, {dy}): {rewrites:#?}"
        );
    }
}

/// The same engine answers "make it this big": a size gesture states its goal
/// on the native's radius, so a radius computed by a helper is solved into the
/// helper's literal.
#[test]
fn resize_a_circle_through_a_helper() {
    let src = "fn petal_size(i)\n\
               \x20 12 + i * 4\n\
               end\n\
               clear(0, 0, 0)\n\
               for i in range(0, 3) do\n\
               \x20 draw_circle(60 + i * 80, 80, petal_size(i), 240, 120, 150)\n\
               end\n";
    let (mut host, source) = traced(src);
    let start = host
        .begin_adjust_v2(3, DragProperty::Size, &DragFilter::default())
        .unwrap();
    assert_eq!(start.axes, vec![vec![20.0]], "the third circle's radius");
    assert!(start.base_x.is_empty(), "a size gesture has no position baseline");
    let outcome = host.finish_adjust_v2(&[10.0]);
    let rewrites = top(&outcome).to_vec();
    let (_, after) = apply(&mut host, &source, &rewrites);
    match &after[3] {
        PanelCmd::Circle { radius, cx, .. } => {
            assert!((radius - 30.0).abs() <= 1.0, "radius = {radius}");
            assert_eq!(*cx, 220.0, "a resize does not move it");
        }
        other => panic!("{other:?}"),
    }
}

/// A rectangle resizes on two axes, width and height, independently.
#[test]
fn resize_a_rect_on_both_axes() {
    let src = "let w = 60\n\
               let h = 40\n\
               clear(0, 0, 0)\n\
               draw_rect(20, 20, w, h, 90, 160, 220)\n";
    let (mut host, source) = traced(src);
    let start = host
        .begin_adjust_v2(1, DragProperty::Size, &DragFilter::default())
        .unwrap();
    assert_eq!(start.axes, vec![vec![60.0], vec![40.0]]);
    let outcome = host.finish_adjust_v2(&[30.0, -10.0]);
    let (edited, after) = apply(&mut host, &source, &top(&outcome).to_vec());
    assert!(edited.contains("let w = 90") && edited.contains("let h = 30"), "{edited}");
    assert!(matches!(after[1], PanelCmd::Rect { w: 90, h: 30, .. }));
}

/// "Make it this color": the goal is on the native's r, g, b. A color mixed
/// by a helper is solved into the helper's mix amount rather than into three
/// unrelated literals, because one number moves all three channels together.
#[test]
fn recolor_solves_a_mix() {
    let src = "fn mix(a, b, t)\n\
               \x20 a + (b - a) * t\n\
               end\n\
               let warmth = tunable(0.25, 0, 1)\n\
               clear(0, 0, 0)\n\
               draw_circle(100, 100, 40, mix(40, 240, warmth), mix(80, 120, warmth), mix(200, 40, warmth))\n";
    let (mut host, source) = traced(src);
    let start = host
        .begin_adjust_v2(1, DragProperty::Color, &DragFilter::default())
        .unwrap();
    assert_eq!(start.axes, vec![vec![90.0], vec![90.0], vec![160.0]]);
    // The color at warmth = 0.75: (190, 110, 80).
    let outcome = host.finish_adjust_v2(&[100.0, 20.0, -80.0]);
    let rewrites = top(&outcome).to_vec();
    assert_eq!(rewrites.len(), 1, "one knob moves: {rewrites:#?}");
    assert_eq!(rewrites[0].new_text, "0.75");
    let (_, after) = apply(&mut host, &source, &rewrites);
    match &after[1] {
        PanelCmd::Circle { r, g, b, .. } => assert_eq!((*r, *g, *b), (190, 110, 80)),
        other => panic!("{other:?}"),
    }
}

/// A shape with no such property says so instead of guessing.
#[test]
fn a_shape_without_the_property_is_refused() {
    let (mut host, _) = traced("clear(0, 0, 0)\ndraw_text(\"hi\", 10, 10, 14, 255, 255, 255)\n");
    // Text has a size (its font size) but its color is three plain args too.
    assert!(host
        .begin_adjust_v2(1, DragProperty::Color, &DragFilter::default())
        .is_ok());
    host.cancel_drag_v2();
    let (mut host, _) = traced("clear(0, 0, 0)\nfill_triangle(10, 10, 40, 10, 20, 40, 255, 255, 255)\n");
    match host.begin_adjust_v2(1, DragProperty::Size, &DragFilter::default()) {
        Err(DragOutcomeV2::Refused { why, .. }) => assert!(why.contains("no size"), "{why}"),
        other => panic!("{other:?}"),
    }
}

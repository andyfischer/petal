//! `set_cursor` under a driven frame loop (`src/cursor.rs`).

use petal::policy::RunPolicy;
use petal_ui::cursor::{CURSOR_SIGNAL, Cursor, take_cursor};
use petal_ui_headless::harness::Headless;

fn at(ui: &mut Headless, x: i32, y: i32) -> Cursor {
    ui.mouse_move(x, y);
    ui.frame().unwrap();
    ui.cursor
}

#[test]
fn the_last_call_wins_and_a_frame_without_one_is_default() {
    let mut ui = Headless::with_ui(
        "if mouse_x() > 10 then set_cursor(\"grab\") end\n\
         if mouse_x() > 100 then set_cursor(\"text\") end",
    )
    .unwrap();
    assert_eq!(at(&mut ui, 0, 0), Cursor::Default);
    assert_eq!(at(&mut ui, 50, 0), Cursor::Grab);
    assert_eq!(at(&mut ui, 150, 0), Cursor::Text);
    assert_eq!(at(&mut ui, 0, 0), Cursor::Default);
}

#[test]
fn every_shape_is_taken_under_its_name() {
    for shape in Cursor::ALL {
        let mut ui = Headless::with_ui(&format!("set_cursor(\"{}\")", shape.name())).unwrap();
        ui.frame().unwrap();
        assert_eq!(ui.cursor, shape);
    }
}

#[test]
fn a_skipped_frame_keeps_the_shape() {
    let mut ui =
        Headless::with_ui("if hovered(rect(0, 0, 50, 50)) then set_cursor(\"pointer\") end").unwrap();
    assert_eq!(at(&mut ui, 20, 20), Cursor::Pointer);
    ui.frames(5).unwrap();
    assert!(ui.last_frame_skipped, "the pointer rests, so nothing runs");
    assert_eq!(ui.cursor, Cursor::Pointer);
    assert_eq!(at(&mut ui, 200, 200), Cursor::Default);
}

#[test]
fn an_unknown_name_fails_and_lists_the_names() {
    for (call, got) in [("set_cursor(\"hand\")", "\"hand\""), ("set_cursor(\"\")", "\"\"")] {
        let mut ui = Headless::with_ui(call).unwrap();
        let err = ui.frame().unwrap_err();
        assert!(err.contains(got), "{err}");
        for shape in Cursor::ALL {
            assert!(err.contains(&format!("\"{}\"", shape.name())), "{}: {err}", shape.name());
        }
    }
}

/// A scope the memo replays asks again, on frames where only something else
/// changed.
#[test]
fn a_replayed_scope_asks_again() {
    let mut ui = Headless::with_ui(
        "fn handle(r)\n  \
           draw_rect(r, :ffffff)\n  \
           if hovered(r) then set_cursor(\"ew-resize\") end\n\
         end\n\
         handle(rect(0, 0, 400, 400))\n\
         draw_text(\"{frame_count()}\", 0, 0, 12, :ffffff)",
    )
    .unwrap();
    ui.set_policy(RunPolicy::parse("replay").unwrap());
    ui.mouse_move(20, 20);
    ui.frame().unwrap();
    let before = ui.memo_stats().hits;
    for _ in 0..4 {
        ui.frame().unwrap();
        assert_eq!(ui.cursor, Cursor::EwResize);
    }
    assert!(ui.memo_stats().hits > before, "the scope was replayed");
}

#[test]
fn a_speculate_leaves_no_shape() {
    let mut ui = Headless::with_ui(
        "fn hand()\n  set_cursor(\"pointer\")\n  1\nend\n\
         state got = 0\n\
         got = speculate(hand).value",
    )
    .unwrap();
    ui.frame().unwrap();
    assert_eq!(ui.state_int("got"), Some(1));
    assert_eq!(ui.cursor, Cursor::Default);
}

/// A host that never takes the shape does not collect one per frame.
#[test]
fn what_no_host_took_is_thrown_away() {
    let mut env = petal::env::Env::new();
    petal_ui::register_all(&mut env);
    let pid = env.load_program("import ui; set_cursor(\"grab\")").unwrap();
    let sid = env.create_stack(pid).unwrap();
    let input = petal_ui::input::InputState::new();
    let sym = env.intern_symbol(CURSOR_SIGNAL);
    for _ in 0..3 {
        petal_ui::input::bind_input(&mut env, &input);
        env.reset_stack(sid).unwrap();
        env.run(sid).unwrap();
        assert_eq!(env.output_buffer(sym).len(), 1);
    }
    assert_eq!(take_cursor(&mut env), Cursor::Grab);
    assert_eq!(take_cursor(&mut env), Cursor::Default);
}

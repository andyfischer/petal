//! `text_field`'s selection, clipboard and undo, and the text-range helpers
//! (`text_wrap_rows`, `text_range_rects`), driven headlessly with injected
//! input. The buffers are non-ASCII on purpose: every offset in these APIs is
//! a character offset, and a byte offset would land inside `é`.
//!
//! Harness metrics: a glyph is `size × 0.6` px wide, so at the theme's 14 px
//! a character is 8.4 px. The field below draws its text from x = 16.

use petal_ui::clipboard::{clipboard_text, set_clipboard_provider, set_clipboard_text};
use petal_ui::draw::DrawCommand;
use petal_ui_headless::harness::Headless;
use petal_ui::input::{InputEvent, Modifiers, buttons};

const SRC: &str = "state buf = \"h\u{e9}llo w\u{f6}rld\"\n\
                   state caret = -1\n\
                   state a = -1\n\
                   state b = -1\n\
                   let res = text_field(\"name\", {x: 10, y: 10, w: 200, h: 24}, buf)\n\
                   buf = res.text\n\
                   caret = res.caret\n\
                   a = res.sel_start\n\
                   b = res.sel_end";

const SHIFT: Modifiers = Modifiers { shift: true, ctrl: false, alt: false, cmd: false };
const CMD: Modifiers = Modifiers { shift: false, ctrl: false, alt: false, cmd: true };
const CMD_SHIFT: Modifiers = Modifiers { shift: true, ctrl: false, alt: false, cmd: true };

/// The x of the caret slot before character `i`.
fn slot(i: usize) -> i32 {
    16 + (i as f64 * 8.4).round() as i32
}

fn field() -> Headless {
    // Each test thread starts from an empty in-memory clipboard.
    set_clipboard_provider(None);
    let mut ui = Headless::with_ui(SRC).unwrap_or_else(|e| panic!("compile failed: {e}"));
    ui.frame().unwrap();
    ui
}

/// Press `key` with `mods` held, then release the modifiers.
fn chord(ui: &mut Headless, mods: Modifiers, key: &str) {
    ui.event(InputEvent::Modifiers(mods));
    ui.key(key).unwrap();
    ui.event(InputEvent::Modifiers(Modifiers::default()));
}

fn buf(ui: &Headless) -> String {
    ui.state_string("buf").unwrap()
}

fn sel(ui: &Headless) -> (i64, i64) {
    (ui.state_int("a").unwrap(), ui.state_int("b").unwrap())
}

#[test]
fn shift_arrows_select_and_typing_replaces_the_selection() {
    let mut ui = field();
    ui.click(slot(11) + 20, 20).unwrap();
    assert_eq!(sel(&ui), (11, 11), "a plain click selects nothing");
    for _ in 0..5 {
        chord(&mut ui, SHIFT, "left");
    }
    assert_eq!(sel(&ui), (6, 11), "five characters, not five bytes");
    assert_eq!(ui.state_int("caret"), Some(6));

    // A plain arrow collapses the selection to the side it points at.
    ui.key("right").unwrap();
    assert_eq!((sel(&ui), ui.state_int("caret")), ((11, 11), Some(11)));

    chord(&mut ui, SHIFT, "home");
    assert_eq!(sel(&ui), (0, 11));
    chord(&mut ui, SHIFT, "right");
    assert_eq!(sel(&ui), (1, 11));
    ui.text("\u{65e5}\u{672c}").unwrap();
    assert_eq!(buf(&ui), "h\u{65e5}\u{672c}");
    assert_eq!((sel(&ui), ui.state_int("caret")), ((3, 3), Some(3)));

    // Backspace over a selection removes exactly the selection.
    chord(&mut ui, SHIFT, "left");
    ui.key("backspace").unwrap();
    assert_eq!(buf(&ui), "h\u{65e5}");
}

#[test]
fn shift_click_drag_and_multi_click_select() {
    let mut ui = field();
    ui.click(slot(1), 20).unwrap();
    ui.frames(40).unwrap(); // let the multi-click window lapse
    ui.event(InputEvent::Modifiers(SHIFT));
    ui.click(slot(5), 20).unwrap();
    ui.event(InputEvent::Modifiers(Modifiers::default()));
    assert_eq!(sel(&ui), (1, 5), "shift+click extends from the caret");
    ui.frames(40).unwrap();

    // Drag from before "wörld" to its end, and past the box: the caret clamps.
    ui.mouse_move(slot(6), 20);
    ui.mouse_down(buttons::LEFT);
    ui.frame().unwrap();
    ui.mouse_move(slot(9), 20);
    ui.frame().unwrap();
    assert_eq!(sel(&ui), (6, 9));
    ui.mouse_move(400, 80);
    ui.frame().unwrap();
    assert_eq!(sel(&ui), (6, 11));
    ui.mouse_up(buttons::LEFT);
    ui.frame().unwrap();
    ui.mouse_move(slot(2), 20);
    ui.frame().unwrap();
    assert_eq!(sel(&ui), (6, 11), "moving with the button up selects nothing more");
    ui.frames(40).unwrap();

    // Double click: the word under the pointer. Triple: everything.
    ui.click(slot(8), 20).unwrap();
    ui.click(slot(8), 20).unwrap();
    assert_eq!(sel(&ui), (6, 11));
    ui.click(slot(8), 20).unwrap();
    assert_eq!(sel(&ui), (0, 11));
}

#[test]
fn select_all_cut_copy_and_paste_go_through_the_clipboard() {
    let mut ui = field();
    ui.click(slot(11) + 20, 20).unwrap();
    chord(&mut ui, CMD, "a");
    assert_eq!(sel(&ui), (0, 11));
    chord(&mut ui, CMD, "c");
    assert_eq!(clipboard_text(), "h\u{e9}llo w\u{f6}rld");
    assert_eq!(buf(&ui), "h\u{e9}llo w\u{f6}rld", "copy leaves the text alone");

    // Paste replaces the selection; at a caret it inserts.
    ui.key("end").unwrap();
    ui.text(" ").unwrap();
    chord(&mut ui, CMD, "v");
    assert_eq!(buf(&ui), "h\u{e9}llo w\u{f6}rld h\u{e9}llo w\u{f6}rld");
    assert_eq!(ui.state_int("caret"), Some(23));

    // Cut the last word.
    chord(&mut ui, Modifiers { shift: true, alt: true, ..Default::default() }, "left");
    assert_eq!(sel(&ui), (18, 23));
    chord(&mut ui, CMD, "x");
    assert_eq!(clipboard_text(), "w\u{f6}rld");
    assert_eq!(buf(&ui), "h\u{e9}llo w\u{f6}rld h\u{e9}llo ");

    // Text from outside the program; its line breaks become spaces. Ctrl
    // works where Cmd does.
    set_clipboard_text("one\ntwo\r\nthree");
    chord(&mut ui, CMD, "a");
    chord(&mut ui, Modifiers { ctrl: true, ..Default::default() }, "v");
    assert_eq!(buf(&ui), "one two three");

    // The shortcut's letter is not typed, even from a host that sends it.
    ui.event(InputEvent::Modifiers(CMD));
    ui.event(InputEvent::Text { text: "c".to_string() });
    ui.key("c").unwrap();
    ui.event(InputEvent::Modifiers(Modifiers::default()));
    assert_eq!(buf(&ui), "one two three");
}

#[test]
fn undo_and_redo_step_through_edits() {
    let mut ui = field();
    ui.click(slot(11) + 20, 20).unwrap();
    // A run of typing is one step, ending with the word.
    ui.text(" a").unwrap();
    ui.text("b ").unwrap();
    ui.text("\u{e7}d").unwrap();
    assert_eq!(buf(&ui), "h\u{e9}llo w\u{f6}rld ab \u{e7}d");
    ui.key("backspace").unwrap();
    assert_eq!(buf(&ui), "h\u{e9}llo w\u{f6}rld ab \u{e7}");

    chord(&mut ui, CMD, "z");
    assert_eq!(buf(&ui), "h\u{e9}llo w\u{f6}rld ab \u{e7}d", "the backspace");
    chord(&mut ui, CMD, "z");
    assert_eq!(buf(&ui), "h\u{e9}llo w\u{f6}rld ab ", "the second word");
    chord(&mut ui, CMD, "z");
    assert_eq!(buf(&ui), "h\u{e9}llo w\u{f6}rld", "the first word");
    assert_eq!(ui.state_int("caret"), Some(11), "the caret goes back with the text");
    chord(&mut ui, CMD, "z");
    assert_eq!(buf(&ui), "h\u{e9}llo w\u{f6}rld", "nothing left to undo");

    chord(&mut ui, CMD_SHIFT, "z");
    chord(&mut ui, CMD, "y");
    assert_eq!(buf(&ui), "h\u{e9}llo w\u{f6}rld ab \u{e7}d");

    // A new edit after an undo drops the redo branch.
    chord(&mut ui, CMD, "z");
    ui.text("!").unwrap();
    chord(&mut ui, CMD_SHIFT, "z");
    assert_eq!(buf(&ui), "h\u{e9}llo w\u{f6}rld ab !");
}

#[test]
fn the_selection_is_painted_and_a_long_field_scrolls_to_its_caret() {
    let mut ui = field();
    ui.click(slot(11) + 20, 20).unwrap();
    chord(&mut ui, SHIFT, "left");
    chord(&mut ui, SHIFT, "left");
    ui.frame().unwrap();
    // "héllo wör" is 9 glyphs: round(75.6) = 76; the run is round(92.4) = 92.
    let selection = ui.commands.iter().find_map(|c| match c {
        DrawCommand::Rect { x, w, .. } if *x == 16 + 76 => Some(*w),
        _ => None,
    });
    assert_eq!(selection, Some(92 - 76), "one rect behind the last two characters");
    assert!(
        !ui.commands.iter().any(|c| matches!(c, DrawCommand::ClipPush { .. })),
        "text that fits is not clipped"
    );

    // 188 px of room holds 22 glyphs; type past it.
    ui.key("end").unwrap();
    ui.text(" and then quite a lot more").unwrap();
    ui.frame().unwrap();
    assert!(ui.commands.iter().any(|c| matches!(c, DrawCommand::ClipPush { .. })));
    let caret_x = ui
        .commands
        .iter()
        .find_map(|c| match c {
            DrawCommand::Line { x1, x2, .. } if x1 == x2 => Some(*x1),
            _ => None,
        })
        .expect("caret drawn");
    assert_eq!(caret_x, 10 + 200 - 6, "the caret sits at the right inset, inside the box");
    // And a click still lands on the character under it.
    ui.click(caret_x - 6, 20).unwrap();
    assert_eq!(ui.state_int("caret"), Some(36), "37 characters; the click is inside the last");
}

#[test]
fn wrap_rows_and_range_rects_work_in_characters() {
    // Size 10: 6 px glyphs, so a 60 px box holds ten. Line height comes from
    // the caller here, so the numbers do not depend on the face's metrics.
    let src = "state rows = \"\"\n\
               state rects = \"\"\n\
               state lines = \"\"\n\
               let s = \"h\u{e9}llo w\u{f6}rld \u{65e5}\u{672c}\\n\\nfin\"\n\
               let rs = text_wrap_rows(s, 10, 60.0)\n\
               rows = rs |> map(fn(r) \"{r.text}@{r.start}-{r.end}\" end) |> join(\"|\")\n\
               let fmt = fn(q) \"{q.x},{q.y},{q.w},{q.h}\" end\n\
               rects = text_range_rects(rs, {size: 10}, 8, 18, 12) |> map(fmt) |> join(\"|\")\n\
               lines = text_range_rects(\"\u{e9}\u{e9}\\nabc\", 10, 1, 4, 12) |> map(fmt) |> join(\"|\")";
    let mut ui = Headless::with_ui(src).unwrap_or_else(|e| panic!("compile failed: {e}"));
    ui.frame().unwrap();
    assert_eq!(
        ui.state_string("rows").as_deref(),
        Some("h\u{e9}llo@0-5|w\u{f6}rld \u{65e5}\u{672c}@6-14|@15-15|fin@16-19")
    );
    // [8, 18): "rld 日本" on row 1 (from x = 12, six glyphs plus the break),
    // the empty row (the break alone), and "fi" on the last.
    assert_eq!(
        ui.state_string("rects").as_deref(),
        Some("12,12,39,12|0,24,3,12|0,36,12,12")
    );
    // A plain string is one row per hard newline.
    assert_eq!(ui.state_string("lines").as_deref(), Some("6,0,9,12|0,12,6,12"));
}

// ── Focus and the pointer ─────────────────────────────────────────────────

/// A focused field with a panel on a higher layer beside it. `panel` turns
/// the panel on.
const BLUR: &str = "state buf = \"abc\"\n\
                    state has = false\n\
                    state panel = false\n\
                    if key_pressed(\"p\") then panel = !panel end\n\
                    let res = text_field(\"name\", {x: 10, y: 10, w: 200, h: 24}, buf)\n\
                    buf = res.text\n\
                    if panel then\n  \
                      with_layer(10, fn() ui_block(rect(300, 0, 100, 100)) end)\n\
                    end\n\
                    has = has_focus(\"name\")";

fn has(ui: &Headless) -> bool {
    matches!(ui.state().get("has"), Some(serde_json::Value::Bool(true)))
}

#[test]
fn a_press_outside_the_focused_field_clears_the_focus() {
    let mut ui = Headless::with_ui(BLUR).unwrap();
    ui.frame().unwrap();
    ui.click(50, 20).unwrap();
    ui.frame().unwrap();
    assert!(has(&ui), "a click inside focuses");
    ui.click(100, 200).unwrap();
    ui.frame().unwrap();
    assert!(!has(&ui), "a press elsewhere blurs");
    // Typing after the blur goes nowhere.
    ui.text("zz").unwrap();
    assert_eq!(ui.state_string("buf").as_deref(), Some("abc"));
}

#[test]
fn a_press_on_a_higher_layer_keeps_the_focus() {
    let mut ui = Headless::with_ui(BLUR).unwrap();
    ui.frame().unwrap();
    ui.key("p").unwrap();
    ui.frame().unwrap();
    ui.click(50, 20).unwrap();
    ui.frame().unwrap();
    assert!(has(&ui));
    ui.click(350, 50).unwrap();
    ui.frame().unwrap();
    assert!(has(&ui), "the panel took the press, not the page");
    ui.text("d").unwrap();
    assert_eq!(ui.state_string("buf").as_deref(), Some("abcd"));
}

/// Queue a press and release of `key` with `mods` held, without running a
/// frame: several of them, then one `frame()`, are keys that all landed
/// inside one frame.
fn queue(ui: &mut Headless, mods: Modifiers, key: &str) {
    ui.event(InputEvent::Modifiers(mods));
    ui.event(InputEvent::KeyDown { key: key.to_string() });
    ui.event(InputEvent::KeyUp { key: key.to_string() });
    ui.event(InputEvent::Modifiers(Modifiers::default()));
}

fn queue_text(ui: &mut Headless, text: &str) {
    ui.event(InputEvent::Text { text: text.to_string() });
}

const NONE: Modifiers = Modifiers { shift: false, ctrl: false, alt: false, cmd: false };
const ALT: Modifiers = Modifiers { shift: false, ctrl: false, alt: true, cmd: false };

#[test]
fn keys_that_land_in_one_frame_all_apply_in_order() {
    let mut ui = field();
    ui.click(slot(11) + 20, 20).unwrap();
    // A fast typist, or a slow frame: all of this arrives before the next run.
    queue(&mut ui, NONE, "backspace");
    queue(&mut ui, NONE, "backspace");
    queue_text(&mut ui, "X");
    queue(&mut ui, NONE, "left");
    queue(&mut ui, NONE, "left");
    queue_text(&mut ui, "Y");
    ui.frame().unwrap();
    assert_eq!(buf(&ui), "h\u{e9}llo w\u{f6}YrX", "two backspaces delete two, and the text goes where the caret was then");
    assert_eq!(ui.state_int("caret"), Some(9));
}

#[test]
fn a_chord_whose_modifier_came_up_before_the_frame_still_counts() {
    let mut ui = field();
    ui.click(slot(3), 20).unwrap();
    // cmd down, a, cmd up — then typing — all before the frame runs.
    queue(&mut ui, CMD, "a");
    queue(&mut ui, NONE, "q");
    queue_text(&mut ui, "q");
    ui.frame().unwrap();
    assert_eq!(buf(&ui), "q", "select all, then the typing replaces it");
}

#[test]
fn a_copy_then_a_paste_in_one_frame_pastes_the_copy() {
    let mut ui = field();
    ui.click(slot(0), 20).unwrap();
    queue(&mut ui, SHIFT, "right");
    queue(&mut ui, CMD, "c");
    queue(&mut ui, NONE, "end");
    queue(&mut ui, CMD, "v");
    ui.frame().unwrap();
    assert_eq!(buf(&ui), "h\u{e9}llo w\u{f6}rldh");
}

#[test]
fn words_stop_at_punctuation_and_alt_delete_takes_the_next_word() {
    let mut ui = field();
    ui.click(slot(3), 20).unwrap();
    chord(&mut ui, CMD, "a");
    ui.text("foo.bar baz").unwrap();
    chord(&mut ui, ALT, "left");
    assert_eq!(ui.state_int("caret"), Some(8), "to the start of baz");
    chord(&mut ui, ALT, "left");
    assert_eq!(ui.state_int("caret"), Some(4), "to the start of bar, not of foo.bar");
    chord(&mut ui, ALT, "backspace");
    assert_eq!(buf(&ui), "bar baz", "the dot and the word before it");
    chord(&mut ui, ALT, "delete");
    assert_eq!(buf(&ui), " baz", "forward to the end of the word");
    chord(&mut ui, CMD, "delete");
    assert_eq!(buf(&ui), "", "cmd+delete: to the end");
}

#[test]
fn up_and_down_go_to_the_ends_of_a_one_line_field() {
    let mut ui = field();
    ui.click(slot(4), 20).unwrap();
    ui.key("up").unwrap();
    assert_eq!(ui.state_int("caret"), Some(0));
    chord(&mut ui, SHIFT, "down");
    assert_eq!(sel(&ui), (0, 11), "with shift, selecting to the end");
}

#[test]
fn a_double_click_selects_the_punctuation_or_space_under_it() {
    let mut ui = field();
    ui.click(slot(3), 20).unwrap();
    chord(&mut ui, CMD, "a");
    ui.text("ab, cd").unwrap();
    ui.frames(40).unwrap();
    ui.click(slot(2) + 2, 20).unwrap();
    ui.click(slot(2) + 2, 20).unwrap();
    assert_eq!(sel(&ui), (2, 3), "the comma alone");
}

/// A masked field: what it draws, and what it keeps to itself.
fn masked() -> Headless {
    set_clipboard_provider(None);
    let src = SRC.replace("h: 24}, buf)", "h: 24}, buf, {mask: \"\u{2022}\"})");
    let mut ui = Headless::with_ui(&src).unwrap_or_else(|e| panic!("compile failed: {e}"));
    ui.frame().unwrap();
    ui.click(slot(11) + 20, 20).unwrap();
    ui
}

#[test]
fn a_masked_field_draws_one_mask_per_character() {
    let mut ui = masked();
    ui.text("!").unwrap();
    assert_eq!(buf(&ui), "h\u{e9}llo w\u{f6}rld!", "the text itself is kept");
    let drawn: Vec<String> = ui
        .commands
        .iter()
        .filter_map(|c| match c {
            DrawCommand::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(drawn, ["\u{2022}".repeat(12)]);
}

#[test]
fn a_masked_field_gives_away_neither_its_text_nor_its_words() {
    let mut ui = masked();
    set_clipboard_text("before");
    chord(&mut ui, CMD, "a");
    chord(&mut ui, CMD, "c");
    chord(&mut ui, CMD, "x");
    assert_eq!(clipboard_text(), "before", "no copy, no cut");
    assert_eq!(buf(&ui), "h\u{e9}llo w\u{f6}rld");
    // A paste replaces the selection, and undo brings it back.
    chord(&mut ui, CMD, "v");
    assert_eq!(buf(&ui), "before");
    chord(&mut ui, CMD, "z");
    assert_eq!(buf(&ui), "h\u{e9}llo w\u{f6}rld");
    // The space is not a stop for the word keys or a double click.
    ui.key("end").unwrap();
    chord(&mut ui, Modifiers { alt: true, ..Default::default() }, "left");
    assert_eq!(ui.state_int("caret"), Some(0));
    ui.frames(40).unwrap();
    ui.click(slot(8), 20).unwrap();
    ui.click(slot(8), 20).unwrap();
    assert_eq!(sel(&ui), (0, 11));
}

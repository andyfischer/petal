//! Integration tests for the bloom component library as a Garden panel sees
//! it: the package is bundled in memory (so `import bloom` works from a pushed
//! drawer with no directory of its own), the components respond to real
//! pointer and key input, and the animation settles.
//!
//! These are the library's tests, not Garden's. They live here because this is
//! a host that embeds it, and driving a `PanelHost` is the closest thing to
//! how a panel actually runs.

use garden_script::{InputEvent, PanelHost};

const W: i32 = 400;
const H: i32 = 300;
const DT: f64 = 1.0 / 60.0;

/// A panel driven the way the app drives one: frames advance one at a time and
/// the frame counter is the driver's, never the test's. bloom reads
/// `frame_count()` (for its input capture and its menus), so a test that
/// skipped a number would be testing a frame sequence no host produces.
struct Ui {
    host: PanelHost,
    frame: i64,
}

impl Ui {
    fn new(source: &str) -> Ui {
        let mut host = PanelHost::from_source("bloom-test", &format!("import ui; {source}")).expect("compiles");
        host.set_dimensions(W, H);
        // `time()` moves by DT a frame, however fast the test runs.
        host.use_virtual_clock();
        let mut ui = Ui { host, frame: 0 };
        ui.tick(1);
        ui
    }

    fn tick(&mut self, n: usize) {
        for _ in 0..n {
            self.host.advance_clock(DT);
            self.host.frame(DT, self.frame).expect("frame");
            self.frame += 1;
        }
    }

    /// Press and release at (x, y) on consecutive frames, then let the release
    /// edge clear — the shape of a real click, and what bloom's
    /// press-then-release click requires.
    fn click(&mut self, x: i32, y: i32) {
        self.host.input_event(InputEvent::MouseMove { x, y });
        self.host.input_event(InputEvent::MouseDown { button: 0 });
        self.tick(1);
        self.host.input_event(InputEvent::MouseUp { button: 0 });
        self.tick(1);
    }

    fn press(&mut self, x: i32, y: i32) {
        self.host.input_event(InputEvent::MouseMove { x, y });
        self.host.input_event(InputEvent::MouseDown { button: 0 });
        self.tick(1);
    }

    fn release_at(&mut self, x: i32, y: i32) {
        self.host.input_event(InputEvent::MouseMove { x, y });
        self.host.input_event(InputEvent::MouseUp { button: 0 });
        self.tick(1);
    }

    fn key(&mut self, key: &str) {
        self.host.input_event(InputEvent::KeyDown { key: key.into() });
        self.host.input_event(InputEvent::KeyUp { key: key.into() });
        self.tick(1);
    }

    fn text(&mut self, text: &str) {
        self.host.input_event(InputEvent::Text { text: text.into() });
        self.tick(1);
    }

    fn int(&self, name: &str) -> Option<i64> {
        self.host.state_json().get(name)?.as_i64()
    }

    fn boolean(&self, name: &str) -> Option<bool> {
        self.host.state_json().get(name)?.as_bool()
    }

    fn string(&self, name: &str) -> Option<String> {
        Some(self.host.state_json().get(name)?.as_str()?.to_string())
    }

    /// A `let` binding from the last frame, by name (Garden's own panel
    /// inspection channel).
    fn value(&self, name: &str) -> Option<i64> {
        self.host.observed_json().get(name)?.as_i64()
    }

    /// The single `state` slot whose key contains `needle` — the animators
    /// inside a component are keyed by their whole call path, and the path
    /// depends on how the component was imported, so a test matches on the
    /// animator's own variable rather than spelling the path out.
    fn anim(&self, needle: &str) -> f64 {
        let matches: Vec<f64> = self
            .host
            .state_json()
            .iter()
            .filter(|(k, _)| k.contains(needle))
            .filter_map(|(_, v)| v.as_f64())
            .collect();
        assert_eq!(matches.len(), 1, "one animator matches `{needle}`");
        matches[0]
    }
}

#[test]
fn bloom_is_importable_from_a_pushed_drawer() {
    // `from_source` has no file to resolve imports against: this passes only
    // because the library is a package bundled in memory. `bloom` is
    // the module named like the package — the facade — and `bloom/motion` &c.
    // are its siblings.
    let ui = Ui::new("import bloom\nlet v = bloom.VERSION\n");
    assert_eq!(ui.value("v"), Some(4));
    let ui = Ui::new("import bloom/motion: ease_to\nlet v = int(ease_to(1.0, 1.0))\n");
    assert_eq!(ui.value("v"), Some(1));
}

#[test]
fn a_button_fires_on_release_inside_it() {
    let mut ui = Ui::new(
        "import bloom: button\n\
         state hits = 0\n\
         if button(rect(20, 20, 120, 30), \"Save\") then hits += 1 end\n",
    );
    ui.click(60, 35);
    assert_eq!(ui.int("hits"), Some(1));

    // A press inside that releases outside is not a click.
    ui.press(60, 35);
    ui.release_at(300, 200);
    assert_eq!(
        ui.int("hits"),
        Some(1),
        "sliding off a button cancels the click"
    );
}

#[test]
fn a_switch_toggles_and_its_knob_settles_exactly() {
    let mut ui = Ui::new(
        "import bloom: switch\n\
         state on = false\n\
         on = switch(rect(20, 20, 46, 24), on)\n",
    );
    ui.click(40, 32);
    assert_eq!(ui.boolean("on"), Some(true));

    // The knob is a spring: still travelling right after the toggle, and
    // parked exactly on 1.0 half a second later — animation that never quite
    // arrives would make every still frame differ.
    assert!(ui.anim("bloom/motion::x") < 1.0);
    ui.tick(40);
    assert_eq!(ui.anim("bloom/motion::x"), 1.0);
}

#[test]
fn an_open_menu_captures_input_from_the_panel_under_it() {
    let mut ui = Ui::new(
        "import bloom: dropdown, button\n\
         state picked = -1\n\
         state under = 0\n\
         let c = dropdown(rect(20, 20, 140, 30), \"Actions\", [\"Rename\", \"Delete\"])\n\
         if c >= 0 then picked = c end\n\
         if button(rect(20, 150, 100, 28), \"Under\") then under += 1 end\n",
    );
    ui.click(60, 35); // opens the menu
    ui.tick(20); // let it finish opening
    ui.click(60, 105); // lands on the popup's second row, over the button below
    assert_eq!(
        ui.int("under"),
        Some(0),
        "the button under the menu never saw the click"
    );
    assert_eq!(ui.int("picked"), Some(1), "the menu row took it instead");

    // With the menu closed the same button works again.
    ui.tick(20);
    ui.click(60, 164);
    assert_eq!(ui.int("under"), Some(1));
}

#[test]
fn escape_closes_a_menu_and_gives_the_panel_its_input_back() {
    let mut ui = Ui::new(
        "import bloom: dropdown, menu_any_open\n\
         let c = dropdown(rect(20, 20, 140, 30), \"Actions\", [\"Rename\", \"Delete\"])\n\
         let open = if menu_any_open() then 1 else 0 end\n",
    );
    ui.click(60, 35);
    assert_eq!(ui.value("open"), Some(1));
    ui.key("escape");
    assert_eq!(ui.value("open"), Some(0));
}

#[test]
fn tab_moves_focus_and_return_fires_the_focused_button() {
    let mut ui = Ui::new(
        "import bloom: button\n\
         state a = 0\n\
         state b = 0\n\
         if button(rect(20, 20, 100, 28), \"A\", {id: \"a\"}) then a += 1 end\n\
         if button(rect(20, 60, 100, 28), \"B\", {id: \"b\"}) then b += 1 end\n",
    );
    // Tab is applied against the ring the previous frame built, so focus lands
    // on the first control in draw order on the frame after the key.
    ui.key("tab");
    ui.tick(1);
    ui.key("return");
    assert_eq!(ui.int("a"), Some(1));
    assert_eq!(ui.int("b"), Some(0));

    ui.key("tab");
    ui.tick(1);
    ui.key("return");
    assert_eq!(ui.int("b"), Some(1), "the ring moved on to the next control");
}

/// The app moves the keyboard itself on the frame of the Tab press: the ring
/// does not take it one control further on the next.
#[test]
fn a_focus_request_on_the_frame_of_the_tab_wins_over_the_ring() {
    let ring = "import bloom: focusable\nstate owner = \"\"\n";
    let widgets = "for id in [\"a\", \"b\", \"c\"] do focusable(id) end\n";
    let end = "if key_pressed(\"x\") then focus_request(\"a\") end\n\
               let on = index_of([\"\", \"a\", \"b\", \"c\"], focus_owner())\n";
    let on = |app: &str, keys: &[&str]| {
        let mut ui = Ui::new(app);
        for key in keys {
            ui.key(key);
            ui.tick(2);
        }
        ui.value("on")
    };
    // Nobody's request: plain Tab walks a, b.
    assert_eq!(on(&format!("{ring}{widgets}{end}"), &["x", "tab"]), Some(2));
    // From `a`, to `b`, asked for before the widgets and after them.
    let ask = "if key_pressed(\"tab\") then focus_request(\"b\") end\n";
    assert_eq!(on(&format!("{ring}{ask}{widgets}{end}"), &["x", "tab"]), Some(2));
    assert_eq!(on(&format!("{ring}{widgets}{ask}{end}"), &["x", "tab"]), Some(2));
    // Taking the keyboard away holds too.
    let clear = "if key_pressed(\"tab\") then focus_request(nil) end\n";
    assert_eq!(on(&format!("{ring}{widgets}{clear}{end}"), &["x", "tab"]), Some(0));
}

#[test]
fn tab_enters_ring_off_leaves_tab_to_the_app_until_a_control_is_focused() {
    let mut ui = Ui::new(
        "import bloom\n\
         bloom.tab_enters_ring(false)\n\
         state a = 0\n\
         state b = 0\n\
         if bloom.button(rect(20, 20, 100, 28), \"A\", {id: \"a\"}) then a += 1 end\n\
         if bloom.button(rect(20, 60, 100, 28), \"B\", {id: \"b\"}) then b += 1 end\n",
    );
    // Nothing focused: Tab does not focus the first control.
    ui.key("tab");
    ui.tick(1);
    ui.key("return");
    assert_eq!((ui.int("a"), ui.int("b")), (Some(0), Some(0)));

    // From a focused control, Tab still walks the ring.
    ui.click(60, 34);
    assert_eq!(ui.int("a"), Some(1));
    ui.key("tab");
    ui.tick(1);
    ui.key("return");
    assert_eq!(ui.int("b"), Some(1), "the ring moved on from the focused control");
}

#[test]
fn a_text_field_edits_at_the_caret() {
    let mut ui = Ui::new(
        "import bloom: text_field\n\
         state text = \"ab\"\n\
         let f = text_field(rect(20, 20, 200, 30), text, {id: \"f\"})\n\
         text = f.text\n",
    );
    ui.click(190, 35); // focus, caret past the end of the text
    ui.text("c");
    assert_eq!(ui.string("text").as_deref(), Some("abc"));
    ui.key("left");
    ui.key("backspace");
    assert_eq!(
        ui.string("text").as_deref(),
        Some("ac"),
        "backspace deletes before the caret, not at the end"
    );
}

#[test]
fn toasts_expire_on_their_own_clock() {
    let mut ui = Ui::new(
        "import bloom: toast, toasts, toast_count, button\n\
         if button(rect(20, 20, 100, 28), \"Go\") then toast(\"Saved\", \"success\") end\n\
         toasts(rect(0, 0, screen_width(), screen_height()), {life: 0.5})\n\
         let live = toast_count()\n",
    );
    ui.click(60, 34);
    assert_eq!(ui.value("live"), Some(1));
    ui.tick(40); // past the 0.5s life at 60 fps
    assert_eq!(
        ui.value("live"),
        Some(0),
        "the toast expired without anyone dismissing it"
    );
}

#[test]
fn a_dialog_blocks_the_panel_and_escape_closes_it() {
    let mut ui = Ui::new(
        "import bloom: dialog, dialog_open, button\n\
         state opened = 0\n\
         state clicks = 0\n\
         if button(rect(20, 20, 100, 28), \"Open\") then dialog_open(\"d\") end\n\
         if button(rect(20, 260, 100, 28), \"Other\") then clicks += 1 end\n\
         let d = dialog(\"d\", 200, 120, \"Title\")\n\
         let is_open = if d.open then 1 else 0 end\n",
    );
    ui.click(60, 34);
    ui.tick(15);
    assert_eq!(ui.value("is_open"), Some(1));
    ui.click(60, 274); // a control behind the modal
    assert_eq!(ui.int("clicks"), Some(0), "the backdrop swallowed it");
    ui.key("escape");
    assert_eq!(ui.value("is_open"), Some(0));
    ui.tick(20);
    ui.click(60, 274);
    assert_eq!(ui.int("clicks"), Some(1), "and input comes back after");
}

#[test]
fn a_dialogs_own_controls_work_and_the_page_under_it_does_not() {
    // The dialog box is 200 x 120, centred in 400 x 300: x 100..300,
    // y 90..210. "Under" sits inside that box but is drawn *before* the
    // dialog, as the page underneath; "Inside" is drawn into the dialog's
    // content after the call.
    let mut ui = Ui::new(
        "import bloom: dialog, dialog_open, button\n\
         state under = 0\n\
         state inside = 0\n\
         state started = false\n\
         if !started then dialog_open(\"d\"); started = true end\n\
         if button(rect(110, 170, 80, 26), \"Under\") then under += 1 end\n\
         let d = dialog(\"d\", 200, 120, \"Title\")\n\
         if d.open && button(rect(d.content.x, d.content.y + d.content.h - 26, 80, 26), \"Inside\") then inside += 1 end\n",
    );
    ui.tick(20);
    ui.click(150, 183);
    assert_eq!(ui.int("inside"), Some(1), "a button inside the dialog fires");
    assert_eq!(ui.int("under"), Some(0), "the page under the box stays inert");
}

#[test]
fn every_component_draws_without_erroring() {
    // The whole surface in one frame: a smoke test that keeps a renamed helper
    // or a bad arity from reaching a panel.
    let mut ui = Ui::new(include_str!("fixtures/bloom_smoke.ptl"));
    ui.tick(30);
    let cmds = ui.host.frame(DT, ui.frame).expect("a clean frame");
    assert!(cmds.len() > 40, "the smoke panel drew {} commands", cmds.len());
}

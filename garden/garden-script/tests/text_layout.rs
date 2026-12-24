//! Integration tests for the text_layout placement library as a Garden panel
//! sees it: the package is bundled in memory (so `import text_layout` works from a
//! pushed drawer with no directory of its own), and the placement is checked
//! against the host's *real* font metrics rather than an assumed proportion.
//!
//! These are the library's tests, not Garden's. They live here for the same
//! reason bloom's do — this is a host that embeds it, and it is the host that
//! answers `text_metrics`, so a test that mocked the metrics would be testing
//! its own arithmetic.

use garden_script::PanelHost;
use petal_ui::draw::VerticalMetrics;

const W: i32 = 400;
const H: i32 = 300;

/// Run one frame of `source` and hand back the panel, for reading `let`
/// bindings out of. Nothing here needs input or animation: placement is a pure
/// function of the box, the style and the host's metrics.
struct Ui {
    host: PanelHost,
}

impl Ui {
    fn new(source: &str) -> Ui {
        Ui::build(source, None)
    }

    /// A panel whose host has published `vertical` for both roles — what
    /// garden-app does with the numbers it measures off the renderer
    /// (`adopt_font`). A bare `PanelHost` publishes nothing, which is a
    /// supported state, not a broken one: the script then measures the
    /// built-in proportions.
    fn with_metrics(source: &str, vertical: VerticalMetrics) -> Ui {
        Ui::build(source, Some(vertical))
    }

    fn build(source: &str, vertical: Option<VerticalMetrics>) -> Ui {
        let mut host = PanelHost::from_source("text-layout-test", &format!("import ui; {source}")).expect("compiles");
        host.set_dimensions(W, H);
        if let Some(v) = vertical {
            // A plausible proportional table, so the advances move with the
            // vertical metrics rather than staying on the monospace estimate.
            let ratios = vec![0.55f64; 128];
            host.set_font_metrics_with_ui(ratios.clone(), v, ratios, v);
        }
        host.frame(1.0 / 60.0, 0).expect("frame");
        Ui { host }
    }

    fn float(&self, name: &str) -> f64 {
        self.host
            .observed_json()
            .get(name)
            .unwrap_or_else(|| panic!("no binding `{name}`"))
            .as_f64()
            .unwrap_or_else(|| panic!("`{name}` is not a number"))
    }

    fn int(&self, name: &str) -> i64 {
        self.host
            .observed_json()
            .get(name)
            .unwrap_or_else(|| panic!("no binding `{name}`"))
            .as_i64()
            .unwrap_or_else(|| panic!("`{name}` is not an int"))
    }

    fn string(&self, name: &str) -> String {
        self.host
            .observed_json()
            .get(name)
            .unwrap_or_else(|| panic!("no binding `{name}`"))
            .as_str()
            .unwrap_or_else(|| panic!("`{name}` is not a string"))
            .to_string()
    }
}

#[test]
fn text_layout_is_importable_from_a_pushed_drawer() {
    // `from_source` has no file to resolve imports against: this passes only
    // because the library is a package bundled in memory. It is always there
    // when bloom is, because bloom imports it (petal's `bloom` feature turns
    // on `text_layout`).
    let ui = Ui::new("import text_layout\nlet v = text_layout.VERSION\n");
    assert_eq!(ui.int("v"), 2);
    let ui = Ui::new("import text_layout/fit: elide\nlet s = elide(\"abc\", 12, 999)\n");
    assert_eq!(ui.string("s"), "abc");
}

/// A face nothing else would produce, so a reading of it is proof the host's
/// numbers reached the script rather than the built-in guess (0.8 / 0.2 / 1.2 /
/// 0.7 / 0.52).
const PROBE_FACE: VerticalMetrics = VerticalMetrics {
    baseline: 1.05,
    descent: 0.35,
    line_height: 1.4,
    cap_height: 0.73,
    x_height: 0.51,
};

#[test]
fn a_script_measures_the_metrics_its_host_published() {
    // The whole point of the binding: a panel asks about *this* host's face.
    // Garden's own numbers come off cosmic-text in garden-app; here the test
    // plays that part, so a regression in the plumbing between
    // `set_font_metrics_with_ui` and `text_metrics` fails right here.
    let src = "let m = text_metrics(20)\n\
               let baseline = m.baseline\n\
               let line_height = m.line_height\n\
               let cap = m.cap_height\n\
               let desc = m.descent\n";
    let ui = Ui::with_metrics(src, PROBE_FACE);
    assert!((ui.float("baseline") - 21.0).abs() < 0.001, "1.05 × 20");
    assert!((ui.float("desc") - 7.0).abs() < 0.001, "0.35 × 20");
    assert!((ui.float("line_height") - 28.0).abs() < 0.001, "1.4 × 20");
    assert!((ui.float("cap") - 14.6).abs() < 0.001, "0.73 × 20");

    // Metrics are px at the style's size, so one published record serves every
    // size.
    let ui = Ui::with_metrics("let b = text_metrics(10).baseline\n", PROBE_FACE);
    assert!((ui.float("b") - 10.5).abs() < 0.001);
}

#[test]
fn a_bold_variant_reports_a_published_baseline_not_the_built_in_guess() {
    // `{font: "ui", weight: 700}` resolves to the `ui@700` entry. Published
    // with advances alone, that entry used to carry the built-in proportions
    // (a baseline 0.8 x the size) beside a regular cut measured at 1.05, so a
    // name in bold and a timestamp in regular could not share a baseline.
    let src = "let regular = text_metrics({size: 20, font: \"ui\"}).baseline\n\
               let bold = text_metrics({size: 20, font: \"ui\", weight: 700}).baseline\n";
    let host = |measured: Option<VerticalMetrics>| {
        let mut host = PanelHost::from_source("text-layout-test", &format!("import ui; {src}")).expect("compiles");
        host.set_dimensions(W, H);
        let ratios = vec![0.55f64; 128];
        host.set_font_metrics_with_ui(ratios.clone(), PROBE_FACE, ratios, PROBE_FACE);
        match measured {
            Some(v) => host.set_font_variant_metrics("ui", 700, false, vec![0.6; 128], v),
            None => host.set_font_variant_ratios("ui", 700, false, vec![0.6; 128]),
        }
        host.frame(1.0 / 60.0, 0).expect("frame");
        Ui { host }
    };

    // Advances only: the variant sits where its family's regular cut does.
    let ui = host(None);
    assert!((ui.float("regular") - 21.0).abs() < 0.001);
    assert!((ui.float("bold") - 21.0).abs() < 0.001, "got {}", ui.float("bold"));

    // Measured: the variant's own numbers win.
    let ui = host(Some(VerticalMetrics { baseline: 1.1, ..PROBE_FACE }));
    assert!((ui.float("regular") - 21.0).abs() < 0.001);
    assert!((ui.float("bold") - 22.0).abs() < 0.001, "got {}", ui.float("bold"));
}

#[test]
fn a_semibold_run_is_as_wide_as_the_bold_it_is_drawn_in() {
    // Garden draws a weight of 600 or more in Inter Bold and publishes that
    // cut as `ui@700`. Measured as regular, a 600 label overran the box it was
    // given.
    let src = "let regular = text_width(\"semibold label\", {size: 20, font: \"ui\"})\n\
               let medium = text_width(\"semibold label\", {size: 20, font: \"ui\", weight: 500})\n\
               let semibold = text_width(\"semibold label\", {size: 20, font: \"ui\", weight: 600})\n\
               let no_face = text_width(\"semibold label\", {size: 20, weight: 650})\n\
               let bold = text_width(\"semibold label\", {size: 20, font: \"ui\", weight: 700})\n";
    let mut host = PanelHost::from_source("text-layout-test", &format!("import ui; {src}")).expect("compiles");
    host.set_dimensions(W, H);
    let ratios = vec![0.55f64; 128];
    host.set_font_metrics_with_ui(ratios.clone(), PROBE_FACE, ratios, PROBE_FACE);
    host.set_font_variant_ratios("ui", 700, false, vec![0.6; 128]);
    // The face of a style that names none, as Garden sets it from its theme.
    host.set_default_font(Some("ui"));
    host.frame(1.0 / 60.0, 0).expect("frame");
    let ui = Ui { host };
    assert!(ui.float("bold") > ui.float("regular"), "the cuts differ");
    assert_eq!(ui.float("semibold"), ui.float("bold"));
    assert_eq!(ui.float("no_face"), ui.float("bold"));
    assert_eq!(ui.float("medium"), ui.float("regular"));
}

#[test]
fn a_host_that_publishes_nothing_still_answers() {
    // A bare PanelHost has bound no face. That is a supported state — an
    // embedder may have no measurements to give — and a script must get usable
    // proportions rather than zeros, which would collapse every centred label
    // onto the baseline.
    let ui = Ui::new(
        "let m = text_metrics(20)\n\
         let baseline = m.baseline\n\
         let cap = m.cap_height\n\
         let desc = m.descent\n",
    );
    assert!((ui.float("baseline") - 16.0).abs() < 0.001, "0.8 × 20");
    assert!((ui.float("cap") - 14.0).abs() < 0.001, "0.7 × 20");
    assert!(
        ui.float("baseline") > ui.float("cap") && ui.float("desc") > 0.0,
        "the defaults describe a plausible face"
    );
}

#[test]
fn placement_follows_the_published_face() {
    // Not just reported — *used*. The same box and the same style place the
    // baseline differently under a different face, which is the difference
    // between a label centred on this host and a label centred on a guess.
    let src = "import text_layout: text_line_y\n\
               let y = text_line_y(Rect(0, 0, 40, 40), {size: 20})\n";
    let guessed = Ui::new(src).float("y");
    let published = Ui::with_metrics(src, PROBE_FACE).float("y");
    // Default: 20 + 14/2 - 16 = 11. Probe face: 20 + 14.6/2 - 21 = 6.3.
    assert!((guessed - 11.0).abs() < 0.001, "got {guessed}");
    assert!((published - 6.3).abs() < 0.001, "got {published}");
}

#[test]
fn a_centred_label_centres_its_cap_height() {
    // The property the library exists for: the ink of a capital, not the line
    // box, is what lands on the box's middle. A label with no descender looks
    // high when its line box is centred instead.
    let ui = Ui::new(
        "import text_layout: text_baseline\n\
         let r = Rect(0, 40, 200, 30)\n\
         let st = {size: 16}\n\
         let m = text_metrics(st)\n\
         let base = text_baseline(r, st)\n\
         let ink_top = base - m.cap_height\n\
         let ink_mid = (ink_top + base) / 2.0\n",
    );
    assert!(
        (ui.float("ink_mid") - 55.0).abs() < 0.001,
        "cap ink centred on the box's middle (55), got {}",
        ui.float("ink_mid")
    );
}

#[test]
fn the_drawn_y_is_the_baseline_less_the_faces_own_offset() {
    // `draw_text` takes a line-box top, a script reasons in baselines, and
    // `text_top` is the only conversion between them. Getting this backwards is
    // the bug in its purest form, so it is asserted directly.
    let ui = Ui::new(
        "import text_layout: text_baseline, text_top, text_line_y\n\
         let r = Rect(0, 0, 100, 40)\n\
         let st = {size: 14}\n\
         let m = text_metrics(st)\n\
         let base = text_baseline(r, st)\n\
         let top = text_top(base, st)\n\
         let same = text_line_y(r, st)\n\
         let gap = base - top\n",
    );
    let ui_m = ui.float("gap");
    let ui_baseline = Ui::new("let b = text_metrics(14).baseline\n").float("b");
    assert!((ui_m - ui_baseline).abs() < 0.001, "text_top undoes baseline");
    assert!(
        (ui.float("top") - ui.float("same")).abs() < 0.001,
        "text_line_y is text_top of text_baseline"
    );
}

#[test]
fn vertical_alignment_pins_the_edge_it_names() {
    let ui = Ui::new(
        "import text_layout: text_baseline\n\
         let r = Rect(0, 20, 100, 60)\n\
         let st = {size: 14}\n\
         let m = text_metrics(st)\n\
         let top = text_baseline(r, st, \"top\") - m.baseline\n\
         let bottom = text_baseline(r, st, \"bottom\") + m.descent\n\
         let onbase = text_baseline(r, st, \"baseline\")\n",
    );
    assert!(
        (ui.float("top") - 20.0).abs() < 0.001,
        "\"top\" puts the line box's top on r.y"
    );
    assert!(
        (ui.float("bottom") - 80.0).abs() < 0.001,
        "\"bottom\" puts the descenders on r.y + r.h"
    );
    assert!(
        (ui.float("onbase") - 80.0).abs() < 0.001,
        "\"baseline\" makes r.y + r.h the baseline itself"
    );
}

#[test]
fn horizontal_alignment_uses_the_width_it_will_draw() {
    let ui = Ui::new(
        "import text_layout: text_place\n\
         let r = Rect(10, 0, 200, 30)\n\
         let st = {size: 14}\n\
         let l = text_place(\"Save\", r, st, \"left\")\n\
         let c = text_place(\"Save\", r, st, \"center\")\n\
         let g = text_place(\"Save\", r, st, \"right\")\n\
         let lx = l.x\n\
         let cx = c.x\n\
         let gx = g.x\n\
         let w = l.w\n",
    );
    let w = ui.float("w");
    assert!(w > 0.0, "a measured run has a width");
    assert!((ui.float("lx") - 10.0).abs() < 0.001);
    assert!((ui.float("cx") - (10.0 + (200.0 - w) / 2.0)).abs() < 0.001);
    assert!((ui.float("gx") - (10.0 + 200.0 - w)).abs() < 0.001);
}

#[test]
fn wrapping_fits_the_box_and_keeps_the_words() {
    let ui = Ui::new(
        "import text_layout: wrap_text, lines_width\n\
         let st = {size: 12}\n\
         let src = \"the quick brown fox jumps over the lazy dog\"\n\
         let lines = wrap_text(src, st, 100)\n\
         let n = len(lines)\n\
         let widest = lines_width(lines, st)\n\
         let rejoined = join(lines, \" \")\n",
    );
    assert!(ui.int("n") > 1, "a long line wraps");
    assert!(
        ui.float("widest") <= 100.0,
        "no line is wider than the box: {}",
        ui.float("widest")
    );
    assert_eq!(
        ui.string("rejoined"),
        "the quick brown fox jumps over the lazy dog",
        "wrapping breaks the text, it does not edit it"
    );
}

#[test]
fn a_word_wider_than_the_box_breaks_instead_of_overflowing() {
    // The case a naive wrapper ("find the last space") loops forever on.
    let ui = Ui::new(
        "import text_layout: wrap_text, lines_width\n\
         let st = {size: 12}\n\
         let lines = wrap_text(\"supercalifragilistic\", st, 40)\n\
         let n = len(lines)\n\
         let widest = lines_width(lines, st)\n",
    );
    assert!(ui.int("n") > 1, "it broke rather than overflowing");
    assert!(ui.float("widest") <= 40.0);
}

#[test]
fn elision_fits_including_its_own_ellipsis() {
    let ui = Ui::new(
        "import text_layout: elide\n\
         let st = {size: 12}\n\
         let src = \"core-stdlib/text-layout/src/place.ptl\"\n\
         let head = elide(src, st, 90)\n\
         let tail = elide(src, st, 90, \"tail\")\n\
         let both = elide(src, st, 90, \"both\")\n\
         let hw = float(text_width(head, st))\n\
         let tw = float(text_width(tail, st))\n\
         let bw = float(text_width(both, st))\n",
    );
    for (name, width) in [("head", "hw"), ("tail", "tw"), ("both", "bw")] {
        assert!(
            ui.float(width) <= 90.0,
            "{name} fits the budget it was given: {}",
            ui.float(width)
        );
        assert!(ui.string(name).contains('…'), "{name} marks the cut");
    }
    let src = "core-stdlib/text-layout/src/place.ptl";
    assert!(
        src.starts_with(ui.string("head").trim_end_matches('…')),
        "the default keeps the head: {:?}",
        ui.string("head")
    );
    assert!(
        src.ends_with(ui.string("tail").trim_start_matches('…')),
        "\"tail\" keeps the end, which is what a path wants: {:?}",
        ui.string("tail")
    );
}

#[test]
fn a_block_reports_the_lines_it_placed_and_the_room_it_took() {
    let ui = Ui::new(
        "import text_layout: text_block\n\
         let r = Rect(10, 20, 120, 200)\n\
         let st = {size: 12}\n\
         let b = text_block(\"the quick brown fox jumps over the lazy dog\", r, st)\n\
         let n = len(b.lines)\n\
         let h = b.h\n\
         let first_y = b.lines[0].y\n\
         let second_y = b.lines[1].y\n\
         let step = text_metrics(st).line_height\n\
         let over = if b.overflow then 1 else 0 end\n",
    );
    assert!(ui.int("n") > 1);
    assert_eq!(ui.int("over"), 0, "it fitted, so it did not overflow");
    assert!(
        (ui.float("second_y") - ui.float("first_y") - ui.float("step")).abs() < 0.001,
        "consecutive lines are one line_height apart"
    );
    // Ink to ink, not one whole line box per line: a box fitted to
    // `count × line_height` carries a leading above the first line that
    // nothing is drawn in, and looks bottom-heavy.
    assert!(
        ui.float("h") < ui.int("n") as f64 * ui.float("step"),
        "the block's height is ink to ink"
    );
}

#[test]
fn a_line_limit_elides_the_last_line() {
    let ui = Ui::new(
        "import text_layout: text_block\n\
         let r = Rect(0, 0, 120, 200)\n\
         let st = {size: 12}\n\
         let b = text_block(\"the quick brown fox jumps over the lazy dog\", r, st, {lines: 2})\n\
         let n = len(b.lines)\n\
         let last = b.lines[1].text\n\
         let over = if b.overflow then 1 else 0 end\n",
    );
    assert_eq!(ui.int("n"), 2, "it stopped at the limit");
    assert!(
        ui.string("last").contains('…'),
        "the last line says there was more: {:?}",
        ui.string("last")
    );
    assert_eq!(ui.int("over"), 1, "and the record says so too");
}

#[test]
fn a_caret_hit_test_snaps_to_the_nearer_character() {
    let ui = Ui::new(
        "import text_layout: caret_index, caret_x\n\
         let st = {size: 14}\n\
         let s = \"hello world\"\n\
         let at_start = caret_index(s, st, 0.0)\n\
         let past_end = caret_index(s, st, 9999.0)\n\
         let x3 = caret_x(s, st, 3)\n\
         let round_trip = caret_index(s, st, x3)\n",
    );
    assert_eq!(ui.int("at_start"), 0);
    assert_eq!(
        ui.int("past_end"),
        "hello world".chars().count() as i64,
        "past the end clamps to the end, not past it"
    );
    assert_eq!(
        ui.int("round_trip"),
        3,
        "the x of a caret hit-tests back to its own index"
    );
}

// ── rich_text ─────────────────────────────────────────────────────────────

/// A bare host measures every glyph at 0.6 of the size, so at size 10 a
/// character is 6 px wide and the widths below can be counted.
const RICH: &str = r#"
import text_layout: rich_text, draw_rich_text, text_block, wrap_text
let st = {size: 10, color: :202020}

fn box(w: num) -> record
  rect(20, 30, w, 0)

# Each line as one string, a "|" between two runs.
fn rows(b: record) -> list
  for i in range(0, len(b.lines)) do
    join(map(filter(b.runs, fn(q) -> q.line == i), fn(q) -> q.text), "|")

fn rtrim(s: string) -> string
  if ends_with(s, " ") then rtrim(char_slice(s, 0, char_len(s) - 1)) else s end
"#;

fn rich(source: &str) -> Ui {
    Ui::new(&format!("{RICH}\n{source}"))
}

#[test]
fn one_plain_piece_breaks_where_text_wrap_does() {
    // `rtrim`: the blanks at the end of a line belong to no run. The two-word
    // text starts with an indent, which stays on its line.
    let ui = rich(
        r#"
let texts = ["the quick brown fox  jumps over the lazy dog", "one\n\ntwo three \nfour",
  "a supercalifragilistic word", "  an indent", "", "   "]
let bad = []
let checked = 0
for s in texts do
  for w in range(0, 300, 7) do
    let want = map(wrap_text(s, st, w), rtrim)
    checked += 1
    if rows(rich_text([s], box(w), st)) != want then bad = append(bad, "{s} at {w}: {want}") end
    # A kept word after a newline takes the slow way for the whole text.
    let slow = rows(rich_text([s, {text: "\nend", keep: true}], box(w), st))
    if w >= 18 && slow != append(want, "end") then bad = append(bad, "slow {s} at {w}: {slow}") end
let said = join(bad, " / ")
"#,
    );
    assert_eq!(ui.string("said"), "");
    assert!(ui.int("checked") > 200);
}

#[test]
fn pieces_that_measure_alike_give_the_same_runs_by_either_way() {
    // `keep` on a one-word piece changes no line, and it turns the shortcut
    // through `text_wrap_rows` off.
    let ui = rich(
        r#"
fn pieces(keep: bool) -> list
  ["The quick ", {text: "brown", color: :ff0000, id: 1, keep: keep}, " fox jumps, ",
    {text: "over the lazy", color: :00ff00, id: "b"}, " dog", {text: "\nand a supercalifragilistic", color: :0000ff}, ". End"]

let bad = []
let n = 0
for w in range(5, 400, 3) do
  let a = rich_text(pieces(false), box(w + 0.5), st)
  let b = rich_text(pieces(true), box(w + 0.5), st)
  n = max(n, len(a.lines))
  if len(a.runs) != len(b.runs) || len(a.lines) != len(b.lines) || a.overflow != b.overflow then
    bad = append(bad, "{w}: {rows(a)} {rows(b)}")
    continue
  for i in range(0, len(a.runs)) do
    let p = a.runs[i]
    let q = b.runs[i]
    if p.text != q.text || p.line != q.line || p.id != q.id || p.style != q.style || abs(p.x - q.x) > 0.001 || p.y != q.y then
      bad = append(bad, "{w}: {p} {q}")
let said = join(bad, " / ")
"#,
    );
    assert_eq!(ui.string("said"), "");
    assert!(ui.int("n") > 10, "the narrow boxes wrapped");
}

#[test]
fn a_comma_after_a_bold_word_stays_with_it() {
    // "it costs $18," is 13 characters. In 12 the number goes down with its
    // comma, and the comma never starts a line at any width.
    let ui = rich(
        r#"
let ps = ["it costs ", {text: "$18", weight: 700}, ", or more"]
let fits = join(rows(rich_text(ps, box(13 * 6), st)), "/")
let short = join(rows(rich_text(ps, box(12 * 6), st)), "/")
let led = 0
for w in range(24, 200) do
  for line in rows(rich_text(ps, box(w), st)) do
    if starts_with(line, ",") then led += 1 end
"#,
    );
    assert_eq!(ui.string("fits"), "it costs |$18|,/or more");
    assert_eq!(ui.string("short"), "it costs/$18|, or more");
    assert_eq!(ui.int("led"), 0);
}

#[test]
fn a_kept_phrase_moves_whole_and_wraps_only_when_it_cannot_fit() {
    let ui = rich(
        r#"
fn at(w: num, keep: bool) -> string
  join(rows(rich_text(["go at ", {text: "12 sea knots", keep: keep}, "."], box(w), st)), "/")

let loose = at(13 * 6, false)
let whole = at(13 * 6, true)
let narrow = at(8 * 6, true)
let over = rich_text([{text: "12 sea knots", keep: true}], box(8 * 6), st).overflow
"#,
    );
    assert_eq!(ui.string("loose"), "go at |12 sea/knots|.");
    assert_eq!(ui.string("whole"), "go at/12 sea knots|.");
    assert_eq!(ui.string("narrow"), "go at |12/sea/knots|.");
    assert_eq!(ui.host.observed_json()["over"], false, "it wrapped, so it fits");
}

#[test]
fn runs_of_two_sizes_share_a_baseline() {
    let src = r#"
let b = rich_text(["small ", {text: "large", size: 20}, " small again and again"], box(120), st, {lead: 24})
let p = b.runs[0]
let q = b.runs[1]
let pb = p.y + text_metrics(p.style).baseline
let qb = q.y + text_metrics(q.style).baseline
let base = b.lines[0].baseline
let step = b.lines[1].baseline - base
let tall = q.rect.h
let block = text_block("small", box(120), st)
let first = block.lines[0].baseline
let one = rich_text(["small"], box(120), st).h - block.h
"#;
    for ui in [rich(src), Ui::with_metrics(&format!("{RICH}\n{src}"), PROBE_FACE)] {
        assert!((ui.float("pb") - ui.float("base")).abs() < 0.001);
        assert!((ui.float("qb") - ui.float("base")).abs() < 0.001);
        assert!((ui.float("step") - 24.0).abs() < 0.001, "the base style's step, whatever is on the line");
        assert!((ui.float("tall") - 24.0).abs() < 0.001, "a rect is as high as its line");
        assert!((ui.float("first") - ui.float("base")).abs() < 0.001, "where `text_block` starts");
        assert!(ui.float("one").abs() < 0.001, "and as high as it says");
    }
}

#[test]
fn padding_counts_towards_the_width() {
    // "run code now" is 72 px, and the chip adds 8.
    let ui = rich(
        r#"
fn at(w: num) -> record
  rich_text(["run ", {text: "code", pad: 4}, " now"], box(w), st)

let fits = join(rows(at(80)), "/")
let short = join(rows(at(79)), "/")
let b = at(80)
let chip = b.runs[1]
let x = chip.x
let left = chip.rect.x
let wide = chip.rect.w
let next = b.runs[2].x
let w = b.lines[0].w
"#,
    );
    assert_eq!(ui.string("fits"), "run |code| now");
    assert_eq!(ui.string("short"), "run |code/now");
    assert!((ui.float("left") - 44.0).abs() < 0.001, "20 + 4 characters");
    assert!((ui.float("x") - 48.0).abs() < 0.001, "4 px in from its rect");
    assert!((ui.float("wide") - 32.0).abs() < 0.001);
    assert!((ui.float("next") - 76.0).abs() < 0.001, "after the padding on the right");
    assert!((ui.float("w") - 80.0).abs() < 0.001);
}

#[test]
fn a_newline_breaks_and_a_long_word_is_cut() {
    let ui = rich(
        r#"
let hard = join(rows(rich_text(["one\ntwo ", {text: "three\n\nfour", weight: 700}], box(600), st)), "/")
let none = join(rows(rich_text(["one two\n", {text: "three", weight: 700}, " four"], box(0), st)), "/")
let ps = ["ab", {text: "cdefgh", weight: 700, pad: 3, id: "x"}, "ij"]
let b = rich_text(ps, box(30), st)
let cut = join(rows(b), "/")
let w = b.w
"#,
    );
    assert_eq!(ui.string("hard"), "one/two |three//four");
    assert_eq!(ui.string("none"), "one two/three| four");
    assert_eq!(ui.string("cut"), "ab|cd/efgh/ij", "30 px: 2 + 2 characters and the padding, then 4 and it");
    assert!(ui.float("w") <= 30.0);
}

#[test]
fn a_piece_over_two_lines_is_two_runs_with_its_id() {
    let ui = rich(
        r#"
let link = {url: "https://example.com", n: 3}
let b = rich_text(["see ", {text: "the long guide", weight: 700, id: link}, "."], box(12 * 6), st)
let shape = join(rows(b), "/")
let ids = len(filter(b.runs, fn(q) -> q.id == link))
let plain = len(filter(b.runs, fn(q) -> q.id == nil))
"#,
    );
    assert_eq!(ui.string("shape"), "see |the long/guide|.");
    assert_eq!(ui.int("ids"), 2);
    assert_eq!(ui.int("plain"), 2);
}

#[test]
fn no_text_is_one_empty_line() {
    let ui = rich(
        r#"
let shapes = for ps in [[], [""], ["", {text: "", weight: 700, pad: 4}]] do
  let b = rich_text(ps, box(100), st)
  "{len(b.runs)} {len(b.lines)} {b.w} {b.h == text_block("", box(100), st).h} {b.overflow}"
let said = join(shapes, "/")
"#,
    );
    assert_eq!(ui.string("said"), "0 1 0.0 true false/0 1 0.0 true false/0 1 0.0 true false");
}

#[test]
fn draw_rich_text_draws_each_run_where_it_was_moved_to() {
    let mut host = PanelHost::from_source(
        "text-layout-test",
        &format!(
            "import ui; {RICH}\n{}",
            r#"
let b = rich_text(["at ", {text: "12", weight: 700, color: :ff0000}], box(200), st)
draw_rich_text(b, 5, 40)
let x0 = b.runs[0].x
let y0 = b.runs[0].y
"#
        ),
    )
    .expect("compiles");
    host.set_dimensions(W, H);
    let cmds = host.frame(1.0 / 60.0, 0).expect("frame");
    let texts: Vec<String> = cmds
        .iter()
        .map(|c| format!("{c:?}"))
        .filter(|c| c.starts_with("Text"))
        .collect();
    assert_eq!(cmds.len(), 2, "the text and nothing else: {cmds:?}");
    assert_eq!(texts.len(), 2);
    assert!(texts[0].contains("\"at \"") && texts[0].contains("x: 25"), "{}", texts[0]);
    assert!(texts[1].contains("\"12\"") && texts[1].contains("700"), "{}", texts[1]);
    let ui = Ui { host };
    assert_eq!(ui.float("x0"), 20.0, "the layout itself did not move");
}

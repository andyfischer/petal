//! Font metrics and text measurement.
//!
//! The [`draw`](crate::draw) vocabulary can *name* a face, a weight, a slant
//! and a letter-spacing on a `text` command; this module is what lets a script
//! know how wide the result will be. Hosts publish measurement data for the
//! faces they can actually render ([`bind_text_metrics`],
//! [`bind_text_advance_table`], [`bind_font_metrics`],
//! [`bind_font_variant_metrics`], [`bind_default_font_name`]); the `text_width`
//! native resolves a [`TextStyle`] against that registry, degrading to the
//! default font when the host lacks a face, so a script measures the same
//! metrics that will be rasterized.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use petal::env::Env;
use petal::native_fn::{NativeResult, PetalCxt};
use petal::value::Value;

use crate::draw::{num_as_f64, num_as_i64};

/// Uniform read by the default `text_width`: monospace advance as a fraction
/// of the font size. See [`bind_text_metrics`].
pub const SYM_TEXT_ADVANCE: &str = "text_advance";

/// Fallback advance ratio when the host hasn't bound one — a typical
/// monospace glyph advances ~0.6× the font size.
pub const DEFAULT_TEXT_ADVANCE: f64 = 0.6;

/// Per-glyph advance table read by `text_width` for proportional fonts:
/// a list of advance-÷-size ratios indexed by Unicode codepoint. When bound,
/// `text_width` sums per-glyph advances instead of `chars × size × ratio`. A
/// codepoint beyond the table's length falls back to [`SYM_TEXT_ADVANCE`].
pub const SYM_TEXT_ADVANCES: &str = "text_advances";

/// The face name the host's *default* font is also registered under, so a
/// style that names no `font` can still find the default face's bold or italic
/// variant: `text_width(s, {weight: 700})` resolves `"<default>@700"`. Hosts
/// set it with [`bind_default_font_name`]; without it, a font-less style
/// measures the plain default metrics whatever its weight.
pub const SYM_TEXT_DEFAULT_FONT: &str = "text_default_font";

/// Per-font metrics read by `text_width(s, size, font)`: a record keyed by
/// font name, each value a record `{advance: float, advances: [float]}` with
/// the same meaning as the default-font [`SYM_TEXT_ADVANCE`] /
/// [`SYM_TEXT_ADVANCES`] bindings. See [`bind_font_metrics`].
pub const SYM_TEXT_FONTS: &str = "text_fonts";

/// Per-font *vertical* metrics for the host's default face:
/// `{baseline, descent, line_height, cap_height, x_height}`, each a fraction
/// of the font size. See [`bind_text_vertical_metrics`] and
/// [`VerticalMetrics`].
pub const SYM_TEXT_VERTICAL: &str = "text_vertical";

/// CSS regular weight — the weight every pre-typography `text` command means.
pub const REGULAR_WEIGHT: u16 = 400;

/// The weight hosts publish their bold cut's metrics under.
const BOLD_WEIGHT: u16 = 700;

/// The lightest weight a host draws in its bold cut.
const BOLD_FROM: u16 = 600;

/// Font size a style record without a `size` field draws at. Styles normally
/// name their size; this only keeps `{color: FG}` from being an error.
pub const DEFAULT_TEXT_SIZE: i64 = 14;

/// Bind the monospace text metric read by the default `text_width` native:
/// the glyph advance as a fraction of the font size (a typical monospace at
/// size 14 advances 8.4 px → ratio 0.6). Hosts with real text shaping can
/// instead register their own `text_width` native before
/// [`register_draw`](crate::draw::register_draw).
pub fn bind_text_metrics(env: &mut Env, advance_ratio: f64) {
    let s = env.intern_symbol(SYM_TEXT_ADVANCE);
    env.set_binding(s, Value::Float(advance_ratio));
}

/// Bind the per-glyph advance table read by the proportional `text_width`:
/// `ratios[codepoint]` is that glyph's advance as a fraction of the font size,
/// measured by the host from its actual font. Codepoints past the table's end
/// fall back to the uniform [`bind_text_metrics`] ratio. Binding this is what
/// lets a script measure a proportional glyph run correctly (centered /
/// right-aligned layout), instead of assuming monospace.
pub fn bind_text_advance_table(env: &mut Env, ratios: &[f64]) {
    let list: Vec<Value> = ratios.iter().map(|r| Value::Float(*r)).collect();
    let id = env.heap_mut().alloc_list(list);
    let s = env.intern_symbol(SYM_TEXT_ADVANCES);
    env.set_binding(s, Value::List(id));
}

/// Measurement data for one font, as ratios of the font size (so one table
/// serves every size — glyph advance scales linearly with size).
#[derive(Clone, Debug, PartialEq)]
pub struct FontMetrics {
    /// Advance ratio used for codepoints the table doesn't cover.
    pub advance: f64,
    /// `advances[codepoint]` = that glyph's advance ÷ font size. May be empty
    /// (a monospace font is fully described by `advance` alone).
    pub advances: Vec<f64>,
    /// Where this face's ink sits relative to a run's `y`. See
    /// [`VerticalMetrics`]; a host that publishes nothing gets the default
    /// UI-sans proportions.
    pub vertical: VerticalMetrics,
    /// The face these metrics were resolved for, so a non-ASCII glyph off the
    /// table can be measured by the host's [`FontSource::glyph_advance`]
    /// instead of guessed at `advance`. Set by the text natives; `None` on a
    /// table a host builds, which only ever guesses.
    face: Option<GlyphFace>,
    /// What this face adds between two letters. Set with `face`, and only
    /// when the host has a [`FontSource`] to ask.
    pairs: Option<Rc<PairTable>>,
}

/// First and last printable ASCII character, and how many there are.
const ASCII_FROM: u32 = 0x20;
const ASCII_TO: u32 = 0x7e;
const ASCII_COUNT: usize = (ASCII_TO - ASCII_FROM + 1) as usize;

/// A pair [`PairTable`] has not asked the host about.
const UNASKED: f32 = f32::MAX;

/// [`FontSource::pair_adjust`]'s answers for one cut of one face, filled as
/// pairs are measured. A flat table for ASCII, since every letter of a wrap
/// looks one up and a hash there would show.
#[derive(Clone, Debug, PartialEq)]
struct PairTable {
    ascii: Box<[Cell<f32>]>,
    rest: RefCell<HashMap<(char, char), f32>>,
}

impl PairTable {
    fn new() -> Self {
        PairTable {
            ascii: vec![Cell::new(UNASKED); ASCII_COUNT * ASCII_COUNT].into_boxed_slice(),
            rest: RefCell::new(HashMap::new()),
        }
    }

    /// Where `a` followed by `b` is in `ascii`, or an index past its end when
    /// either is not printable ASCII.
    #[inline]
    fn slot(a: char, b: char) -> usize {
        let (a, b) = (
            (a as u32).wrapping_sub(ASCII_FROM),
            (b as u32).wrapping_sub(ASCII_FROM),
        );
        if a < ASCII_COUNT as u32 && b < ASCII_COUNT as u32 {
            a as usize * ASCII_COUNT + b as usize
        } else {
            usize::MAX
        }
    }

    /// What `b` straight after `a` adds, ÷ font size.
    #[inline]
    fn get(&self, face: Option<&GlyphFace>, a: char, b: char) -> f64 {
        match self.ascii.get(Self::slot(a, b)) {
            Some(cell) if cell.get() != UNASKED => cell.get() as f64,
            _ => self.look_up(face, a, b),
        }
    }

    /// [`get`](Self::get) for a pair off the ASCII table or not asked yet.
    #[cold]
    #[inline(never)]
    fn look_up(&self, face: Option<&GlyphFace>, a: char, b: char) -> f64 {
        if let Some(hit) = self.rest.borrow().get(&(a, b)) {
            return *hit as f64;
        }
        let Some(face) = face else { return 0.0 };
        let answer =
            with_font_provider(|p| p.pair_adjust(&face.spec, face.weight, face.italic, a, b));
        // No source attached right now: nothing was asked, so nothing is known.
        let Some(answer) = answer else { return 0.0 };
        let adjust = answer.unwrap_or(0.0) as f32;
        match self.ascii.get(Self::slot(a, b)) {
            Some(cell) => cell.set(adjust),
            None => {
                self.rest.borrow_mut().insert((a, b), adjust);
            }
        }
        adjust as f64
    }
}

/// One cut of one face, as [`FontSource::glyph_advance`] and
/// [`FontSource::pair_adjust`] are asked about it.
#[derive(Clone, Debug, PartialEq)]
struct GlyphFace {
    spec: String,
    weight: u16,
    italic: bool,
}

/// Where the ink of a text run sits relative to the `y` a script hands
/// `draw_text` — the half of measurement that has been missing, and the reason
/// every vertically centred label in every Petal UI lands a pixel or two high.
///
/// Every field is a **fraction of the font size**, so one record serves every
/// size, and every field is measured from the run's own `y` or from its
/// baseline — never from an em box the host may not use:
///
/// ```text
///   y ──────────────────────────── the point draw_text was given
///     │  ▲ baseline
///     │  │            ┌───┐   ▲ cap_height
///     │  │      ┌──┐  │   │   │        ▲ x_height
///     │  ▼      │  │  │   │   │        │
///   baseline ───┴──┴──┴───┴───▼────────▼
///     │  ▲ descent      │
///     │  ▼              g
///   ───────────────────────────── y + line_height (the next line's y)
/// ```
///
/// `baseline` is the one a host must get right: it is the *rendered* distance
/// from `y` down to the baseline, whatever the host's own convention is (SDL
/// blits a surface whose top is the ascent line; a canvas with
/// `textBaseline = "top"` uses its font bounding box; Garden lays a run out in
/// a line box with leading above it). A script never has to know which — it
/// asks for `baseline` and gets the truth about this host.
///
/// `cap_height` is what UI centring actually wants: a label like "Save" has no
/// descender, so centring its *line box* leaves it looking high. Centring the
/// cap height is what a designer means by "centred in the button".
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VerticalMetrics {
    /// `y` → baseline, as this host renders a run. ÷ font size.
    pub baseline: f64,
    /// Baseline → the bottom of the line box (positive, going down). ÷ size.
    pub descent: f64,
    /// One line's `y` → the next line's `y` for comfortable setting,
    /// including any line gap the face asks for. ÷ size.
    pub line_height: f64,
    /// Baseline → the top of a flat capital ("H"). ÷ size.
    pub cap_height: f64,
    /// Baseline → the top of a lowercase "x". ÷ size.
    pub x_height: f64,
}

impl Default for VerticalMetrics {
    /// A typical UI sans at its usual proportions. These are the numbers a
    /// script measures on a host that has published nothing — close enough
    /// that centring with them beats the "the run is `size` px tall"
    /// assumption they replace, and wrong enough that a host should publish
    /// its own.
    fn default() -> Self {
        VerticalMetrics {
            baseline: 0.8,
            descent: 0.2,
            line_height: 1.2,
            cap_height: 0.7,
            x_height: 0.52,
        }
    }
}

impl VerticalMetrics {
    /// The metrics of a face described the way a font file describes itself:
    /// ascent and descent above and below the baseline, plus the line gap
    /// between one line's descent and the next line's ascent. Cap and x
    /// heights are estimated from the ascent when the host cannot measure
    /// them; a host that can should set them.
    pub fn from_ascent_descent(ascent: f64, descent: f64, line_gap: f64) -> Self {
        VerticalMetrics {
            baseline: ascent,
            descent,
            line_height: ascent + descent + line_gap,
            cap_height: ascent * 0.92,
            x_height: ascent * 0.68,
        }
    }

    /// The same with a measured cap and x height — what a host that can ask
    /// its rasterizer for the extents of "H" and "x" should publish.
    pub fn with_heights(self, cap_height: f64, x_height: f64) -> Self {
        VerticalMetrics {
            cap_height,
            x_height,
            ..self
        }
    }
}

impl Default for FontMetrics {
    /// A typical monospace face: every glyph advances 0.6× the size.
    fn default() -> Self {
        FontMetrics {
            advance: DEFAULT_TEXT_ADVANCE,
            advances: Vec::new(),
            vertical: VerticalMetrics::default(),
            face: None,
            pairs: None,
        }
    }
}

impl FontMetrics {
    /// A proportional font described by a codepoint-indexed advance table,
    /// with `advance` covering codepoints past the table's end.
    pub fn proportional(advances: Vec<f64>, advance: f64) -> Self {
        FontMetrics {
            advance,
            advances,
            vertical: VerticalMetrics::default(),
            face: None,
            pairs: None,
        }
    }

    /// A monospace font: one advance ratio for every glyph.
    pub fn monospace(advance: f64) -> Self {
        FontMetrics {
            advance,
            advances: Vec::new(),
            vertical: VerticalMetrics::default(),
            face: None,
            pairs: None,
        }
    }

    /// The same metrics with this face's real vertical proportions attached.
    /// Every constructor here starts from [`VerticalMetrics::default`], so a
    /// host that measures its face calls this and a host that cannot is
    /// unchanged.
    pub fn with_vertical(self, vertical: VerticalMetrics) -> Self {
        FontMetrics { vertical, ..self }
    }

    /// One glyph's advance ÷ size: from the table when it covers `c`; for a
    /// non-ASCII glyph off it, the host's shaped width (the fallback face that
    /// will actually draw `⌘` or `—`); otherwise the uniform `advance`.
    fn ratio_of(&self, c: char) -> f64 {
        if let Some(ratio) = self.advances.get(c as usize) {
            return *ratio;
        }
        if !c.is_ascii() {
            if let Some(face) = &self.face {
                if let Some(ratio) = provider_glyph_advance(face, c) {
                    return ratio;
                }
            }
        }
        self.advance
    }
}

/// Bind measurement data for a *named* font, so a script can measure text in a
/// face other than the host's default: `text_width(s, size, "mono")`. Hosts
/// register one entry per face they can render, under the role names scripts
/// select by (`ui`, `mono`, `serif`) and/or concrete family names. The
/// unnamed default font stays with [`bind_text_metrics`] /
/// [`bind_text_advance_table`]; a name the host never bound falls back to it,
/// so a script asking for a face this host lacks degrades instead of breaking.
pub fn bind_font_metrics(env: &mut Env, font: &str, metrics: &FontMetrics) {
    let advances: Vec<Value> = metrics.advances.iter().map(|r| Value::Float(*r)).collect();
    let advances_id = env.heap_mut().alloc_list(advances);
    let mut entry = petal::heap::RecordMap::default();
    entry.insert("advance".to_string(), Value::Float(metrics.advance));
    entry.insert("advances".to_string(), Value::List(advances_id));
    for (key, value) in vertical_fields(&metrics.vertical) {
        entry.insert(key.to_string(), Value::Float(value));
    }
    let entry_id = env.heap_mut().alloc_map(entry);

    let sym = env.intern_symbol(SYM_TEXT_FONTS);
    let mut fonts = match env.binding(sym) {
        Some(Value::Map(id)) => env.heap().get_map(id).clone(),
        _ => petal::heap::RecordMap::default(),
    };
    fonts.insert(font.to_string(), Value::Map(entry_id));
    let fonts_id = env.heap_mut().alloc_map(fonts);
    env.set_binding(sym, Value::Map(fonts_id));
}

/// Bind measurement data for one *variant* of a face — the bold, the italic,
/// the bold-italic — so a style's `weight`/`italic` measures the metrics that
/// will actually be rasterized (bold is wider than regular in most faces).
/// Sugar over [`bind_font_metrics`] with the canonical variant key.
///
/// A host binds only the variants it really has. Measurement then degrades the
/// way rendering does: a style asking for bold on a host with one weight
/// measures — and draws — the regular face, rather than erroring or silently
/// using another family's bold. See [`font_variant_key`] for the match order.
pub fn bind_font_variant_metrics(
    env: &mut Env,
    font: &str,
    weight: u16,
    italic: bool,
    metrics: &FontMetrics,
) {
    bind_font_metrics(env, &font_variant_key(font, weight, italic), metrics);
}

/// The key one face variant is registered under: `"ui"`, `"ui@700"`, `"ui@i"`,
/// `"ui@700i"`. Regular upright is the bare name, so a host that binds one
/// face per family writes exactly what it wrote before typography existed.
///
/// Lookup walks a family's variants most-specific first — `ui@700i`, `ui@700`,
/// `ui@i`, `ui` — before moving to the next family in a fallback list, which
/// is CSS's family-then-variant order.
pub fn font_variant_key(font: &str, weight: u16, italic: bool) -> String {
    match (weight == REGULAR_WEIGHT, italic) {
        (true, false) => font.to_string(),
        (true, true) => format!("{font}@i"),
        (false, false) => format!("{font}@{weight}"),
        (false, true) => format!("{font}@{weight}i"),
    }
}

/// Name the role the host's default font *is*, so a style with no `font` can
/// still resolve that face's variants. A host whose default font is its `ui`
/// role calls `bind_default_font_name(env, "ui")`; then
/// `text_width(s, {weight: 700})` — no face named — measures `ui@700` if the
/// host bound one, instead of quietly measuring regular.
///
/// Drawing already behaves this way (a font-less bold command renders in the
/// default face, bold), so without this the two sides disagree exactly where
/// it is least visible: a bold label with no explicit face.
/// Bind the *vertical* metrics of the host's default face, so a script can
/// place a run rather than guessing that its ink is `size` px tall starting at
/// `y`. The counterpart to [`bind_text_metrics`] on the other axis, and read
/// by the `text_metrics` native.
///
/// A host that never calls this publishes nothing and scripts measure
/// [`VerticalMetrics::default`] — typical UI-sans proportions, which are much
/// closer than the assumption they replace but are still a guess about someone
/// else's font. Any host that can ask its rasterizer where the baseline lands
/// should call this.
pub fn bind_text_vertical_metrics(env: &mut Env, vertical: &VerticalMetrics) {
    let mut fields = petal::heap::RecordMap::default();
    for (key, value) in vertical_fields(vertical) {
        fields.insert(key.to_string(), Value::Float(value));
    }
    let id = env.heap_mut().alloc_map(fields);
    let sym = env.intern_symbol(SYM_TEXT_VERTICAL);
    env.set_binding(sym, Value::Map(id));
}

/// One vertical record as name/value pairs — the single spelling of these
/// field names, shared by the default-face binding and the per-face registry
/// so the two can never drift apart.
fn vertical_fields(v: &VerticalMetrics) -> [(&'static str, f64); 5] {
    [
        ("baseline", v.baseline),
        ("descent", v.descent),
        ("line_height", v.line_height),
        ("cap_height", v.cap_height),
        ("x_height", v.x_height),
    ]
}

/// Read a vertical record back out of a script-side map, filling any field the
/// host left out from `fallback`. A host that publishes only a baseline gets
/// sensible proportions around it rather than zeros.
fn vertical_from_map(
    map: &petal::heap::RecordMap,
    fallback: VerticalMetrics,
) -> VerticalMetrics {
    let get = |key: &str, default: f64| map.get(key).map_or(default, |v| num_or(v, default));
    VerticalMetrics {
        baseline: get("baseline", fallback.baseline),
        descent: get("descent", fallback.descent),
        line_height: get("line_height", fallback.line_height),
        cap_height: get("cap_height", fallback.cap_height),
        x_height: get("x_height", fallback.x_height),
    }
}

pub fn bind_default_font_name(env: &mut Env, font: &str) {
    let sym = env.intern_symbol(SYM_TEXT_DEFAULT_FONT);
    let id = env.heap_mut().alloc_string(font.to_string());
    env.set_binding(sym, Value::String(id));
}

/// The keys to try, in order, for one family at a given weight/style: the
/// asked-for variant, then the fallbacks that drop first the slant, then the
/// weight. A weight of [`BOLD_FROM`] or more drops to bold before it drops to
/// regular: hosts draw it in their bold cut and publish metrics for that cut
/// alone, so stopping at regular would measure a narrower face than the one
/// drawn. Variants that collapse onto one already listed (regular weight,
/// upright, or both) are dropped, so the list is 1–6 distinct keys.
fn font_variant_candidates(font: &str, weight: u16, italic: bool) -> Vec<String> {
    let bold = if weight >= BOLD_FROM {
        BOLD_WEIGHT
    } else {
        weight
    };
    let mut keys: Vec<String> = Vec::new();
    for w in [weight, bold, REGULAR_WEIGHT] {
        for i in [italic, false] {
            let key = font_variant_key(font, w, i);
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    keys
}

/// Read a numeric `Value` as f64, or `default` if it isn't a number.
fn num_or(v: &Value, default: f64) -> f64 {
    match v {
        Value::Float(f) => *f,
        Value::Int(n) => *n as f64,
        _ => default,
    }
}

/// Decode a list `Value` of advance ratios into a table.
fn advance_list(state: &mut PetalCxt, v: &Value, uniform: f64) -> Option<Vec<f64>> {
    match v {
        Value::List(id) => Some(
            state
                .heap()
                .get_list(*id)
                .iter()
                .map(|r| num_or(r, uniform))
                .collect(),
        ),
        _ => None,
    }
}

/// The host's default-font metrics — the [`bind_text_metrics`] /
/// [`bind_text_advance_table`] bindings every host has always used.
fn default_font_metrics(state: &mut PetalCxt) -> FontMetrics {
    let uniform = num_or(&state.binding_named(SYM_TEXT_ADVANCE), DEFAULT_TEXT_ADVANCE);
    let table = state.binding_named(SYM_TEXT_ADVANCES);
    let advances = advance_list(state, &table, uniform);
    let vertical = match state.binding_named(SYM_TEXT_VERTICAL) {
        Value::Map(id) => {
            let map = state.heap().get_map(id).clone();
            vertical_from_map(&map, VerticalMetrics::default())
        }
        _ => VerticalMetrics::default(),
    };
    FontMetrics {
        advance: uniform,
        advances: advances.unwrap_or_default(),
        vertical,
        face: None,
        pairs: None,
    }
}

/// The default face's vertical metrics, or the built-in proportions when the
/// host published none.
fn default_vertical(state: &mut PetalCxt) -> VerticalMetrics {
    match state.binding_named(SYM_TEXT_VERTICAL) {
        Value::Map(id) => {
            let map = state.heap().get_map(id).clone();
            vertical_from_map(&map, VerticalMetrics::default())
        }
        _ => VerticalMetrics::default(),
    }
}

/// Resolve a font spec — a name or a CSS-style fallback list (`"Inter, ui"`) —
/// against the [`bind_font_metrics`] registry. The first name the host bound
/// wins; if none did, the caller falls back to the default font.
fn named_font_metrics(
    state: &mut PetalCxt,
    spec: &str,
    weight: u16,
    italic: bool,
) -> Option<FontMetrics> {
    let fonts = match state.binding_named(SYM_TEXT_FONTS) {
        Value::Map(id) => state.heap().get_map(id).clone(),
        _ => return None,
    };
    for name in spec.split(',') {
        // Family first, then variant within it: a host that has this family's
        // bold measures the bold; one that only has its regular measures that
        // rather than jumping to the next family.
        for key in font_variant_candidates(name.trim(), weight, italic) {
            let Some(Value::Map(entry_id)) = fonts.get(&key) else {
                continue;
            };
            let entry = state.heap().get_map(*entry_id).clone();
            let advance = entry
                .get("advance")
                .map_or(DEFAULT_TEXT_ADVANCE, |v| num_or(v, DEFAULT_TEXT_ADVANCE));
            let advances = entry
                .get("advances")
                .cloned()
                .and_then(|v| advance_list(state, &v, advance));
            // A face registered before vertical metrics existed carries none,
            // so its entry falls back field by field to the default face's —
            // the same direction every other lookup here degrades in.
            let vertical = vertical_from_map(&entry, default_vertical(state));
            return Some(FontMetrics {
                advance,
                advances: advances.unwrap_or_default(),
                vertical,
                face: None,
                pairs: None,
            });
        }
    }
    None
}

/// What a host can tell a script about the faces it can draw.
///
/// The [`bind_font_metrics`] registry answers for the handful of faces a host
/// publishes up front — its roles, its embedded faces. That is the wrong shape
/// for "any font installed on this machine": there can be hundreds, measuring
/// one means shaping every glyph in it, and a script typically wants two. So a
/// host that can reach a real font database attaches a `FontSource` instead
/// and is asked, lazily, only about the faces a script actually names.
///
/// The pre-existing registry still wins when it has an answer, so a host can
/// keep publishing its default roles eagerly and let the source cover the rest.
/// A host with no source at all is unchanged: `font(name)` hands back the name
/// it was given, and measuring it falls through to the default font.
pub trait FontSource {
    /// The canonical family name for `name` — the spelling this host will
    /// shape with — or `None` if it cannot draw that family. `name` may be a
    /// CSS-style fallback list (`"Helvetica, ui"`).
    ///
    /// Returning the *canonical* name is what keeps measuring and drawing in
    /// step: it is the name that goes into the style record, so the same
    /// string reaches [`metrics`](Self::metrics) here and the rasterizer
    /// later.
    fn resolve(&mut self, name: &str) -> Option<String>;

    /// ASCII advance ratios for one cut of a resolved family. `None` when the
    /// host cannot measure it, which degrades to the default font's metrics.
    fn metrics(&mut self, family: &str, weight: u16, italic: bool) -> Option<FontMetrics>;

    /// Every family a script could name here, for a font picker or a
    /// diagnostic. May be empty.
    fn families(&mut self) -> Vec<String>;

    /// One non-ASCII glyph's advance ÷ font size in `face` (a role name, a
    /// family, or a fallback list, as a style names it), measured the way the
    /// host will draw it — fallback faces included. The [`metrics`](Self::metrics)
    /// tables cover ASCII only, so without this `text_width("⌘")` guesses the
    /// uniform advance while the renderer draws the real glyph. `None` keeps
    /// the guess.
    fn glyph_advance(&mut self, _face: &str, _weight: u16, _italic: bool, _ch: char) -> Option<f64> {
        None
    }

    /// What drawing `b` straight after `a` adds to the sum of their advances,
    /// ÷ font size: kerning, or a ligature's difference. Negative for "To".
    /// `None`: this host draws letters at their own advances. Each pair is
    /// asked for once per face and cut. A style with letter-spacing is measured
    /// without pairs, so a host draws such a run letter by letter.
    fn pair_adjust(
        &mut self,
        _face: &str,
        _weight: u16,
        _italic: bool,
        _a: char,
        _b: char,
    ) -> Option<f64> {
        None
    }
}

/// A host's attached [`FontSource`], owned between frames and swapped into the
/// thread-local channel for the duration of `env.run` — the same shape as
/// [`crate::host_data::swap_data_provider`], and for the same reason: natives
/// are plain fn pointers with no place to hang host state.
pub type FontProvider = Box<dyn FontSource>;

thread_local! {
    static FONT_PROVIDER: RefCell<Option<FontProvider>> = const { RefCell::new(None) };
    /// Measurements already taken from the provider this process, keyed by
    /// `(family, weight, italic)`. Measuring a face is expensive and its
    /// answer cannot change while the process runs, so it is remembered
    /// across frames — a `text_width` in a 60fps draw loop must not re-measure
    /// a font every frame. `None` records "asked, and the host had no answer",
    /// so a miss is not re-asked either.
    static FONT_METRICS_CACHE: RefCell<HashMap<(String, u16, bool), Option<FontMetrics>>> =
        RefCell::new(HashMap::new());
    /// Names already resolved through the provider, for the same reason.
    static FONT_NAME_CACHE: RefCell<HashMap<String, Option<String>>> =
        RefCell::new(HashMap::new());
    /// Single-glyph advances from the provider, for the same reason: a label
    /// with a `⌘` in it is measured every frame.
    static GLYPH_ADVANCE_CACHE: RefCell<HashMap<(String, u16, bool, char), Option<f64>>> =
        RefCell::new(HashMap::new());
    /// What [`resolve_metrics`] last decoded for a style's face, by a hash of
    /// the entry's own key fields (which a hit checks, so a collision is a
    /// miss).
    static RESOLVED_METRICS: RefCell<HashMap<u64, ResolvedMetrics>> =
        RefCell::new(HashMap::new());
}

/// The bindings a style's metrics are decoded from. Their revisions, in this
/// order, are the stamp a [`ResolvedMetrics`] is valid under.
const METRIC_BINDINGS: [&str; 5] = [
    SYM_TEXT_FONTS,
    SYM_TEXT_ADVANCE,
    SYM_TEXT_ADVANCES,
    SYM_TEXT_VERTICAL,
    SYM_TEXT_DEFAULT_FONT,
];

/// Faces kept by [`resolve_metrics`] before it starts over.
const RESOLVED_METRICS_CAP: usize = 256;

/// One face's decoded metrics and what they were decoded for: the binding
/// revisions (process-wide serials, so two `Env`s on one thread never share a
/// stamp unless neither has bound anything) and the style's face fields.
struct ResolvedMetrics {
    stamp: [u64; 5],
    font: Option<String>,
    weight: u16,
    italic: bool,
    metrics: Rc<FontMetrics>,
}

/// Install `provider` as the font source the `font` / `fonts` / `text_width`
/// natives consult, returning whatever was there. Hosts swap theirs in around
/// `env.run` and take it back afterwards, so a panic in the script cannot
/// strand it.
pub fn swap_font_provider(provider: Option<FontProvider>) -> Option<FontProvider> {
    FONT_PROVIDER.with(|slot| std::mem::replace(&mut *slot.borrow_mut(), provider))
}

/// Run `f` with the provider borrowed out of the channel, or return `None` if
/// no host attached one. The provider is moved out for the call and put back
/// afterwards, so a provider that itself calls back into Petal cannot alias it.
fn with_font_provider<T>(f: impl FnOnce(&mut dyn FontSource) -> T) -> Option<T> {
    let mut provider = swap_font_provider(None)?;
    let out = f(provider.as_mut());
    swap_font_provider(Some(provider));
    Some(out)
}

/// The canonical family name for `spec`, via the host's font source. `None`
/// when there is no source, or the source cannot draw any name in `spec`.
fn resolve_font_name(spec: &str) -> Option<String> {
    if let Some(hit) = FONT_NAME_CACHE.with(|c| c.borrow().get(spec).cloned()) {
        return hit;
    }
    let resolved = with_font_provider(|p| p.resolve(spec)).flatten();
    FONT_NAME_CACHE.with(|c| {
        c.borrow_mut().insert(spec.to_string(), resolved.clone());
    });
    resolved
}

/// Metrics for one cut of `family` from the host's font source, memoized.
fn provider_font_metrics(family: &str, weight: u16, italic: bool) -> Option<FontMetrics> {
    let key = (family.to_string(), weight, italic);
    if let Some(hit) = FONT_METRICS_CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return hit;
    }
    let metrics = with_font_provider(|p| p.metrics(family, weight, italic)).flatten();
    FONT_METRICS_CACHE.with(|c| {
        c.borrow_mut().insert(key, metrics.clone());
    });
    metrics
}

/// One glyph's advance ratio in `face` from the host's font source, memoized.
fn provider_glyph_advance(face: &GlyphFace, ch: char) -> Option<f64> {
    let key = (face.spec.clone(), face.weight, face.italic, ch);
    if let Some(hit) = GLYPH_ADVANCE_CACHE.with(|c| c.borrow().get(&key).copied()) {
        return hit;
    }
    let ratio = with_font_provider(|p| p.glyph_advance(&face.spec, face.weight, face.italic, ch))
        .flatten();
    GLYPH_ADVANCE_CACHE.with(|c| {
        c.borrow_mut().insert(key, ratio);
    });
    ratio
}

/// Forget everything learned from a font source. Only useful in tests, where
/// one process attaches several different sources and must not see an earlier
/// one's answers.
pub fn clear_font_cache() {
    FONT_NAME_CACHE.with(|c| c.borrow_mut().clear());
    FONT_METRICS_CACHE.with(|c| c.borrow_mut().clear());
    GLYPH_ADVANCE_CACHE.with(|c| c.borrow_mut().clear());
    RESOLVED_METRICS.with(|c| c.borrow_mut().clear());
}

/// `font(name) -> style`: a **font object** — the style record `draw_text`,
/// `draw_text_center`, `text_width` and the widget `style` arguments all take,
/// carrying nothing but the face.
///
/// Naming a face by object rather than by string is what lets a size, a
/// weight, a slant or a letter-spacing travel with it: the prelude's
/// `font_size` / `font_bold` / `font_italic` / `font_spacing` / `font_color`
/// return the same record with one more field set, so one value describes the
/// whole appearance of a run and measuring it cannot drift from drawing it.
///
/// The recorded name is the host's *canonical* spelling when it recognizes the
/// family, so `font("helvetica")` and `font("Helvetica")` produce the same
/// object and the rasterizer gets a name it can match. A face this host cannot
/// draw keeps the name as written and measures with the default font — the
/// same direction rendering degrades in.
pub(crate) fn native_font(state: &mut PetalCxt) -> NativeResult {
    let name = state.get_string(1)?;
    let resolved = resolve_font_name(&name).unwrap_or(name);
    let id = state.heap_mut().alloc_string(resolved);
    let mut fields = petal::heap::RecordMap::default();
    fields.insert("font".to_string(), Value::String(id));
    let map = state.heap_mut().alloc_map(fields);
    state.push_value(Value::Map(map));
    Ok(1)
}

/// `fonts() -> [string]`: the family names this host can draw, for a font
/// picker. Empty when the host has attached no [`FontSource`] — a script
/// should treat that as "this host offers only its own faces", not as an
/// error.
pub(crate) fn native_fonts(state: &mut PetalCxt) -> NativeResult {
    // The list comes from the host's font source, not the binding table.
    state.note_host_read();
    let names = with_font_provider(|p| p.families()).unwrap_or_default();
    let items: Vec<Value> = names
        .into_iter()
        .map(|n| Value::String(state.heap_mut().alloc_string(n)))
        .collect();
    state.push_list(items);
    Ok(1)
}

/// [`named_font_metrics`] against the host's [`FontSource`] instead of the
/// published registry: the first name in the fallback list the host can both
/// resolve and measure wins.
fn source_font_metrics(spec: &str, weight: u16, italic: bool) -> Option<FontMetrics> {
    for name in spec.split(',') {
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        let Some(family) = resolve_font_name(name) else {
            continue;
        };
        if let Some(metrics) = provider_font_metrics(&family, weight, italic) {
            return Some(metrics);
        }
    }
    None
}

/// One text style, as a script writes it: a record of any subset of
/// `{size, color, font, weight, italic, spacing}`. Missing fields take the
/// defaults that describe every pre-typography `draw_text` — the host's own
/// font, upright, regular weight, no letter-spacing — so a partial style is a
/// diff against "plain text", not a half-specified command.
#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    pub size: i64,
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
    pub font: Option<String>,
    pub weight: u16,
    pub italic: bool,
    pub spacing: f64,
}

impl Default for TextStyle {
    fn default() -> Self {
        TextStyle {
            size: DEFAULT_TEXT_SIZE,
            r: 255,
            g: 255,
            b: 255,
            a: 255,
            font: None,
            weight: REGULAR_WEIGHT,
            italic: false,
            spacing: 0.0,
        }
    }
}

impl TextStyle {
    /// Decode a style record from a script value. `color` is a `{r, g, b, [a]}`
    /// record — the same shape the prelude's record draw overloads take — so a
    /// theme color drops straight into a style.
    pub(crate) fn from_value(state: &mut PetalCxt, v: &Value) -> Result<TextStyle, String> {
        let Value::Map(id) = v else {
            return Err(format!(
                "text style must be a record, got {}",
                v.type_name()
            ));
        };
        let heap = state.heap();
        let fields = heap.get_map(*id);
        let mut style = TextStyle::default();
        if let Some(size) = fields.get("size").and_then(num_as_i64) {
            style.size = size;
        }
        if let Some(Value::Map(color_id)) = fields.get("color") {
            let color = heap.get_map(*color_id);
            let channel = |name: &str, default: u8| {
                color
                    .get(name)
                    .and_then(num_as_i64)
                    .map_or(default, |n| n as u8)
            };
            style.r = channel("r", 255);
            style.g = channel("g", 255);
            style.b = channel("b", 255);
            style.a = channel("a", 255);
        }
        if let Some(Value::String(font_id)) = fields.get("font") {
            style.font = Some(heap.get_string(*font_id).to_string());
        }
        if let Some(weight) = fields.get("weight").and_then(num_as_i64) {
            style.weight = weight as u16;
        }
        style.italic = matches!(fields.get("italic"), Some(Value::Bool(true)));
        // `tracking` is the typographer's name for the same thing; `spacing`
        // wins when a style carries both.
        if let Some(spacing) = fields
            .get("spacing")
            .or_else(|| fields.get("tracking"))
            .and_then(num_as_f64)
        {
            style.spacing = spacing;
        }
        Ok(style)
    }

    /// The emitted arg list for a `text` command in this style. The
    /// typography args are appended only when they differ from plain text, so
    /// an unstyled draw emits the byte-identical 8-arg command it always has.
    pub(crate) fn emit_args(
        &self,
        state: &mut PetalCxt,
        text: String,
        x: i64,
        y: i64,
    ) -> Vec<Value> {
        let mut args = vec![
            Value::String(state.heap_mut().alloc_string(text)),
            Value::Int(x),
            Value::Int(y),
            Value::Int(self.size),
            Value::Int(self.r as i64),
            Value::Int(self.g as i64),
            Value::Int(self.b as i64),
            Value::Int(self.a as i64),
        ];
        if self.font.is_none()
            && self.weight == REGULAR_WEIGHT
            && !self.italic
            && self.spacing == 0.0
        {
            return args;
        }
        args.push(match &self.font {
            Some(font) => {
                let id = state.heap_mut().alloc_string(font.clone());
                Value::String(id)
            }
            None => Value::Nil,
        });
        args.push(Value::Int(self.weight as i64));
        args.push(Value::Bool(self.italic));
        args.push(Value::Float(self.spacing));
        args
    }
}

/// `text_width(s, size, [font]) -> int`: width in logical px of `s` at font
/// `size`. If the host bound a per-glyph advance table
/// ([`bind_text_advance_table`]), the width is the sum of each glyph's advance
/// × `size` — correct for proportional fonts. Otherwise it falls back to the
/// monospace model `chars × size × ratio`, with the ratio from
/// [`bind_text_metrics`] (default 0.6).
///
/// The optional `font` selects a face registered with [`bind_font_metrics`],
/// by role name or CSS-style fallback list (`"Inter, ui"`). A face this host
/// doesn't offer measures with the default font.
///
/// `text_width(s, style)` measures a [`TextStyle`] record instead — the same
/// record `draw_text` takes, so what you measure is what you draw: the style's
/// face *and* weight/italic variant, plus its letter-spacing.
pub(crate) fn native_text_width(state: &mut PetalCxt) -> NativeResult {
    let text = state.get_string(1)?;
    let (style, metrics) = style_and_metrics(state, 2)?;
    state.push_int(run_width(&metrics, &style, &text).round() as i64);
    Ok(1)
}

/// `text_advance(s, style) -> float`: the same measurement as `text_width`,
/// unrounded. `text_width` rounds to a whole pixel because layouts built on it
/// rely on an integer; column math over a monospace face wants the true
/// advance instead — `text_width("m", {size: 13})` is 8 where the advance is
/// 7.8, which drifts a whole character by column 30.
pub(crate) fn native_text_advance(state: &mut PetalCxt) -> NativeResult {
    let text = state.get_string(1)?;
    let (style, metrics) = style_and_metrics(state, 2)?;
    state.push_float(run_width(&metrics, &style, &text));
    Ok(1)
}

/// The style argument at `index` (a style record, or a bare size optionally
/// followed by a face name at `index + 1`) together with the metrics it
/// resolves to. Every text native takes its style this way, so one call
/// measures, wraps and places against the same face.
fn style_and_metrics(
    state: &mut PetalCxt,
    index: usize,
) -> Result<(TextStyle, Rc<FontMetrics>), String> {
    let style = match state.get_value(index)? {
        Value::Map(_) => TextStyle::from_value(state, &state.get_value(index)?)?,
        // A bare size, optionally followed by a face name. The face is
        // recognized by *being a string* rather than by position, because the
        // natives that take a width or an alignment after the style would
        // otherwise read one of those as a font name.
        _ => TextStyle {
            size: state.get_int(index)?,
            font: match state.arg_count() > index
                && matches!(state.get_value(index + 1)?, Value::String(_))
            {
                true => Some(state.get_string(index + 1)?),
                false => None,
            },
            ..TextStyle::default()
        },
    };
    let metrics = resolve_metrics(state, &style);
    Ok((style, metrics))
}

/// The metrics `style` will actually be drawn with on this host.
///
/// A style with no face still has a weight and a slant, and the host draws
/// those in its default face — so resolve that face's variants by the name the
/// host published (see [`bind_default_font_name`]) rather than measuring
/// regular metrics for bold text.
///
/// Registry first (what the host published up front), then its font source
/// (measured on demand), then the default font. A host that publishes a face
/// eagerly and also attaches a source gets the eager answer, so the two can
/// never disagree about the same name.
fn resolve_metrics(state: &mut PetalCxt, style: &TextStyle) -> Rc<FontMetrics> {
    // Everything below is decoded from these five bindings (and the font
    // source, whose answers never change): the registry record, a face's
    // advance table one boxed number at a time. A label is measured on every
    // frame and the bindings move when a host loads a font, so the decoded
    // metrics are kept until one of them is set again.
    let stamp = METRIC_BINDINGS.map(|name| state.binding_revision_named(name));
    let slot = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (stamp, &style.font, style.weight, style.italic).hash(&mut h);
        h.finish()
    };
    let hit = RESOLVED_METRICS.with(|c| {
        c.borrow().get(&slot).and_then(|r| {
            (r.stamp == stamp
                && r.font == style.font
                && r.weight == style.weight
                && r.italic == style.italic)
                .then(|| r.metrics.clone())
        })
    });
    if let Some(metrics) = hit {
        return metrics;
    }
    let metrics = Rc::new(decode_metrics(state, style));
    RESOLVED_METRICS.with(|c| {
        let mut cache = c.borrow_mut();
        // Entries under a stamp no context holds any more are never asked
        // for again; a host that reloads fonts all day must not keep them.
        if cache.len() >= RESOLVED_METRICS_CAP {
            cache.clear();
        }
        cache.insert(slot, ResolvedMetrics {
            stamp,
            font: style.font.clone(),
            weight: style.weight,
            italic: style.italic,
            metrics: metrics.clone(),
        });
    });
    metrics
}

/// [`resolve_metrics`] from the bindings themselves, with nothing remembered.
fn decode_metrics(state: &mut PetalCxt, style: &TextStyle) -> FontMetrics {
    let default_name = match state.binding_named(SYM_TEXT_DEFAULT_FONT) {
        Value::String(id) => Some(state.heap().get_string(id).to_string()),
        _ => None,
    };
    let mut look_up = |spec: &str| {
        // Name by name, as a run is drawn: in `"Georgia, ui"` an installed
        // Georgia comes before `ui`, though only `ui` is in the registry.
        spec.split(',').find_map(|name| {
            named_font_metrics(state, name, style.weight, style.italic)
                .or_else(|| source_font_metrics(name, style.weight, style.italic))
        })
    };
    let mut found = None;
    if let Some(spec) = &style.font {
        found = look_up(spec).map(|metrics| (metrics, Some(spec.clone())));
    }
    // No font named, or none this host has: the default face, by the name the
    // host published for it when the style wants its bold or italic.
    if found.is_none() && (style.weight != REGULAR_WEIGHT || style.italic) {
        if let Some(name) = &default_name {
            found = look_up(name).map(|metrics| (metrics, default_name.clone()));
        }
    }
    let (mut metrics, face) = match found {
        Some(found) => found,
        None => (default_font_metrics(state), default_name),
    };
    metrics.face = face.map(|spec| GlyphFace {
        spec,
        weight: style.weight,
        italic: style.italic,
    });
    let has_source = FONT_PROVIDER.with(|slot| slot.borrow().is_some());
    metrics.pairs = (has_source && metrics.face.is_some()).then(|| Rc::new(PairTable::new()));
    metrics
}

/// The advance width of one run: the summed glyph advances and kerned pairs,
/// plus the style's letter-spacing after every glyph, exactly as the run will
/// be drawn.
fn run_width(metrics: &FontMetrics, style: &TextStyle, text: &str) -> f64 {
    // The spacing is added once at the end; without any, this is the sum of
    // [`step`]s that wrapping and the caret take, to the last bit.
    let size = style.size as f64;
    let mut width = 0.0;
    let mut prev = None;
    for c in text.chars() {
        let pair = prev.map_or(0.0, |a| pair_width(metrics, style, a, c));
        width += metrics.ratio_of(c) * size + pair;
        prev = Some(c);
    }
    width + style.spacing * text.chars().count() as f64
}

/// What `text_width` answers where the host has bound no font, as under
/// `petal run --host ui-headless`: for a tool that reads such a host's draw
/// commands and has no [`PetalCxt`] to ask.
pub fn headless_text_width(text: &str, size: i64, spacing: f64) -> i64 {
    let style = TextStyle { size, spacing, ..TextStyle::default() };
    run_width(&FontMetrics::monospace(DEFAULT_TEXT_ADVANCE), &style, text).round() as i64
}

/// `text_metrics(style) -> {size, baseline, descent, line_height, cap_height,
/// x_height}`: where the ink of a run in this style lands relative to the `y`
/// `draw_text` is given, in **pixels** at that style's size.
///
/// This is the measurement that makes vertical placement possible at all.
/// `text_width` has always answered "how wide", and every script has had to
/// guess the other axis — almost always as "the run is `size` px tall,
/// starting at `y`", which is wrong on every host: the run starts at its
/// ascent line, is taller than `size`, and its ink sits high inside that box.
/// A label centred on that guess lands a pixel or two high at 14 px and
/// visibly high at 32.
///
/// Centre a UI label on `cap_height` (a label with no descender looks high
/// when its *line box* is centred), set body text on `line_height`, and
/// convert between a baseline and a `draw_text` `y` with `baseline`. See
/// [`VerticalMetrics`] for the diagram.
///
/// `style` is the same argument `text_width` takes: a style record, or a bare
/// size with an optional face name.
pub(crate) fn native_text_metrics(state: &mut PetalCxt) -> NativeResult {
    let (style, metrics) = style_and_metrics(state, 1)?;
    let size = style.size as f64;
    let v = metrics.vertical;
    let mut fields = petal::heap::RecordMap::default();
    fields.insert("size".to_string(), Value::Float(size));
    for (key, ratio) in vertical_fields(&v) {
        fields.insert(key.to_string(), Value::Float(ratio * size));
    }
    let id = state.heap_mut().alloc_map(fields);
    state.push_value(Value::Map(id));
    Ok(1)
}

// ── Fitting text into a box ───────────────────────────────────────────────
//
// Wrapping, ellipsizing and caret hit-testing are all the same loop: walk the
// glyphs, accumulate advances, stop at a width. A script *can* write that loop
// — the `ui` prelude's `ellipsize` does, one `text_width` call per character —
// but it pays a native call and a fresh string per step, which is the wrong
// shape for something a UI does on every label of every frame. These natives
// walk the advance table once and return the answer.

/// One glyph's advance in this style, letter-spacing included.
fn char_width(metrics: &FontMetrics, style: &TextStyle, c: char) -> f64 {
    metrics.ratio_of(c) * style.size as f64 + style.spacing
}

/// What `b` straight after `a` adds to their two advances in this style:
/// nothing when letters are spaced, since such a run is drawn one by one.
#[inline]
fn pair_width(metrics: &FontMetrics, style: &TextStyle, a: char, b: char) -> f64 {
    match &metrics.pairs {
        Some(pairs) if style.spacing == 0.0 => {
            pairs.get(metrics.face.as_ref(), a, b) * style.size as f64
        }
        _ => 0.0,
    }
}

/// How far `c` moves the pen: its advance, and its pair with the letter drawn
/// just before it, if there is one.
#[inline]
fn step(metrics: &FontMetrics, style: &TextStyle, prev: Option<char>, c: char) -> f64 {
    let width = char_width(metrics, style, c);
    match prev {
        Some(a) => width + pair_width(metrics, style, a, c),
        None => width,
    }
}

/// Greedy word wrap: the lines `text` breaks into so that none is wider than
/// `max_width`.
///
/// Kerned pairs count inside a word only. A pair with a blank is left out, so
/// a line's width is the sum of its words' and blanks' however it is broken;
/// such a pair pulls together where it does anything, so a line is at most a
/// little narrower than counted.
///
/// Existing newlines are hard breaks and are always honoured, so a wrapped
/// paragraph keeps the shape its author gave it. Within a paragraph the break
/// goes at the last space that fits; the trailing spaces of a broken line are
/// not counted in its width (a line that ends at a space is not "too wide"
/// because of that space), and they are trimmed off the returned line.
///
/// A single word wider than the whole box is broken at a character boundary
/// rather than allowed to overflow — the choice a text field wants, and the
/// only one that terminates.
fn wrap_lines(metrics: &FontMetrics, style: &TextStyle, text: &str, max_width: f64) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for paragraph in text.split('\n') {
        let paragraph = paragraph.strip_suffix('\r').unwrap_or(paragraph);
        // A non-positive box cannot fit anything; wrapping into it would loop
        // forever breaking one character at a time, so the paragraph passes
        // through whole and the caller's clip deals with it.
        if max_width <= 0.0 {
            out.push(paragraph.to_string());
            continue;
        }
        let mut line = Line::new(max_width);
        // A word, and the run of spaces that preceded it. They travel together
        // because a break *at* the spaces discards them: a wrapped line does
        // not begin with the gap that pushed it over.
        let mut word = String::new();
        let mut word_w = 0.0f64;
        let mut gap = String::new();
        let mut gap_w = 0.0f64;
        // The letter before `c` in the same word.
        let mut prev = None;
        for c in paragraph.chars() {
            if c == ' ' || c == '\t' {
                // Only a finished word is placed here. A second blank in a
                // row joins the gap already open (`take` would discard it),
                // so a run of spaces inside a line survives the wrap and each
                // row stays a contiguous run of the source.
                if !word.is_empty() {
                    line.take(&mut word, &mut word_w, &mut gap, &mut gap_w, metrics, style, &mut out);
                }
                gap.push(c);
                gap_w += char_width(metrics, style, c);
                prev = None;
            } else {
                word.push(c);
                word_w += step(metrics, style, prev, c);
                prev = Some(c);
            }
        }
        line.take(&mut word, &mut word_w, &mut gap, &mut gap_w, metrics, style, &mut out);
        out.push(line.finish());
    }
    out
}

/// The line being filled, and the width of it that counts.
///
/// Two widths, because trailing spaces are not "too wide": a line ending at a
/// space is as wide as its last non-space character, and those spaces are
/// trimmed off when the line is emitted. `trimmed` is that prefix.
struct Line {
    text: String,
    max_width: f64,
    /// Byte length and width of `text` up to its last non-space character.
    trimmed_len: usize,
    trimmed_w: f64,
    /// Width of the whole of `text`, trailing spaces included.
    width: f64,
}

impl Line {
    fn new(max_width: f64) -> Line {
        Line {
            text: String::new(),
            max_width,
            trimmed_len: 0,
            trimmed_w: 0.0,
            width: 0.0,
        }
    }

    /// Add `word` (preceded by `gap`) to this line, breaking to a new one first
    /// if it does not fit. Both are left empty.
    #[allow(clippy::too_many_arguments)]
    fn take(
        &mut self,
        word: &mut String,
        word_w: &mut f64,
        gap: &mut String,
        gap_w: &mut f64,
        metrics: &FontMetrics,
        style: &TextStyle,
        out: &mut Vec<String>,
    ) {
        if word.is_empty() {
            gap.clear();
            *gap_w = 0.0;
            return;
        }
        if !self.text.is_empty() && self.trimmed_w + *gap_w + *word_w > self.max_width {
            self.wrap(out);
        } else {
            self.text.push_str(gap);
            self.width += *gap_w;
        }
        if *word_w > self.max_width && self.text.is_empty() {
            // A word wider than the whole box: break it at a character
            // boundary rather than let it overflow. This is also the only
            // branch that makes the wrap terminate on unbroken text.
            let mut acc = 0.0f64;
            let mut prev = None;
            for c in word.chars() {
                let mut cw = step(metrics, style, prev, c);
                if acc + cw > self.max_width && !self.text.is_empty() {
                    out.push(std::mem::take(&mut self.text));
                    acc = 0.0;
                    // The first letter of a line has nothing before it.
                    cw = char_width(metrics, style, c);
                }
                self.text.push(c);
                acc += cw;
                prev = Some(c);
            }
            self.width = acc;
        } else {
            self.text.push_str(word);
            self.width += *word_w;
        }
        self.trimmed_len = self.text.len();
        self.trimmed_w = self.width;
        word.clear();
        *word_w = 0.0;
        gap.clear();
        *gap_w = 0.0;
    }

    /// Emit what is on the line, trailing spaces trimmed, and start a new one.
    fn wrap(&mut self, out: &mut Vec<String>) {
        self.text.truncate(self.trimmed_len);
        out.push(std::mem::take(&mut self.text));
        self.width = 0.0;
        self.trimmed_w = 0.0;
        self.trimmed_len = 0;
    }

    /// The last line, trailing spaces trimmed.
    fn finish(mut self) -> String {
        self.text.truncate(self.trimmed_len);
        self.text
    }
}

/// `text_wrap(s, style, max_width) -> [string]`: the lines `s` breaks into to
/// fit `max_width` px in `style`.
///
/// Existing newlines are always honoured; a word wider than the box is broken
/// rather than allowed to overflow. Always returns at least one line, so a
/// caller can lay the result out without a special case for empty text.
///
/// `style` is the argument `text_width` takes — a style record, or a bare size
/// (a face name may follow it, before `max_width`). Measure and draw with the
/// same one and the wrap is the one you see.
///
/// A style record carrying `offsets: true` asks for `{text, start, end}` rows
/// instead of strings (see [`wrap_rows`]); the prelude's `text_wrap_rows` is
/// the spelling scripts use.
pub(crate) fn native_text_wrap(state: &mut PetalCxt) -> NativeResult {
    let text = state.get_string(1)?;
    let (style, metrics) = style_and_metrics(state, 2)?;
    let max_width = state.get_float(state.arg_count())?;
    if wants_row_offsets(state, 2)? {
        let rows = wrap_rows(&metrics, &style, &text, max_width);
        let items: Vec<Value> = rows
            .into_iter()
            .map(|row| {
                let mut fields = petal::heap::RecordMap::default();
                let text = Value::String(state.heap_mut().alloc_string(row.text));
                fields.insert("text".to_string(), text);
                fields.insert("start".to_string(), Value::Int(row.start as i64));
                fields.insert("end".to_string(), Value::Int(row.end as i64));
                Value::Map(state.heap_mut().alloc_map(fields))
            })
            .collect();
        state.push_list(items);
        return Ok(1);
    }
    let lines = wrap_lines(&metrics, &style, &text, max_width);
    let items: Vec<Value> = lines
        .into_iter()
        .map(|line| Value::String(state.heap_mut().alloc_string(line)))
        .collect();
    state.push_list(items);
    Ok(1)
}

/// Whether the style record at `index` carries `offsets: true`: the request
/// for rows with their character ranges rather than bare strings. It rides on
/// the style record because that is the one argument of `text_wrap` that is
/// already open-ended; scripts reach it through the prelude's
/// `text_wrap_rows(s, style, max_width)` and never spell the key.
fn wants_row_offsets(state: &PetalCxt, index: usize) -> Result<bool, String> {
    Ok(match state.get_value(index)? {
        Value::Map(id) => matches!(state.heap().get_map(id).get("offsets"), Some(Value::Bool(true))),
        _ => false,
    })
}

/// One wrapped row and the half-open **code point** range of the source text
/// it shows: `char_slice(s, start, end) == text`.
///
/// The ranges do not tile the source. What a wrap drops — the spaces a soft
/// break lands on, the newline of a hard one — sits between one row's `end`
/// and the next row's `start`, so a caret offset in such a gap belongs to the
/// end of the earlier row.
#[derive(Debug, PartialEq)]
pub(crate) struct WrapRow {
    pub text: String,
    pub start: usize,
    pub end: usize,
}

/// [`wrap_lines`], with each row's position in `text`.
///
/// The rows are found again in the paragraph they came from instead of being
/// tracked through the wrap: a row is a contiguous run of its paragraph, rows
/// come in order, and the only characters a wrap removes between two of them
/// are spaces and tabs. So the row after a soft break starts at the first
/// non-blank character after the previous row's end, and the first row of a
/// paragraph (which keeps its leading blanks) starts at the paragraph's start.
///
/// Unlike [`wrap_lines`], a paragraph's **last** row keeps its trailing
/// blanks: nothing follows them to break onto, and a caret sitting after a
/// just-typed space has to be drawn past it, not snapped back to the last
/// word. (A paragraph of blanks alone is one row of those blanks.) The blanks
/// a *soft* break lands on are still dropped.
pub(crate) fn wrap_rows(
    metrics: &FontMetrics,
    style: &TextStyle,
    text: &str,
    max_width: f64,
) -> Vec<WrapRow> {
    let mut out = Vec::new();
    // Code point offset of the paragraph being wrapped.
    let mut base = 0usize;
    for raw in text.split('\n') {
        let paragraph = raw.strip_suffix('\r').unwrap_or(raw);
        let chars: Vec<char> = paragraph.chars().collect();
        let mut at = 0usize;
        let lines = wrap_lines(metrics, style, paragraph, max_width);
        let last = lines.len().saturating_sub(1);
        for (i, line) in lines.into_iter().enumerate() {
            let n = line.chars().count();
            if i > 0 {
                while at < chars.len() && (chars[at] == ' ' || chars[at] == '\t') {
                    at += 1;
                }
            }
            // A paragraph of blanks alone wraps to one row, at its start.
            let start = at.min(chars.len());
            let (text, end) = if i == last {
                // The last row runs to the paragraph's end: its trailing
                // blanks are all that `wrap_lines` trimmed off it.
                (chars[start..].iter().collect(), chars.len())
            } else {
                (line, (start + n).min(chars.len()))
            };
            out.push(WrapRow {
                text,
                start: base + start,
                end: base + end,
            });
            at = end;
        }
        base += raw.chars().count() + 1;
    }
    out
}

/// Which end of an over-long string an ellipsis eats.
#[derive(Clone, Copy, PartialEq)]
enum Elide {
    /// Keep the head, "a long lab…" — a label.
    Tail,
    /// Keep the tail, "…/src/app.ptl" — a path.
    Head,
    /// Keep both ends, "chapter…final" — an identifier.
    Middle,
}

/// The one-character ellipsis. Three bytes, one glyph: the reason the trimming
/// below counts characters and never bytes.
const ELLIPSIS: char = '…';

fn elide(
    metrics: &FontMetrics,
    style: &TextStyle,
    text: &str,
    max_width: f64,
    mode: Elide,
) -> String {
    // `text_width` answers in whole pixels, rounding to the nearest. A box a
    // script sized with it (`w = text_width(label, size)`) must hold that
    // label, so a run that is over by the fraction the rounding dropped
    // fits: 99.4 px of text in a 99 px box is not cut.
    let width = run_width(metrics, style, text);
    if width <= max_width || width.round() <= max_width {
        return text.to_string();
    }
    let ell = char_width(metrics, style, ELLIPSIS);
    let budget = max_width - ell;
    if budget <= 0.0 {
        // Not even the ellipsis fits. It is still what gets returned: the
        // marker is the one thing worth keeping when there is no room, because
        // an empty cell reads as "nothing here" and "…" reads as "something
        // here that did not fit". A caller with a box this small is going to
        // clip whatever it is given anyway.
        return String::from(ELLIPSIS);
    }
    let chars: Vec<char> = text.chars().collect();
    // What keeping one more letter adds: a kept head grows at its end, a kept
    // tail at its start. The ellipsis is not kerned with either.
    let after = |i: usize, c: &char| step(metrics, style, i.checked_sub(1).map(|p| chars[p]), *c);
    let before = |i: usize, c: &char| {
        let pair = chars
            .get(i + 1)
            .map_or(0.0, |next| pair_width(metrics, style, *c, *next));
        char_width(metrics, style, *c) + pair
    };
    match mode {
        Elide::Tail => {
            let mut acc = 0.0;
            let mut end = 0;
            for (i, c) in chars.iter().enumerate() {
                let cw = after(i, c);
                if acc + cw > budget {
                    break;
                }
                acc += cw;
                end = i + 1;
            }
            let mut out: String = chars[..end].iter().collect();
            out.push(ELLIPSIS);
            out
        }
        Elide::Head => {
            let mut acc = 0.0;
            let mut start = chars.len();
            for (i, c) in chars.iter().enumerate().rev() {
                let cw = before(i, c);
                if acc + cw > budget {
                    break;
                }
                acc += cw;
                start = i;
            }
            let mut out = String::from(ELLIPSIS);
            out.extend(chars[start..].iter());
            out
        }
        Elide::Middle => {
            // The head gets the larger half of an odd budget, because the
            // start of a string is the part a reader identifies it by — so the
            // glyph that straddles the midpoint is kept rather than dropped.
            let head_budget = budget / 2.0;
            let mut head_w = 0.0;
            let mut head = 0;
            for (i, c) in chars.iter().enumerate() {
                let cw = after(i, c);
                if head_w + cw / 2.0 > head_budget {
                    break;
                }
                head_w += cw;
                head = i + 1;
            }
            let mut tail_w = 0.0;
            let mut tail = chars.len();
            for (i, c) in chars.iter().enumerate().rev() {
                if i < head {
                    break;
                }
                let cw = before(i, c);
                if head_w + tail_w + cw > budget {
                    break;
                }
                tail_w += cw;
                tail = i;
            }
            let mut out: String = chars[..head].iter().collect();
            out.push(ELLIPSIS);
            out.extend(chars[tail..].iter());
            out
        }
    }
}

/// `text_ellipsize(s, style, max_width, [where]) -> string`: `s` shortened to
/// fit `max_width` px, with a "…" marking what was cut. Returns `s` untouched
/// when it already fits.
///
/// `where` is `"tail"` (the default — keep the head, for a label), `"head"`
/// (keep the tail, for a path, where the directories are the part every row
/// shares) or `"middle"` (keep both ends). A box with no room even for the
/// ellipsis returns the bare "…": the marker is what says there is text here.
///
/// The prelude's `ellipsize` does this with a `text_width` call per character
/// and is careful about byte-vs-character trimming because it re-measures a
/// string that already carries its ellipsis. Here the ellipsis is never
/// measured back in: the budget is `max_width` minus its width, once, and the
/// walk is over characters.
pub(crate) fn native_text_ellipsize(state: &mut PetalCxt) -> NativeResult {
    let text = state.get_string(1)?;
    let (style, metrics) = style_and_metrics(state, 2)?;
    // The style may have eaten an optional face-name argument, so the width is
    // found by counting back from the end rather than by a fixed index.
    let has_mode = matches!(state.get_value(state.arg_count())?, Value::String(_))
        && state.arg_count() >= 4;
    let width_index = if has_mode {
        state.arg_count() - 1
    } else {
        state.arg_count()
    };
    let max_width = state.get_float(width_index)?;
    let mode = if has_mode {
        match state.get_string(state.arg_count())?.as_str() {
            "head" => Elide::Head,
            "middle" => Elide::Middle,
            "tail" => Elide::Tail,
            other => {
                return Err(format!(
                    "text_ellipsize: unknown end '{other}' — expected \"tail\", \"head\" or \"middle\""
                ));
            }
        }
    } else {
        Elide::Tail
    };
    let out = elide(&metrics, &style, &text, max_width, mode);
    state.push_string(out);
    Ok(1)
}

/// `text_index_at(s, style, dx) -> int`: the character index a click `dx` px
/// from the run's left edge falls on — the caret position, snapped to whichever
/// character boundary is nearer.
///
/// The caret hit-test every text field needs. Done in a script it is a
/// `text_width` call per character *per frame*, over a string the user is
/// typing into; here it is one walk of the advance table. The result is a
/// **character** index, which is what `char_slice` takes.
pub(crate) fn native_text_index_at(state: &mut PetalCxt) -> NativeResult {
    let text = state.get_string(1)?;
    let (style, metrics) = style_and_metrics(state, 2)?;
    let dx = state.get_float(state.arg_count())?;
    let mut acc = 0.0f64;
    let mut best = 0usize;
    let mut best_d = dx.abs();
    let mut prev = None;
    for (i, c) in text.chars().enumerate() {
        acc += step(&metrics, &style, prev, c);
        prev = Some(c);
        let d = (dx - acc).abs();
        if d <= best_d {
            best_d = d;
            best = i + 1;
        } else {
            // No pair pulls a letter back past the one before it, so once the
            // boundaries start moving away from `dx` they never come back.
            break;
        }
    }
    state.push_int(best as i64);
    Ok(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::{DrawCommand, register_draw, take_draw_commands};

    #[test]
    fn variant_candidates_walk_most_specific_first() {
        assert_eq!(font_variant_candidates("ui", 400, false), vec!["ui"]);
        assert_eq!(font_variant_candidates("ui", 400, true), vec!["ui@i", "ui"]);
        assert_eq!(
            font_variant_candidates("ui", 700, false),
            vec!["ui@700", "ui"]
        );
        assert_eq!(
            font_variant_candidates("ui", 700, true),
            vec!["ui@700i", "ui@700", "ui@i", "ui"]
        );
        // Drawn in the bold cut, so measured in it when it has no entry of
        // its own.
        assert_eq!(
            font_variant_candidates("ui", 600, false),
            vec!["ui@600", "ui@700", "ui"]
        );
        assert_eq!(
            font_variant_candidates("ui", 650, true),
            vec!["ui@650i", "ui@650", "ui@700i", "ui@700", "ui@i", "ui"]
        );
        // Below that a host draws regular.
        assert_eq!(
            font_variant_candidates("ui", 500, false),
            vec!["ui@500", "ui"]
        );
    }

    /// The string a run produced, for the fitting tests below.
    fn as_string(env: &Env, v: &Value) -> String {
        match v {
            Value::String(id) => env.heap().get_string(*id).to_string(),
            other => panic!("expected a string, got {other:?}"),
        }
    }

    /// A fixed-width face makes every expectation below arithmetic: at size
    /// 10 every glyph is 5 px, so "abc" is 15 and a 30 px box holds six.
    /// `cargo test -p petal-ui --release -- --ignored text_width_cost --nocapture`
    #[test]
    #[ignore = "a timing, not a check"]
    fn text_width_cost() {
        let mut env = Env::new();
        register_draw(&mut env);
        let table: Vec<f64> = (0..1024).map(|i| 0.4 + (i % 7) as f64 * 0.05).collect();
        for name in ["ui", "mono", "serif", "display", "ui-bold", "caption"] {
            bind_font_metrics(&mut env, name, &FontMetrics::proportional(table.clone(), 0.6));
        }
        let call = std::env::var("TEXT_WIDTH_CALL")
            .unwrap_or_else(|_| "text_width(\"Borough budget\", {size: 14, font: \"ui\"})".to_string());
        let src = crate::script_for(
            &env,
            &format!("var w = 0.0\nfor i in range(0, 200000) do set w = get w + {call} end\nget w"),
        );
        let start = std::time::Instant::now();
        let v = env.run_source(&src).expect("run");
        let elapsed = start.elapsed();
        eprintln!("text_width: {:.3} us a call ({v:?})", elapsed.as_secs_f64() * 1e6 / 200000.0);
    }

    #[test]
    fn a_face_bound_again_is_measured_with_its_new_metrics() {
        let mut env = Env::new();
        register_draw(&mut env);
        let width = "text_width(\"abcd\", {size: 10, font: \"ui\"})";
        bind_font_metrics(&mut env, "ui", &FontMetrics::monospace(0.5));
        let v = env.run_source(&crate::script_for(&env, width)).expect("run");
        assert_eq!(as_float(&v), 20.0);
        // Asked again, then again after the host binds different metrics.
        let v = env.run_source(&crate::script_for(&env, width)).expect("run");
        assert_eq!(as_float(&v), 20.0);
        bind_font_metrics(&mut env, "ui", &FontMetrics::monospace(0.8));
        let v = env.run_source(&crate::script_for(&env, width)).expect("run");
        assert_eq!(as_float(&v), 32.0);
        // A second Env on this thread has its own registry.
        let mut other = Env::new();
        register_draw(&mut other);
        bind_font_metrics(&mut other, "ui", &FontMetrics::monospace(0.3));
        let v = other.run_source(&crate::script_for(&other, width)).expect("run");
        assert_eq!(as_float(&v), 12.0);
        let v = env.run_source(&crate::script_for(&env, width)).expect("run");
        assert_eq!(as_float(&v), 32.0);
        // The default face follows its own bindings the same way.
        let plain = "text_width(\"abcd\", 10)";
        bind_text_metrics(&mut env, 0.5);
        let v = env.run_source(&crate::script_for(&env, plain)).expect("run");
        assert_eq!(as_float(&v), 20.0);
        bind_text_metrics(&mut env, 0.7);
        let v = env.run_source(&crate::script_for(&env, plain)).expect("run");
        assert_eq!(as_float(&v), 28.0);
    }

    /// A label fits the box `text_width` says it needs. `text_width` rounds
    /// to the nearest pixel; `text_ellipsize` used to hold the unrounded
    /// advance to the box, and cut a label that was over by the fraction.
    #[test]
    fn text_fits_the_width_text_width_reports() {
        let mut env = Env::new();
        register_draw(&mut env);
        // 0.47 x 10 px x 7 glyphs = 32.9 px: text_width says 33.
        // 0.49 x 10 px x 9 glyphs = 44.1 px: text_width says 44.
        for (ratio, label) in [(0.47, "abcdefg"), (0.49, "abcdefghi")] {
            bind_text_metrics(&mut env, ratio);
            let src = format!(
                "let w = text_width(\"{label}\", 10)\n\
                 [text_ellipsize(\"{label}\", 10, w), text_ellipsize(\"{label}\", 10, w - 1)]"
            );
            let v = env.run_source(&crate::script_for(&env, &src)).expect("run");
            let Value::List(id) = v else { panic!("a list") };
            let items = env.heap().get_list(id).to_vec();
            assert_eq!(as_string(&env, &items[0]), label, "ratio {ratio}");
            assert!(as_string(&env, &items[1]).ends_with('…'), "ratio {ratio}");
        }
    }

    fn half_width_env() -> Env {
        let mut env = Env::new();
        register_draw(&mut env);
        bind_text_metrics(&mut env, 0.5);
        env
    }

    /// The float a metrics field holds, for comparisons that must tolerate the
    /// last bit (0.72 × 10 is not exactly 7.2 in binary).
    fn as_float(v: &Value) -> f64 {
        match v {
            Value::Float(f) => *f,
            Value::Int(n) => *n as f64,
            other => panic!("expected a number, got {other:?}"),
        }
    }

    #[test]
    fn text_metrics_defaults_are_the_ui_sans_proportions() {
        let mut env = Env::new();
        register_draw(&mut env);
        // A host that published nothing still answers, with typical UI-sans
        // proportions rather than the "the run is `size` px tall" guess every
        // script used to make.
        for (field, want) in [
            ("baseline", 16.0),
            ("descent", 4.0),
            ("line_height", 24.0),
            ("cap_height", 14.0),
        ] {
            let v = env
                .run_source(&crate::script_for(&env, &format!("text_metrics(20).{field}")))
                .expect("run");
            assert!(
                (as_float(&v) - want).abs() < 1e-9,
                "{field}: {v:?} != {want}"
            );
        }
    }

    #[test]
    fn text_metrics_reports_the_bound_face_in_pixels() {
        let mut env = Env::new();
        register_draw(&mut env);
        bind_text_vertical_metrics(
            &mut env,
            &VerticalMetrics {
                baseline: 0.9,
                descent: 0.25,
                line_height: 1.4,
                cap_height: 0.72,
                x_height: 0.5,
            },
        );
        let v = env.run_source(&crate::script_for(&env, "text_metrics(10).baseline")).expect("run");
        assert_eq!(v, Value::Float(9.0));
        let v = env.run_source(&crate::script_for(&env, "text_metrics(10).line_height")).expect("run");
        assert_eq!(v, Value::Float(14.0));
        // A style record measures the same as a bare size.
        let v = env
            .run_source(&crate::script_for(&env, "text_metrics({size: 10, color: {r: 1, g: 2, b: 3}}).cap_height"))
            .expect("run");
        assert!((as_float(&v) - 7.2).abs() < 1e-9, "{v:?}");
    }

    #[test]
    fn a_named_face_inherits_vertical_metrics_it_did_not_publish() {
        let mut env = Env::new();
        register_draw(&mut env);
        bind_text_vertical_metrics(&mut env, &VerticalMetrics::default());
        // Registered with advances only, the way every host did before
        // vertical metrics existed.
        bind_font_metrics(&mut env, "mono", &FontMetrics::monospace(0.5));
        let v = env.run_source(&crate::script_for(&env, "text_metrics({size: 10, font: \"mono\"}).baseline")).expect("run");
        assert_eq!(v, Value::Float(8.0));
        // And a face that publishes its own is measured with those.
        bind_font_metrics(
            &mut env,
            "tall",
            &FontMetrics::monospace(0.5).with_vertical(
                VerticalMetrics::default().with_heights(0.75, 0.55),
            ),
        );
        let v = env.run_source(&crate::script_for(&env, "text_metrics({size: 10, font: \"tall\"}).cap_height")).expect("run");
        assert_eq!(v, Value::Float(7.5));
    }

    #[test]
    fn text_wrap_breaks_at_spaces_and_keeps_hard_newlines() {
        let mut env = half_width_env();
        // 30 px = six glyphs. "aaa bbb ccc" breaks after each 3-letter word
        // (3 + 1 + 3 = 7 glyphs would be 35 px).
        let v = env
            .run_source(&crate::script_for(&env, "text_wrap(\"aaa bbb ccc\", 10, 30.0) |> join(\"|\")"))
            .expect("run");
        assert_eq!(as_string(&env, &v), "aaa|bbb|ccc");
        // 40 px = eight glyphs: "aaa bbb" is seven and fits.
        let v = env
            .run_source(&crate::script_for(&env, "text_wrap(\"aaa bbb ccc\", 10, 40.0) |> join(\"|\")"))
            .expect("run");
        assert_eq!(as_string(&env, &v), "aaa bbb|ccc");
        // An author's own newline is a break wherever it falls.
        let v = env
            .run_source(&crate::script_for(&env, "text_wrap(\"a\\nb\", 10, 500.0) |> join(\"|\")"))
            .expect("run");
        assert_eq!(as_string(&env, &v), "a|b");
    }

    #[test]
    fn text_wrap_breaks_a_word_wider_than_the_box() {
        let mut env = half_width_env();
        // No space to break at, so the word itself breaks rather than
        // overflowing — and the loop terminates, which the naive version
        // ("find a space; there is none") does not.
        let v = env
            .run_source(&crate::script_for(&env, "text_wrap(\"aaaaaaaaa\", 10, 20.0) |> join(\"|\")"))
            .expect("run");
        assert_eq!(as_string(&env, &v), "aaaa|aaaa|a");
    }

    #[test]
    fn text_wrap_offsets_are_code_point_ranges_of_the_source() {
        let mut env = half_width_env();
        // 5 px glyphs, 30 px box: six per row. The space a soft break lands
        // on and the newline of a hard one fall between the ranges.
        let src = "text_wrap(\"h\u{e9}llo w\u{f6}rld\\n\\n  \u{65e5}\u{672c}\", {size: 10, offsets: true}, 30.0) \
                   |> map(fn(r) \"{r.text}@{r.start}-{r.end}\" end) |> join(\"|\")";
        let v = env.run_source(&crate::script_for(&env, src)).expect("run");
        assert_eq!(
            as_string(&env, &v),
            "h\u{e9}llo@0-5|w\u{f6}rld@6-11|@12-12|  \u{65e5}\u{672c}@13-17"
        );
        // Every range reads back as its row.
        let src = "let s = \"aaa  bbb ccccccccc d\"\n\
                   text_wrap(s, {size: 10, offsets: true}, 20.0) \
                   |> filter(fn(r) char_slice(s, r.start, r.end) != r.text end) |> len";
        assert_eq!(env.run_source(&crate::script_for(&env, src)).expect("run"), Value::Int(0));
    }

    #[test]
    fn text_wrap_offsets_keep_a_paragraphs_trailing_blanks() {
        let mut env = half_width_env();
        // A caret after a just-typed space must have a row that reaches it:
        // the last row of each paragraph runs to the paragraph's end. The
        // blanks a soft break lands on ("aa bb" at 20 px) are still dropped,
        // and the plain `text_wrap` a label draws still trims.
        let src = "text_wrap(\"hello \\n  \\naa bb  \", {size: 10, offsets: true}, 20.0) \
                   |> map(fn(r) \"[{r.text}]@{r.start}-{r.end}\" end) |> join(\"|\")";
        let v = env.run_source(&crate::script_for(&env, src)).expect("run");
        assert_eq!(as_string(&env, &v), "[hell]@0-4|[o ]@4-6|[  ]@7-9|[aa]@10-12|[bb  ]@13-17");
        let v = env
            .run_source(&crate::script_for(&env, "text_wrap(\"hi  \", 10, 100.0) |> join(\"|\")"))
            .expect("run");
        assert_eq!(as_string(&env, &v), "hi");
    }

    #[test]
    fn text_wrap_always_returns_a_line() {
        let mut env = half_width_env();
        let v = env.run_source(&crate::script_for(&env, "len(text_wrap(\"\", 10, 100.0))")).expect("run");
        assert_eq!(v, Value::Int(1));
        // A zero-width box passes text through rather than looping forever.
        let v = env
            .run_source(&crate::script_for(&env, "text_wrap(\"abc\", 10, 0.0) |> join(\"|\")"))
            .expect("run");
        assert_eq!(as_string(&env, &v), "abc");
    }

    #[test]
    fn text_ellipsize_fits_the_box_including_its_ellipsis() {
        let mut env = half_width_env();
        // Fits already: untouched.
        let v = env.run_source(&crate::script_for(&env, "text_ellipsize(\"abc\", 10, 100.0)")).expect("run");
        assert_eq!(as_string(&env, &v), "abc");
        // 30 px = six glyphs, one of which the ellipsis takes.
        let v = env
            .run_source(&crate::script_for(&env, "text_ellipsize(\"abcdefghij\", 10, 30.0)"))
            .expect("run");
        assert_eq!(as_string(&env, &v), "abcde…");
        // The result really fits: this is the property the prelude's
        // byte-trimming version had to be careful to keep.
        let v = env
            .run_source(&crate::script_for(&env, "text_width(text_ellipsize(\"abcdefghij\", 10, 30.0), 10) <= 30"))
            .expect("run");
        assert_eq!(v, Value::Bool(true));
    }

    #[test]
    fn text_ellipsize_can_keep_the_tail_or_both_ends() {
        let mut env = half_width_env();
        let v = env
            .run_source(&crate::script_for(&env, "text_ellipsize(\"abcdefghij\", 10, 30.0, \"head\")"))
            .expect("run");
        assert_eq!(as_string(&env, &v), "…fghij");
        let v = env
            .run_source(&crate::script_for(&env, "text_ellipsize(\"abcdefghij\", 10, 30.0, \"middle\")"))
            .expect("run");
        assert_eq!(as_string(&env, &v), "abc…ij");
        // A box with no room even for the ellipsis keeps the marker: "…" says
        // there is text here, where "" would say there is not.
        let v = env.run_source(&crate::script_for(&env, "text_ellipsize(\"abcdef\", 10, 3.0)")).expect("run");
        assert_eq!(as_string(&env, &v), "…");
        let v = env.run_source(&crate::script_for(&env, "text_ellipsize(\"abcdef\", 10, 0.0)")).expect("run");
        assert_eq!(as_string(&env, &v), "…");
    }

    #[test]
    fn text_index_at_snaps_to_the_nearer_boundary() {
        let mut env = half_width_env();
        // Glyphs are 5 px: boundaries at 0, 5, 10, 15.
        assert_eq!(env.run_source(&crate::script_for(&env, "text_index_at(\"abc\", 10, 0.0)")).expect("run"), Value::Int(0));
        assert_eq!(env.run_source(&crate::script_for(&env, "text_index_at(\"abc\", 10, 2.0)")).expect("run"), Value::Int(0));
        assert_eq!(env.run_source(&crate::script_for(&env, "text_index_at(\"abc\", 10, 3.0)")).expect("run"), Value::Int(1));
        assert_eq!(env.run_source(&crate::script_for(&env, "text_index_at(\"abc\", 10, 7.0)")).expect("run"), Value::Int(1));
        // Past the end clamps to the end, not past it.
        assert_eq!(env.run_source(&crate::script_for(&env, "text_index_at(\"abc\", 10, 900.0)")).expect("run"), Value::Int(3));
    }

    #[test]
    fn text_width_uses_bound_ratio() {
        let mut env = Env::new();
        register_draw(&mut env);
        // Default ratio 0.6: 5 chars at size 10 → 30.
        let v = env.run_source(&crate::script_for(&env, "text_width(\"hello\", 10)")).expect("run");
        assert_eq!(v, Value::Int(30));
        // Typical monospace metric: ratio 0.6 at size 14 → 8.4 px/char.
        bind_text_metrics(&mut env, 0.6);
        let v = env.run_source(&crate::script_for(&env, "text_width(\"abc\", 14)")).expect("run");
        assert_eq!(v, Value::Int(25)); // 3 × 14 × 0.6 = 25.2 → 25
    }

    #[test]
    fn text_advance_is_text_width_unrounded() {
        let mut env = Env::new();
        register_draw(&mut env);
        bind_text_metrics(&mut env, 0.6);
        // 13 × 0.6 = 7.8: text_width rounds to 8, which drifts a whole glyph
        // by column 30; text_advance keeps the fraction.
        assert_eq!(env.run_source(&crate::script_for(&env, "text_width(\"m\", {size: 13})")).expect("run"), Value::Int(8));
        let v = env.run_source(&crate::script_for(&env, "text_advance(\"m\", {size: 13})")).expect("run");
        assert!(matches!(v, Value::Float(_)), "a float, not a rounded int: {v:?}");
        assert!((as_float(&v) - 7.8).abs() < 1e-9, "{v:?}");
        // Same style argument forms as text_width, spacing included.
        let v = env.run_source(&crate::script_for(&env, "text_advance(\"abc\", 10)")).expect("run");
        assert!((as_float(&v) - 18.0).abs() < 1e-9, "{v:?}");
        let v = env.run_source(&crate::script_for(&env, "text_advance(\"abc\", {size: 10, spacing: 0.5})")).expect("run");
        assert!((as_float(&v) - 19.5).abs() < 1e-9, "{v:?}");
    }

    #[test]
    fn text_width_uses_advance_table_when_bound() {
        let mut env = Env::new();
        register_draw(&mut env);
        // A proportional table: 'i' is narrow, 'W' is wide; everything else 0.6.
        let mut ratios = vec![0.6f64; 128];
        ratios['i' as usize] = 0.2;
        ratios['W' as usize] = 0.9;
        bind_text_advance_table(&mut env, &ratios);

        // Per-glyph sum, not chars × uniform: 3 × 10 × 0.2 = 6, 3 × 10 × 0.9 = 27.
        let narrow = env.run_source(&crate::script_for(&env, "text_width(\"iii\", 10)")).expect("run");
        let wide = env.run_source(&crate::script_for(&env, "text_width(\"WWW\", 10)")).expect("run");
        assert_eq!(narrow, Value::Int(6));
        assert_eq!(wide, Value::Int(27));
        assert!(
            narrow != wide,
            "a proportional font must measure 'iii' and 'WWW' differently"
        );
    }

    #[test]
    fn text_width_measures_a_named_font() {
        let mut env = Env::new();
        register_draw(&mut env);
        // Default font: proportional, narrow 'i'. A second face, "mono", is
        // registered by name.
        let mut ratios = vec![0.6f64; 128];
        ratios['i' as usize] = 0.2;
        bind_text_advance_table(&mut env, &ratios);
        bind_font_metrics(&mut env, "mono", &FontMetrics::monospace(0.5));

        // Two args → default (proportional) font: 3 × 10 × 0.2 = 6.
        let v = env.run_source(&crate::script_for(&env, "text_width(\"iii\", 10)")).expect("run");
        assert_eq!(v, Value::Int(6));
        // Three args → the named face: 3 × 10 × 0.5 = 15.
        let v = env
            .run_source(&crate::script_for(&env, "text_width(\"iii\", 10, \"mono\")"))
            .expect("run");
        assert_eq!(v, Value::Int(15));
        // A fallback list picks the first registered name.
        let v = env
            .run_source(&crate::script_for(&env, "text_width(\"iii\", 10, \"Inter, mono\")"))
            .expect("run");
        assert_eq!(v, Value::Int(15));
        // A face this host never bound degrades to the default font.
        let v = env
            .run_source(&crate::script_for(&env, "text_width(\"iii\", 10, \"serif\")"))
            .expect("run");
        assert_eq!(v, Value::Int(6));
    }

    /// A stand-in for a host with a real font database: two families it can
    /// draw, one of which has a wider bold cut, and nothing else.
    struct TestFonts;

    impl FontSource for TestFonts {
        fn resolve(&mut self, name: &str) -> Option<String> {
            // Case-folded, and answers with the canonical spelling — the two
            // properties `font()` promises about the name it records.
            match name.trim().to_lowercase().as_str() {
                "helvetica" => Some("Helvetica".to_string()),
                "courier" => Some("Courier".to_string()),
                _ => None,
            }
        }

        fn metrics(&mut self, family: &str, weight: u16, _italic: bool) -> Option<FontMetrics> {
            match (family, weight) {
                ("Helvetica", 700) => Some(FontMetrics::monospace(0.8)),
                ("Helvetica", _) => Some(FontMetrics::monospace(0.5)),
                ("Courier", _) => Some(FontMetrics::monospace(0.6)),
                _ => None,
            }
        }

        fn families(&mut self) -> Vec<String> {
            vec!["Courier".to_string(), "Helvetica".to_string()]
        }

        /// `⌘` is a full em in either face; everything else goes unanswered.
        fn glyph_advance(&mut self, face: &str, _weight: u16, _italic: bool, ch: char) -> Option<f64> {
            let known = matches!(face.to_lowercase().as_str(), "helvetica" | "courier");
            (known && ch == '\u{2318}').then_some(1.0)
        }
    }

    /// A non-ASCII glyph off the ASCII table is measured by the host's shaped
    /// width, not guessed at the face's uniform advance: `⌘` at 0.6 em
    /// overlapped the next letter in every label that measured around it.
    #[test]
    fn an_off_table_glyph_measures_at_the_hosts_shaped_width() {
        let mut env = Env::new();
        register_draw(&mut env);
        // The prelude's own functions use the input natives; a script only
        // loads into an `Env` that registers what it reaches.
        crate::input::register_input(&mut env);
        crate::register_prelude(&mut env);
        // Named face: ⌘ is 1.0 × 20; `x` and the unanswered `—` stay 0.5 × 20.
        let v = with_test_fonts(&mut env, r#"text_advance("x⌘—", {size: 20, font: "Helvetica"})"#);
        assert_eq!(v, Value::Float(40.0));
        // A style naming no face asks about the default face by its published name.
        bind_default_font_name(&mut env, "courier");
        let v = with_test_fonts(&mut env, r#"text_advance("⌘", {size: 10})"#);
        assert_eq!(v, Value::Float(10.0));
        // Without a source, the guess is unchanged.
        let v = env.run_source(&crate::script_for(&env, r#"text_advance("⌘", {size: 10})"#)).expect("run");
        assert_eq!(v, Value::Float(6.0));
    }

    /// The first name of a fallback list that the host can draw is measured,
    /// whether it is a published face or one of the font source's.
    #[test]
    fn a_fallback_list_is_measured_in_its_own_order() {
        let mut env = Env::new();
        register_draw(&mut env);
        crate::input::register_input(&mut env);
        crate::register_prelude(&mut env);
        bind_font_metrics(&mut env, "ui", &FontMetrics::monospace(0.9));
        for (list, width) in [("Helvetica, ui", 20), ("ui, Helvetica", 36), ("Papyrus, Helvetica, ui", 20), ("Papyrus, ui", 36)] {
            let v = with_test_fonts(&mut env, &format!(r#"text_width("ab", 20, "{list}")"#));
            assert_eq!(v, Value::Int(width), "{list}");
        }
    }

    /// Run `source` with [`TestFonts`] attached, the way a host wraps its own
    /// `env.run`.
    fn with_test_fonts(env: &mut Env, source: &str) -> Value {
        clear_font_cache();
        let saved = swap_font_provider(Some(Box::new(TestFonts)));
        let out = env.run_source(&crate::script_for(&env, source));
        swap_font_provider(saved);
        clear_font_cache();
        out.expect("run")
    }

    #[test]
    fn font_returns_a_style_record_naming_the_canonical_family() {
        let mut env = Env::new();
        register_draw(&mut env);
        // The prelude's own functions use the input natives; a script only
        // loads into an `Env` that registers what it reaches.
        crate::input::register_input(&mut env);
        crate::register_prelude(&mut env);
        // However it was spelled, the object carries the host's spelling — the
        // one the rasterizer will match.
        let v = with_test_fonts(&mut env, r#"font("helvetica").font"#);
        let Value::String(id) = v else {
            panic!("font() must record a family name, got {v:?}");
        };
        assert_eq!(env.heap().get_string(id), "Helvetica");
    }

    #[test]
    fn a_font_this_host_cannot_draw_keeps_its_name() {
        let mut env = Env::new();
        register_draw(&mut env);
        // The prelude's own functions use the input natives; a script only
        // loads into an `Env` that registers what it reaches.
        crate::input::register_input(&mut env);
        crate::register_prelude(&mut env);
        let v = with_test_fonts(&mut env, r#"font("Papyrus").font"#);
        let Value::String(id) = v else {
            panic!("font() must always produce a record with a name");
        };
        assert_eq!(env.heap().get_string(id), "Papyrus");
    }

    /// The reason `font()` returns an object instead of a string: the size and
    /// the decorations ride along, and one value both measures and draws.
    #[test]
    fn a_font_object_carries_size_and_decorations_into_measuring_and_drawing() {
        let mut env = Env::new();
        register_draw(&mut env);
        // The prelude's own functions use the input natives; a script only
        // loads into an `Env` that registers what it reaches.
        crate::input::register_input(&mut env);
        crate::register_prelude(&mut env);

        // Regular: 4 chars × 20 × 0.5 = 40. Bold is a real, wider cut in this
        // host, so measuring it must not report the regular's width.
        let regular = with_test_fonts(&mut env, r#"text_width("abcd", font("Helvetica", 20))"#);
        assert_eq!(regular, Value::Int(40));
        let bold = with_test_fonts(
            &mut env,
            r#"text_width("abcd", font_bold(font("Helvetica", 20)))"#,
        );
        assert_eq!(bold, Value::Int(64), "4 × 20 × 0.8");

        // …and the same object drawn emits exactly those axes.
        with_test_fonts(
            &mut env,
            r#"draw_text("abcd", {x: 3, y: 5},
                 font_spacing(font_italic(font_bold(font("Helvetica", 20))), 2))"#,
        );
        let cmds = take_draw_commands(&mut env);
        assert_eq!(
            cmds[0],
            DrawCommand::Text {
                text: "abcd".into(),
                x: 3,
                y: 5,
                size: 20,
                r: 255,
                g: 255,
                b: 255,
                a: 255,
                font: Some("Helvetica".into()),
                weight: 700,
                italic: true,
                spacing: 2.0,
            }
        );
    }

    #[test]
    fn the_decorations_do_not_mutate_the_font_they_are_given() {
        let mut env = Env::new();
        register_draw(&mut env);
        // The prelude's own functions use the input natives; a script only
        // loads into an `Env` that registers what it reaches.
        crate::input::register_input(&mut env);
        crate::register_prelude(&mut env);
        let v = with_test_fonts(
            &mut env,
            r#"
            let body = font("Helvetica", 20)
            let heading = font_size(font_bold(body), 40)
            [text_width("abcd", body), text_width("abcd", heading)]
            "#,
        );
        let Value::List(id) = v else {
            panic!("expected a list, got {v:?}");
        };
        // body is still 20px regular (40), heading is 40px bold (4 × 40 × 0.8).
        assert_eq!(
            env.heap().get_list(id),
            &[Value::Int(40), Value::Int(128)][..]
        );
    }

    #[test]
    fn text_width_falls_through_to_the_font_source_and_back_to_the_default() {
        let mut env = Env::new();
        register_draw(&mut env);
        bind_text_metrics(&mut env, 0.6);
        // Bound in the registry: the eager answer wins over the source's.
        bind_font_metrics(&mut env, "Helvetica", &FontMetrics::monospace(0.1));
        let published = with_test_fonts(&mut env, r#"text_width("abcd", 10, "Helvetica")"#);
        assert_eq!(published, Value::Int(4));

        // Not in the registry: measured through the source.
        let measured = with_test_fonts(&mut env, r#"text_width("abcd", 10, "Courier")"#);
        assert_eq!(measured, Value::Int(24));

        // Neither: the default font, rather than an error.
        let fallback = with_test_fonts(&mut env, r#"text_width("abcd", 10, "Papyrus")"#);
        assert_eq!(fallback, Value::Int(24));

        // A fallback list skips past the name this host lacks.
        let listed = with_test_fonts(&mut env, r#"text_width("abcd", 10, "Papyrus, Courier")"#);
        assert_eq!(listed, Value::Int(24));
    }

    #[test]
    fn fonts_lists_what_the_host_offers_and_is_empty_without_a_source() {
        let mut env = Env::new();
        register_draw(&mut env);
        let v = with_test_fonts(&mut env, "fonts()");
        let Value::List(id) = v else {
            panic!("fonts() must return a list, got {v:?}");
        };
        let names: Vec<String> = env
            .heap()
            .get_list(id)
            .iter()
            .map(|v| match v {
                Value::String(id) => env.heap().get_string(*id).to_string(),
                other => panic!("expected strings, got {other:?}"),
            })
            .collect();
        assert_eq!(names, vec!["Courier".to_string(), "Helvetica".to_string()]);

        // A host with no font source offers none — not an error.
        let v = env.run_source(&crate::script_for(&env, "fonts()")).expect("run");
        let Value::List(id) = v else {
            panic!("fonts() must return a list even with no source");
        };
        assert!(env.heap().get_list(id).is_empty());
    }

    #[test]
    fn plain_text_commands_are_unchanged_by_typography() {
        // The whole backward-compatibility claim in one place: a flat
        // `draw_text` still emits exactly 8 args, decodes to the pre-typography
        // defaults, and serializes without a single new key.
        let mut env = Env::new();
        register_draw(&mut env);
        env.run_source(&crate::script_for(&env, "draw_text(\"hi\", 1, 2, 14, 10, 20, 30)"))
            .expect("run");
        let cmds = take_draw_commands(&mut env);
        assert_eq!(
            cmds[0],
            DrawCommand::Text {
                text: "hi".into(),
                x: 1,
                y: 2,
                size: 14,
                r: 10,
                g: 20,
                b: 30,
                a: 255,
                font: None,
                weight: REGULAR_WEIGHT,
                italic: false,
                spacing: 0.0,
            }
        );
        assert_eq!(
            serde_json::to_string(&cmds[0]).unwrap(),
            r#"{"op":"text","text":"hi","x":1,"y":2,"size":14,"r":10,"g":20,"b":30}"#
        );
    }

    #[test]
    fn styled_text_carries_face_weight_italic_and_spacing() {
        let mut env = Env::new();
        register_draw(&mut env);
        env.run_source(
            &crate::script_for(&env, "draw_text(\"bold\", 4, 8, {size: 20, color: {r: 1, g: 2, b: 3, a: 128}, \
             font: \"ui\", weight: 700, italic: true, spacing: 1.5})"),
        )
        .expect("run");
        // A style that names no typography at all is plain text: same command,
        // same JSON, so styles are safe to use for ordinary labels too.
        env.run_source(&crate::script_for(&env, "draw_text(\"plain\", 4, 8, {size: 20, color: {r: 1, g: 2, b: 3}})"))
            .expect("run");
        let cmds = take_draw_commands(&mut env);
        assert_eq!(
            cmds[0],
            DrawCommand::Text {
                text: "bold".into(),
                x: 4,
                y: 8,
                size: 20,
                r: 1,
                g: 2,
                b: 3,
                a: 128,
                font: Some("ui".into()),
                weight: 700,
                italic: true,
                spacing: 1.5,
            }
        );
        assert_eq!(
            serde_json::to_string(&cmds[1]).unwrap(),
            r#"{"op":"text","text":"plain","x":4,"y":8,"size":20,"r":1,"g":2,"b":3}"#
        );
    }

    #[test]
    fn text_width_measures_the_style_it_will_draw() {
        let mut env = Env::new();
        register_draw(&mut env);
        bind_font_metrics(&mut env, "ui", &FontMetrics::monospace(0.5));
        bind_font_variant_metrics(&mut env, "ui", 700, false, &FontMetrics::monospace(0.6));
        bind_font_variant_metrics(&mut env, "ui", 400, true, &FontMetrics::monospace(0.55));
        bind_font_variant_metrics(&mut env, "ui", 700, true, &FontMetrics::monospace(0.7));

        let mut width = |src: &str| env.run_source(&crate::script_for(&env, src)).expect("run");
        // Each variant measures its own metrics: 4 chars × 10 px × ratio.
        assert_eq!(
            width("text_width(\"abcd\", {size: 10, font: \"ui\"})"),
            Value::Int(20)
        );
        assert_eq!(
            width("text_width(\"abcd\", {size: 10, font: \"ui\", weight: 700})"),
            Value::Int(24)
        );
        assert_eq!(
            width("text_width(\"abcd\", {size: 10, font: \"ui\", italic: true})"),
            Value::Int(22)
        );
        assert_eq!(
            width("text_width(\"abcd\", {size: 10, font: \"ui\", weight: 700, italic: true})"),
            Value::Int(28)
        );
        // Letter-spacing counts once per glyph, as CSS does.
        assert_eq!(
            width("text_width(\"abcd\", {size: 10, font: \"ui\", spacing: 2})"),
            Value::Int(28)
        );
    }

    #[test]
    fn a_font_less_style_still_measures_its_weight() {
        // Drawing a font-less bold command renders the default face's bold, so
        // measuring it has to as well — otherwise the one style people write
        // most (bold, no face named) is the one that measures wrong.
        let mut env = Env::new();
        register_draw(&mut env);
        bind_text_metrics(&mut env, 0.5);
        bind_font_metrics(&mut env, "ui", &FontMetrics::monospace(0.5));
        bind_font_variant_metrics(&mut env, "ui", 700, false, &FontMetrics::monospace(0.8));

        const BOLD: &str = "text_width(\"ab\", {size: 10, weight: 700})";
        assert_eq!(
            env.run_source(&crate::script_for(&env, BOLD)).expect("run"),
            Value::Int(10),
            "until the host says which face is the default, bold measures regular"
        );
        bind_default_font_name(&mut env, "ui");
        assert_eq!(
            env.run_source(&crate::script_for(&env, BOLD)).expect("run"),
            Value::Int(16),
            "with the default face named, a font-less bold finds ui@700"
        );
        assert_eq!(
            env.run_source(&crate::script_for(&env, "text_width(\"ab\", {size: 10})"))
                .expect("run"),
            Value::Int(10),
            "regular text still measures the plain default metrics"
        );
    }

    #[test]
    fn a_missing_variant_degrades_within_its_family() {
        // A host with one weight per family: bold must measure that family's
        // regular, not another family's bold — the same face it will be drawn
        // in. Only a family the host has never heard of falls through.
        let mut env = Env::new();
        register_draw(&mut env);
        bind_text_metrics(&mut env, 0.9);
        bind_font_metrics(&mut env, "ui", &FontMetrics::monospace(0.5));
        bind_font_variant_metrics(&mut env, "mono", 700, false, &FontMetrics::monospace(0.8));

        let mut width = |src: &str| env.run_source(&crate::script_for(&env, src)).expect("run");
        assert_eq!(
            width("text_width(\"ab\", {size: 10, font: \"ui\", weight: 700})"),
            Value::Int(10),
            "ui has no bold: measure ui regular"
        );
        assert_eq!(
            width("text_width(\"ab\", {size: 10, font: \"ui, mono\", weight: 700})"),
            Value::Int(10),
            "family before variant: ui regular beats mono bold"
        );
        assert_eq!(
            width("text_width(\"ab\", {size: 10, font: \"Papyrus\", weight: 700})"),
            Value::Int(18),
            "an unknown family falls back to the host's default font"
        );
    }

    /// Bold text in a font the host lacks is drawn in the default face's bold,
    /// so it measures as bold text that names no font does.
    #[test]
    fn an_unknown_font_measures_in_the_default_faces_own_cut() {
        let mut env = half_width_env();
        bind_font_metrics(&mut env, "ui", &FontMetrics::monospace(0.5));
        bind_font_variant_metrics(&mut env, "ui", 700, false, &FontMetrics::monospace(0.75));
        bind_default_font_name(&mut env, "ui");
        for (style, want) in [
            ("{size: 20, font: \"Papyrus\"}", 20.0),
            ("{size: 20, font: \"Papyrus\", weight: 700}", 30.0),
            ("{size: 20, weight: 700}", 30.0),
        ] {
            let src = format!("text_advance(\"ab\", {style})");
            let v = env.run_source(&crate::script_for(&env, &src)).expect("run");
            assert_eq!(as_float(&v), want, "{style}");
        }
    }

    #[test]
    fn named_fonts_accumulate_and_carry_tables() {
        let mut env = Env::new();
        register_draw(&mut env);
        let mut ui = vec![0.6f64; 128];
        ui['W' as usize] = 1.0;
        bind_font_metrics(&mut env, "ui", &FontMetrics::proportional(ui, 0.6));
        // A second registration must not drop the first.
        bind_font_metrics(&mut env, "mono", &FontMetrics::monospace(0.5));

        let v = env
            .run_source(&crate::script_for(&env, "text_width(\"WW\", 10, \"ui\")"))
            .expect("run");
        assert_eq!(v, Value::Int(20));
        let v = env
            .run_source(&crate::script_for(&env, "text_width(\"WW\", 10, \"mono\")"))
            .expect("run");
        assert_eq!(v, Value::Int(10));
    }

    #[test]
    fn text_width_advance_table_falls_back_for_untabled_chars() {
        let mut env = Env::new();
        register_draw(&mut env);
        // Table only covers a few ASCII slots; a char beyond its length uses the
        // uniform ratio (default 0.6).
        let ratios = vec![0.3f64; 65]; // covers up to 'A' - 1
        bind_text_advance_table(&mut env, &ratios);
        // 'Z' (0x5A) is past the table → uniform 0.6: 2 × 10 × 0.6 = 12.
        let v = env.run_source(&crate::script_for(&env, "text_width(\"ZZ\", 10)")).expect("run");
        assert_eq!(v, Value::Int(12));
    }

    /// A host that draws "To" 0.25 em tighter than its letters, and answers for
    /// no other pair.
    struct Kerned {
        asked: Rc<RefCell<Vec<(char, char)>>>,
    }

    impl FontSource for Kerned {
        fn resolve(&mut self, _name: &str) -> Option<String> {
            None
        }

        fn metrics(&mut self, _: &str, _: u16, _: bool) -> Option<FontMetrics> {
            None
        }

        fn families(&mut self) -> Vec<String> {
            Vec::new()
        }

        fn pair_adjust(&mut self, face: &str, _: u16, _: bool, a: char, b: char) -> Option<f64> {
            assert_eq!(face, "ui");
            self.asked.borrow_mut().push((a, b));
            ((a, b) == ('T', 'o')).then_some(-0.25)
        }
    }

    /// Run each of `calls` in turn on a host whose letters are half the size
    /// wide and which kerns as [`Kerned`] does; what they answered, as text,
    /// and the pairs it was asked for.
    fn kerned(calls: &[&str]) -> (Vec<String>, Vec<(char, char)>) {
        let mut env = half_width_env();
        bind_default_font_name(&mut env, "ui");
        clear_font_cache();
        let asked = Rc::new(RefCell::new(Vec::new()));
        let answers = calls
            .iter()
            .map(|call| {
                let source = Kerned {
                    asked: asked.clone(),
                };
                let saved = swap_font_provider(Some(Box::new(source)));
                let src = crate::script_for(&env, &format!("str({call})"));
                let v = env.run_source(&src);
                swap_font_provider(saved);
                as_string(&env, &v.expect("run"))
            })
            .collect();
        clear_font_cache();
        (answers, asked.take())
    }

    #[test]
    fn a_kerned_pair_narrows_the_run() {
        // At size 20 a letter is 10 px and "To" is 5 px less than two.
        let (got, asked) = kerned(&[
            "text_advance(\"To\", 20)",
            "text_width(\"To Tot\", 20)",
            "text_advance(\"oT\", 20)",
            // A spaced run is drawn letter by letter.
            "text_advance(\"To\", {size: 20, spacing: 1})",
            "text_advance(\"To\", {size: 20, weight: 700})",
        ]);
        assert_eq!(got, ["15.0", "50", "20.0", "22.0", "15.0"]);
        // Each is asked for once in a cut, whatever calls measure it.
        let mut regular = asked;
        assert_eq!(regular.pop(), Some(('T', 'o')), "the bold cut has its own");
        let mut once = regular.clone();
        once.sort_unstable();
        once.dedup();
        assert_eq!(regular.len(), once.len(), "{regular:?}");
    }

    /// Pairs off the ASCII table are kept too, and a face without them measures
    /// as it always has.
    #[test]
    fn an_unanswered_pair_is_nothing_and_is_asked_for_once() {
        let call = "text_advance(\"né — né\", 20)";
        let (got, asked) = kerned(&[call, call]);
        assert_eq!(got, ["70.0", "70.0"]);
        assert_eq!(asked.iter().filter(|p| **p == ('n', 'é')).count(), 1, "{asked:?}");
    }

    /// The caret is drawn at the width of the text before it, so a click there
    /// has to come back to the same index.
    #[test]
    fn a_click_on_a_caret_finds_it_among_kerned_pairs() {
        let text = "To Tomo, ToTo";
        let calls: Vec<String> = (0..=text.len())
            .map(|i| {
                format!("text_index_at(\"{text}\", 20, text_advance(\"{}\", 20))", &text[..i])
            })
            .collect();
        let calls: Vec<&str> = calls.iter().map(String::as_str).collect();
        let want: Vec<String> = (0..=text.len()).map(|i| i.to_string()).collect();
        assert_eq!(kerned(&calls).0, want);
    }

    /// Two letters on different lines are not kerned, and neither are a letter
    /// kept and the ellipsis.
    #[test]
    fn a_pair_counts_only_where_both_letters_are_drawn_together() {
        let (got, _) = kerned(&[
            // "ToTo" is 30 px: "ToT" is 25, so all of "ToTo" fits 30 at once.
            "text_wrap(\"ToTo\", 20, 30.0)",
            // 29 breaks before the last "o", which is then a whole letter wide:
            // "oo" is 20, and with the pair it would have been 15.
            "text_wrap(\"ToTooo\", 20, 29.0)",
            // 10 for the ellipsis leaves 15, which "To" fits and "o" + "o" not.
            "text_ellipsize(\"Toooo\", 20, 25.0)",
            "text_ellipsize(\"ooooTo\", 20, 25.0, \"head\")",
            "text_ellipsize(\"TooooTo\", 20, 40.0, \"middle\")",
        ]);
        assert_eq!(
            got,
            [
                "[\"ToTo\"]",
                "[\"ToT\", \"oo\", \"o\"]",
                "To…",
                "…To",
                "To…To",
            ]
        );
    }
}

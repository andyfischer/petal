//! [`DrawCommand`], the decoded form of one emitted draw command, and the
//! decoding of a raw buffer value into it.

use super::*;

/// `skip_serializing_if` predicates that keep the JSON identical to the
/// pre-alpha shape when a primitive is opaque / square-cornered / hairline, so
/// existing draw-command consumers see no change unless a feature is used.
/// (The enum has no `Deserialize`, so no matching `default` fns are needed.)
fn is_opaque(a: &u8) -> bool {
    *a == 255
}
fn is_zero(v: &u32) -> bool {
    *v == 0
}
fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}
fn is_one(v: &u32) -> bool {
    *v == 1
}
fn is_regular(w: &u16) -> bool {
    *w == REGULAR_WEIGHT
}
fn is_upright(i: &bool) -> bool {
    !*i
}
fn is_no_spacing(s: &f32) -> bool {
    *s == 0.0
}

/// One rect of a [`DrawCommand::Rects`] batch.
#[derive(Serialize, PartialEq, Eq, Debug, Clone, Copy)]
pub struct BatchRect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

#[derive(Serialize, PartialEq, Debug, Clone)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum DrawCommand {
    /// A bitmap asset scaled into a destination rectangle.
    ///
    /// `source` is a host-resolved asset path or logical asset name.
    Image {
        source: String,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        #[serde(skip_serializing_if = "is_opaque")]
        a: u8,
        /// Corner radius in px; 0 = square corners. A host that can't round a
        /// bitmap draws the square image, which is what this command has
        /// always meant.
        #[serde(default, skip_serializing_if = "is_zero")]
        radius: u32,
        /// Multiply the image's pixels by this colour (`[r, g, b]`); `None`
        /// draws it as it is. The same white sprite, recoloured per use.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tint: Option<[u8; 3]>,
        /// The part of the image to draw, `[x, y, w, h]` in the image's own
        /// pixels — one cell of an atlas. `None` is the whole image.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        src: Option<[i32; 4]>,
        /// Nine-slice insets `[left, top, right, bottom]` in the image's own
        /// pixels (of `src`, when there is one): the four corners are drawn
        /// unscaled, the edges stretch along one axis and the middle along
        /// both, so a small frame image makes a panel of any size. `None`
        /// scales the image whole.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slice: Option<[u32; 4]>,
    },
    Clear {
        r: u8,
        g: u8,
        b: u8,
    },
    Rect {
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        r: u8,
        g: u8,
        b: u8,
        /// Opacity 0–255 (255 = opaque).
        #[serde(skip_serializing_if = "is_opaque")]
        a: u8,
        /// Corner radius in px; 0 = square corners.
        #[serde(default, skip_serializing_if = "is_zero")]
        radius: u32,
    },
    RectOutline {
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        r: u8,
        g: u8,
        b: u8,
        #[serde(skip_serializing_if = "is_opaque")]
        a: u8,
        /// Stroke width in px (1 = hairline).
        #[serde(skip_serializing_if = "is_one")]
        width: u32,
        /// Corner radius in px; 0 = square corners. A host that can't round a
        /// stroke draws the square outline, which is what this command has
        /// always meant.
        #[serde(default, skip_serializing_if = "is_zero")]
        radius: u32,
    },
    Line {
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        r: u8,
        g: u8,
        b: u8,
        #[serde(skip_serializing_if = "is_opaque")]
        a: u8,
        #[serde(skip_serializing_if = "is_one")]
        width: u32,
    },
    Circle {
        cx: i32,
        cy: i32,
        radius: i32,
        r: u8,
        g: u8,
        b: u8,
        #[serde(skip_serializing_if = "is_opaque")]
        a: u8,
    },
    Text {
        text: String,
        x: i32,
        y: i32,
        size: u16,
        r: u8,
        g: u8,
        b: u8,
        #[serde(skip_serializing_if = "is_opaque")]
        a: u8,
        /// The face to render in: a role (`ui`, `mono`, `serif`) or a
        /// CSS-style fallback list (`"Inter, ui"`). `None` = the host's
        /// default font, which is what every pre-typography command means.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        font: Option<String>,
        /// CSS numeric weight, 100–900; 400 is regular, 700 bold. A host with
        /// only one weight renders it as-is.
        #[serde(default, skip_serializing_if = "is_regular")]
        weight: u16,
        #[serde(default, skip_serializing_if = "is_upright")]
        italic: bool,
        /// Letter-spacing in px, added after every glyph (CSS semantics).
        /// Negative tightens.
        #[serde(default, skip_serializing_if = "is_no_spacing")]
        spacing: f32,
    },
    Triangle {
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        x3: i32,
        y3: i32,
        r: u8,
        g: u8,
        b: u8,
        #[serde(skip_serializing_if = "is_opaque")]
        a: u8,
    },
    Poly {
        points: Vec<(i32, i32)>,
        r: u8,
        g: u8,
        b: u8,
        #[serde(skip_serializing_if = "is_opaque")]
        a: u8,
    },
    /// A filled **simple** polygon — concave allowed. Where [`Poly`](Self::Poly)
    /// is a fan from the first vertex (correct only for convex outlines), this
    /// is triangulated properly, so a star, an L, or an arrowhead fills the
    /// region its outline encloses.
    Polygon {
        points: Vec<(i32, i32)>,
        r: u8,
        g: u8,
        b: u8,
        #[serde(skip_serializing_if = "is_opaque")]
        a: u8,
    },
    /// A filled triangle fan from an explicit center through `points` — the
    /// cheap star/pie shape, where every vertex is visible from the center.
    /// The fan is *not* closed: repeat the first point to close it.
    Fan {
        cx: i32,
        cy: i32,
        points: Vec<(i32, i32)>,
        r: u8,
        g: u8,
        b: u8,
        #[serde(skip_serializing_if = "is_opaque")]
        a: u8,
    },
    /// A stroked open path through `points`, `width` px wide, with round joins
    /// and round caps. The whole path is one translucent shape: unlike N
    /// separate [`Line`](Self::Line)s, overlapping segments don't double up
    /// where they meet, so a translucent stroke reads evenly.
    Polyline {
        points: Vec<(i32, i32)>,
        r: u8,
        g: u8,
        b: u8,
        #[serde(skip_serializing_if = "is_opaque")]
        a: u8,
        #[serde(skip_serializing_if = "is_one")]
        width: u32,
    },
    /// Filled axis-aligned ellipse with semi-axes `rx`/`ry` about (`cx`, `cy`).
    Ellipse {
        cx: i32,
        cy: i32,
        rx: i32,
        ry: i32,
        r: u8,
        g: u8,
        b: u8,
        #[serde(skip_serializing_if = "is_opaque")]
        a: u8,
    },
    /// Hollow axis-aligned ellipse, stroked `width` px wide *inside* the
    /// rx/ry boundary. `draw_circle_outline` emits this with `rx == ry`.
    EllipseOutline {
        cx: i32,
        cy: i32,
        rx: i32,
        ry: i32,
        r: u8,
        g: u8,
        b: u8,
        #[serde(skip_serializing_if = "is_opaque")]
        a: u8,
        #[serde(skip_serializing_if = "is_one")]
        width: u32,
    },
    /// A filled annular sector — the donut/pie wedge. Spans radii `r_in`
    /// (0 for a solid pie slice) to `r_out`, between angles `a0` and `a1` in
    /// **radians**, measured clockwise from the +x axis (y grows downward, the
    /// screen convention every other draw command uses). `a1 < a0` sweeps the
    /// other way; a sweep of a full turn or more is a complete ring.
    Arc {
        cx: i32,
        cy: i32,
        r_in: f32,
        r_out: f32,
        a0: f32,
        a1: f32,
        r: u8,
        g: u8,
        b: u8,
        #[serde(skip_serializing_if = "is_opaque")]
        a: u8,
    },
    /// A (optionally rounded) rect filled with a **linear gradient** from
    /// color 0 to color 1 along `angle` — radians clockwise from the +x axis
    /// with y growing downward, the same screen convention [`Arc`](Self::Arc)
    /// uses. `0` runs left→right, `PI/2` top→bottom.
    ///
    /// The gradient spans the rect's full extent along that axis: the stop-0
    /// color sits on the corner furthest *against* the axis, stop 1 on the
    /// corner furthest along it, so the whole rect is covered whatever the
    /// angle. Both stops carry their own alpha, so a fade-to-nothing scrim is
    /// one command rather than a stack of translucent rects.
    ///
    /// A host that can't gradient may fill the rect with either stop; a host
    /// without rounded corners draws it square. Neither is silent omission.
    RectGradient {
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        /// Corner radius in px; 0 = square corners.
        #[serde(default, skip_serializing_if = "is_zero")]
        radius: u32,
        r0: u8,
        g0: u8,
        b0: u8,
        #[serde(skip_serializing_if = "is_opaque")]
        a0: u8,
        r1: u8,
        g1: u8,
        b1: u8,
        #[serde(skip_serializing_if = "is_opaque")]
        a1: u8,
        /// Gradient axis in radians, clockwise from +x (screen y-down).
        angle: f32,
    },
    /// A disc filled with a **radial gradient**: color 0 at (`cx`, `cy`)
    /// fading to color 1 at `radius`. The cheap glow / vignette / spotlight,
    /// and the radial sibling of [`RectGradient`](Self::RectGradient) — it
    /// tessellates as the fan [`Fan`](Self::Fan) already draws, with the two
    /// colors interpolated per vertex (center vs. rim), so a host that has
    /// the fan path has this one nearly for free.
    CircleGradient {
        cx: i32,
        cy: i32,
        radius: i32,
        r0: u8,
        g0: u8,
        b0: u8,
        #[serde(skip_serializing_if = "is_opaque")]
        a0: u8,
        r1: u8,
        g1: u8,
        b1: u8,
        #[serde(skip_serializing_if = "is_opaque")]
        a1: u8,
    },
    /// A CSS `box-shadow` cast by the rounded rect (`x`, `y`, `w`, `h`,
    /// `radius`): offset by (`dx`, `dy`), grown by `spread`, its edge falling
    /// off from `blur` px inside to `blur` px outside, at half alpha on the
    /// edge itself.
    ///
    /// This is **not** a blur pass. It is meant to be tessellated on the CPU
    /// as a single *non-overlapping* mesh — a solid core plus rings whose
    /// per-vertex alpha falls to 0 at `blur` outside the shape — the
    /// same trick [`Polyline`](Self::Polyline) uses so a translucent shape
    /// composited in one go doesn't double up where its parts meet. A shadow
    /// is translucent by definition, so a mesh that overlapped itself would
    /// show every seam. [`crate::tess::shadow_mesh`] is the shared
    /// tessellator; a host without one may approximate with a few nested
    /// translucent rounded rects, but must not drop the command.
    Shadow {
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        /// Corner radius of the *casting shape*, before `spread`.
        #[serde(default, skip_serializing_if = "is_zero")]
        radius: u32,
        /// Falloff distance in px, outward from the (spread) shape boundary.
        blur: u32,
        /// Grow the shape by this many px before blurring; negative shrinks.
        #[serde(default, skip_serializing_if = "is_zero_i32")]
        spread: i32,
        #[serde(default, skip_serializing_if = "is_zero_i32")]
        dx: i32,
        #[serde(default, skip_serializing_if = "is_zero_i32")]
        dy: i32,
        r: u8,
        g: u8,
        b: u8,
        #[serde(skip_serializing_if = "is_opaque")]
        a: u8,
    },
    /// Restrict subsequent drawing to a rectangle (intersected with the
    /// drawable). Cleared by [`DrawCommand::ClipNone`].
    ///
    /// `Clip` *replaces* whatever clip is active — it does not nest. Use
    /// [`ClipPush`](Self::ClipPush)/[`ClipPop`](Self::ClipPop) to clip inside
    /// an enclosing clip and get it back.
    Clip {
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        /// Corner radius in px; 0 = a plain rectangular clip, which is what
        /// this command has always meant. A host that can only scissor a rect
        /// ignores it and clips square.
        #[serde(default, skip_serializing_if = "is_zero")]
        radius: u32,
    },
    ClipNone,
    /// Push a clip that is *intersected* with the enclosing one, so a widget
    /// can clip its own contents without knowing (or destroying) the clip its
    /// caller set. [`ClipPop`](Self::ClipPop) restores the enclosing clip.
    ///
    /// The stack is per-frame and starts empty (the whole drawable). An
    /// unmatched `ClipPop` is a no-op, and any clip left pushed when the
    /// frame ends simply ends with it.
    ClipPush {
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        #[serde(default, skip_serializing_if = "is_zero")]
        radius: u32,
    },
    /// Restore the clip in force before the matching
    /// [`ClipPush`](Self::ClipPush).
    ClipPop,
    /// Allocate an offscreen canvas (render target) of size `w`×`h`,
    /// identified by `id`. Canvases are transparent until drawn into and are
    /// recreated fresh each frame from the command stream. Optional — hosts
    /// without render targets ignore the three canvas ops.
    CreateCanvas {
        id: u32,
        w: u32,
        h: u32,
    },
    /// Redirect subsequent draw commands to a render target. `id == 0` is
    /// the main framebuffer; any other `id` is an offscreen canvas.
    SetTarget {
        id: u32,
    },
    /// Composite an offscreen canvas onto the current render target with its
    /// top-left at (`x`, `y`), at opacity `a`, scaled into `w`×`h` (0 = the
    /// canvas's own size).
    ///
    /// A canvas is drawn as one premultiplied image, so a group of
    /// overlapping translucent shapes drawn into it and composited at `a`
    /// reads as one object at that opacity — the thing that drawing each
    /// shape at `a` directly gets wrong, since alpha blending is not
    /// idempotent. A host without render targets draws nothing here (the
    /// canvas never existed), which is why a prelude helper built on layers
    /// always paints its flat fallback *outside* the canvas.
    DrawCanvas {
        id: u32,
        x: i32,
        y: i32,
        #[serde(skip_serializing_if = "is_opaque")]
        a: u8,
        #[serde(default, skip_serializing_if = "is_zero")]
        w: u32,
        #[serde(default, skip_serializing_if = "is_zero")]
        h: u32,
    },
    /// Copy what the **current target** already holds — the pixels under the
    /// canvas-sized rect whose top-left is (`x`, `y`) — into canvas `id`. The
    /// backdrop primitive: everything that samples what is *behind* a surface
    /// (a translucent blurred bar, a frosted sheet, a refraction) starts by
    /// snapshotting the region and then operates on the canvas. Pixels
    /// outside the target (or the host's clip) are left transparent.
    ///
    /// Reads the target as painted *so far*: order matters, the way it does
    /// for every other command. A host without render targets ignores it.
    Snapshot {
        id: u32,
        x: i32,
        y: i32,
    },
    /// Gaussian-blur canvas `id` in place; `radius` is the standard deviation
    /// in px (CSS `filter: blur(radius)` semantics), so a 20 px blur is the
    /// soft wash behind an iOS bar and a 2 px blur only takes the edge off.
    /// Edges clamp — the blur near the canvas border smears the border pixels
    /// outward rather than fading to transparent — because that is what a
    /// backdrop wants: a bar at the pane edge must not show a dark fringe.
    ///
    /// The first of the in-place canvas *filters*; a host that has one
    /// render-to-texture pass has them all, and a host without approximates
    /// or ignores (a blurred snapshot degrades to an un-blurred one, which is
    /// still the right colours in aggregate).
    BlurCanvas {
        id: u32,
        radius: u32,
    },
    /// Many filled rects in one command — a baked minimap, a tile grid, a
    /// heat map: the script makes one call where it made hundreds.
    ///
    /// Only a host that asked for it sees this command
    /// ([`crate::compose::HostCaps::batch_rects`]); for every other host the
    /// drain lowers it to one [`Rect`](Self::Rect) per entry, in order.
    Rects {
        rects: Vec<BatchRect>,
    },
    /// Everything from here to the next `Layer` belongs to draw layer `n`
    /// (0 is where a frame starts). Never reaches a host: the drain sorts the
    /// frame's commands by layer — stably, lower layers first — and removes
    /// the markers. See [`crate::compose`].
    Layer {
        n: i32,
    },
    /// Start recording retained layer `id`, `w`×`h` px. The commands up to
    /// the matching [`CacheEnd`](Self::CacheEnd) are its content, in the
    /// layer's own coordinates ((0, 0) is its top-left); they are not drawn
    /// where they stand. The layer is drawn by [`CacheDraw`](Self::CacheDraw).
    ///
    /// Only a host that asked for it sees the three cache commands
    /// ([`crate::compose::HostCaps::retained_layers`]); for every other host
    /// the drain keeps the content itself and replaces each `CacheDraw` with
    /// the content, moved and clipped.
    CacheBegin {
        id: u32,
        w: u32,
        h: u32,
    },
    CacheEnd {
        id: u32,
    },
    /// Draw retained layer `id` with its top-left at (`x`, `y`). The content
    /// is whatever the most recent `CacheBegin`…`CacheEnd` for `id` recorded —
    /// on this frame or any earlier one.
    CacheDraw {
        id: u32,
        x: i32,
        y: i32,
    },
    /// Nothing drawn from `on: true` to the matching `on: false` is drawn at
    /// all: the script ran a piece of UI to *measure* it (`ui_measure`).
    /// Never reaches a host — the drain drops the span and the markers.
    Mute {
        on: bool,
    },
    /// A host-registered extension command: an unrecognized tag passes
    /// through in order with its raw args (heap-backed; decode them before
    /// mutating the Env). Not included when serializing a command list.
    Host {
        tag: String,
        #[serde(skip)]
        data: Vec<Value>,
    },
}

/// Read a numeric `Value` (int or float) as i64, or `None` if non-numeric —
/// used for optional trailing draw-command args.
pub(crate) fn num_as_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Int(n) => Some(*n),
        Value::Float(f) => Some(*f as i64),
        _ => None,
    }
}

/// Read an optional numeric `Value` as f64 — for fractional args (letter
/// spacing), where truncating to an integer would lose the point.
pub(crate) fn num_as_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Int(n) => Some(*n as f64),
        Value::Float(f) => Some(*f),
        _ => None,
    }
}

/// Read a numeric `Value` (int or float) as i64.
fn as_i64(v: &Value) -> Result<i64, String> {
    match v {
        Value::Int(n) => Ok(*n),
        Value::Float(f) => Ok(*f as i64),
        other => Err(format!(
            "expected number in draw command, got {}",
            other.type_name()
        )),
    }
}

/// A colour value as `(r, g, b, a)`: a `{r, g, b, [a]}` record (what a hex
/// literal is), or a packed `0xRRGGBB` int (opaque). `None` for anything else,
/// `nil` included.
pub(crate) fn color_of(v: &Value, heap: &Heap) -> Option<(u8, u8, u8, u8)> {
    match v {
        Value::Map(id) => {
            let map = heap.get_map(*id);
            let ch = |name: &str| map.get(name).and_then(num_as_i64);
            Some((
                ch("r")? as u8,
                ch("g")? as u8,
                ch("b")? as u8,
                ch("a").map_or(255, |a| a as u8),
            ))
        }
        Value::Int(n) => Some(((*n >> 16) as u8, (*n >> 8) as u8, *n as u8, 255)),
        _ => None,
    }
}

/// Decode a heap list of points — each a `vec2`, a two-element `[x, y]` list
/// or an `{x, y}` record — into integer pixel coordinates. Shared by every
/// point-list command (`poly`, `polygon`, `fan`, `polyline`), so they all
/// accept the same three spellings a script may have written. The record
/// spelling is the one the prelude's own overloads use for a point
/// (`draw_line({x, y}, {x, y}, c)`), so a script that builds its points that
/// way can hand the same list to a polyline.
fn decode_points(tag: &str, points: &Value, heap: &Heap) -> Result<Vec<(i32, i32)>, String> {
    let list_id = match points {
        Value::List(id) => *id,
        other => {
            return Err(format!(
                "{tag} points must be a list, got {}",
                other.type_name()
            ));
        }
    };
    let mut out = Vec::new();
    for p in heap.get_list(list_id) {
        match p {
            Value::Vec2(id) => {
                let (x, y) = heap.get_vec2(*id);
                out.push((x as i32, y as i32))
            }
            Value::List(pid) => {
                let coords = heap.get_list(*pid);
                if coords.len() != 2 {
                    return Err(format!("{tag} list points must have 2 coords [x, y]"));
                }
                out.push((as_i64(&coords[0])? as i32, as_i64(&coords[1])? as i32));
            }
            Value::Map(mid) => {
                let (x, y) = record_point(tag, *mid, heap)?;
                out.push((as_i64(&x)? as i32, as_i64(&y)? as i32));
            }
            other => {
                return Err(format!(
                    "{tag} point must be vec2, [x, y] or {{x, y}}, got {}",
                    other.type_name()
                ));
            }
        }
    }
    Ok(out)
}

impl DrawCommand {
    /// A text command in the host's own font — regular, upright, unspaced:
    /// what every `text` command meant before typography, and what hosts and
    /// tests want when they synthesize one by hand.
    pub fn plain_text(
        text: impl Into<String>,
        x: i32,
        y: i32,
        size: u16,
        r: u8,
        g: u8,
        b: u8,
        a: u8,
    ) -> DrawCommand {
        DrawCommand::Text {
            text: text.into(),
            x,
            y,
            size,
            r,
            g,
            b,
            a,
            font: None,
            weight: REGULAR_WEIGHT,
            italic: false,
            spacing: 0.0,
        }
    }

    /// Decode a draw command from a buffered-output `Value`. Native draw
    /// functions push each command as `Value::EnumVariant { tag, data }`
    /// where `data` is a flat list of arguments; this is the inverse mapping
    /// hosts use when draining the buffer. Unknown tags decode as
    /// [`DrawCommand::Host`].
    pub fn from_value(val: &Value, heap: &Heap) -> Result<DrawCommand, String> {
        let (tag, data) = match val {
            Value::EnumVariant { tag, data } => (
                heap.tag_str(*tag).to_string(),
                heap.get_list(*data).to_vec(),
            ),
            other => {
                return Err(format!(
                    "draw command must be an enum value, got {}",
                    other.type_name()
                ));
            }
        };

        let arg = |i: usize| -> Result<&Value, String> {
            data.get(i)
                .ok_or_else(|| format!("draw command '{tag}' missing arg {i}"))
        };
        let i32_at = |i: usize| -> Result<i32, String> { Ok(as_i64(arg(i)?)? as i32) };
        // A size (width, height, radius, blur, stroke width): a negative one
        // is 0. `as u32` would wrap -90 to 4294967206, which hosts then draw
        // differently (fill vs outline) or treat as unbounded.
        let u32_at = |i: usize| -> Result<u32, String> { Ok(size_u32(as_i64(arg(i)?)?)) };
        // A target or cache id: the bits as given.
        let id_at = |i: usize| -> Result<u32, String> { Ok(as_i64(arg(i)?)? as u32) };
        let u8_at = |i: usize| -> Result<u8, String> { Ok(as_i64(arg(i)?)? as u8) };
        // Optional trailing args (alpha / radius / width) — absent means the
        // caller used the short form, so fall back to the default. This keeps
        // scripts that emit the pre-alpha arg lists working unchanged.
        let opt_u8 = |i: usize, default: u8| -> u8 {
            data.get(i)
                .and_then(num_as_i64)
                .map_or(default, |n| n as u8)
        };
        let opt_u32 = |i: usize, default: u32| -> u32 {
            data.get(i)
                .and_then(num_as_i64)
                .map_or(default, size_u32)
        };

        let cmd = match tag.as_str() {
            "image" => {
                let source = match arg(0)? {
                    Value::String(id) => heap.get_string(*id).to_string(),
                    other => {
                        return Err(format!(
                            "image command needs a source string, got {}",
                            other.type_name()
                        ));
                    }
                };
                DrawCommand::Image {
                    source,
                    x: i32_at(1)?,
                    y: i32_at(2)?,
                    w: u32_at(3)?,
                    h: u32_at(4)?,
                    a: opt_u8(5, 255),
                    radius: opt_u32(6, 0),
                    tint: match data.get(7) {
                        Some(v) => color_of(v, heap).map(|(r, g, b, _)| [r, g, b]),
                        None => None,
                    },
                    src: {
                        let at = |i: usize| data.get(i).and_then(num_as_i64).map(|n| n as i32);
                        match (at(8), at(9), at(10), at(11)) {
                            (Some(x), Some(y), Some(w), Some(h)) if w > 0 && h > 0 => {
                                Some([x, y, w, h])
                            }
                            _ => None,
                        }
                    },
                    slice: {
                        let at = |i: usize| {
                            data.get(i).and_then(num_as_i64).map_or(0, |n| n.max(0) as u32)
                        };
                        let s = [at(12), at(13), at(14), at(15)];
                        if s == [0; 4] { None } else { Some(s) }
                    },
                }
            }
            "clear" => DrawCommand::Clear {
                r: u8_at(0)?,
                g: u8_at(1)?,
                b: u8_at(2)?,
            },
            "rect" => DrawCommand::Rect {
                x: i32_at(0)?,
                y: i32_at(1)?,
                w: u32_at(2)?,
                h: u32_at(3)?,
                r: u8_at(4)?,
                g: u8_at(5)?,
                b: u8_at(6)?,
                a: opt_u8(7, 255),
                radius: opt_u32(8, 0),
            },
            "rect_outline" => DrawCommand::RectOutline {
                x: i32_at(0)?,
                y: i32_at(1)?,
                w: u32_at(2)?,
                h: u32_at(3)?,
                r: u8_at(4)?,
                g: u8_at(5)?,
                b: u8_at(6)?,
                a: opt_u8(7, 255),
                width: opt_u32(8, 1),
                radius: opt_u32(9, 0),
            },
            "line" => DrawCommand::Line {
                x1: i32_at(0)?,
                y1: i32_at(1)?,
                x2: i32_at(2)?,
                y2: i32_at(3)?,
                r: u8_at(4)?,
                g: u8_at(5)?,
                b: u8_at(6)?,
                a: opt_u8(7, 255),
                width: opt_u32(8, 1),
            },
            "circle" => DrawCommand::Circle {
                cx: i32_at(0)?,
                cy: i32_at(1)?,
                radius: i32_at(2)?,
                r: u8_at(3)?,
                g: u8_at(4)?,
                b: u8_at(5)?,
                a: opt_u8(6, 255),
            },
            "triangle" => DrawCommand::Triangle {
                x1: i32_at(0)?,
                y1: i32_at(1)?,
                x2: i32_at(2)?,
                y2: i32_at(3)?,
                x3: i32_at(4)?,
                y3: i32_at(5)?,
                r: u8_at(6)?,
                g: u8_at(7)?,
                b: u8_at(8)?,
                a: opt_u8(9, 255),
            },
            "poly" => DrawCommand::Poly {
                points: decode_points(&tag, arg(0)?, heap)?,
                r: u8_at(1)?,
                g: u8_at(2)?,
                b: u8_at(3)?,
                a: opt_u8(4, 255),
            },
            "polygon" => DrawCommand::Polygon {
                points: decode_points(&tag, arg(0)?, heap)?,
                r: u8_at(1)?,
                g: u8_at(2)?,
                b: u8_at(3)?,
                a: opt_u8(4, 255),
            },
            "fan" => DrawCommand::Fan {
                cx: i32_at(0)?,
                cy: i32_at(1)?,
                points: decode_points(&tag, arg(2)?, heap)?,
                r: u8_at(3)?,
                g: u8_at(4)?,
                b: u8_at(5)?,
                a: opt_u8(6, 255),
            },
            "polyline" => DrawCommand::Polyline {
                points: decode_points(&tag, arg(0)?, heap)?,
                r: u8_at(1)?,
                g: u8_at(2)?,
                b: u8_at(3)?,
                a: opt_u8(4, 255),
                width: opt_u32(5, 1),
            },
            "ellipse" => DrawCommand::Ellipse {
                cx: i32_at(0)?,
                cy: i32_at(1)?,
                rx: i32_at(2)?,
                ry: i32_at(3)?,
                r: u8_at(4)?,
                g: u8_at(5)?,
                b: u8_at(6)?,
                a: opt_u8(7, 255),
            },
            "ellipse_outline" => DrawCommand::EllipseOutline {
                cx: i32_at(0)?,
                cy: i32_at(1)?,
                rx: i32_at(2)?,
                ry: i32_at(3)?,
                r: u8_at(4)?,
                g: u8_at(5)?,
                b: u8_at(6)?,
                a: opt_u8(7, 255),
                width: opt_u32(8, 1),
            },
            "arc" => {
                let f32_at = |i: usize| -> Result<f32, String> {
                    data.get(i)
                        .and_then(num_as_f64)
                        .map(|v| v as f32)
                        .ok_or_else(|| format!("arc command needs a number at arg {i}"))
                };
                DrawCommand::Arc {
                    cx: i32_at(0)?,
                    cy: i32_at(1)?,
                    r_in: f32_at(2)?,
                    r_out: f32_at(3)?,
                    a0: f32_at(4)?,
                    a1: f32_at(5)?,
                    r: u8_at(6)?,
                    g: u8_at(7)?,
                    b: u8_at(8)?,
                    a: opt_u8(9, 255),
                }
            }
            "text" => {
                let text = match arg(0)? {
                    Value::String(id) => heap.get_string(*id).to_string(),
                    other => {
                        return Err(format!(
                            "text command needs a string, got {}",
                            other.type_name()
                        ));
                    }
                };
                // Args 8–11 are the typography extension: a command emitted by
                // a pre-typography script simply stops at the alpha, and every
                // field below keeps its "the host's one font, upright, regular"
                // default — the same thing that command has always meant.
                DrawCommand::Text {
                    text,
                    x: i32_at(1)?,
                    y: i32_at(2)?,
                    size: as_i64(arg(3)?)? as u16,
                    r: u8_at(4)?,
                    g: u8_at(5)?,
                    b: u8_at(6)?,
                    a: opt_u8(7, 255),
                    font: match data.get(8) {
                        Some(Value::String(id)) => Some(heap.get_string(*id).to_string()),
                        _ => None,
                    },
                    weight: data
                        .get(9)
                        .and_then(num_as_i64)
                        .map_or(REGULAR_WEIGHT, |n| n as u16),
                    italic: matches!(data.get(10), Some(Value::Bool(true))),
                    spacing: data.get(11).and_then(num_as_f64).unwrap_or(0.0) as f32,
                }
            }
            // The gradients and the shadow carry every field positionally —
            // there is no "short form" of them to stay compatible with, since
            // they postdate every existing consumer.
            "rect_gradient" => {
                let angle = data
                    .get(13)
                    .and_then(num_as_f64)
                    .ok_or_else(|| "rect_gradient command needs an angle at arg 13".to_string())?;
                DrawCommand::RectGradient {
                    x: i32_at(0)?,
                    y: i32_at(1)?,
                    w: u32_at(2)?,
                    h: u32_at(3)?,
                    radius: u32_at(4)?,
                    r0: u8_at(5)?,
                    g0: u8_at(6)?,
                    b0: u8_at(7)?,
                    a0: u8_at(8)?,
                    r1: u8_at(9)?,
                    g1: u8_at(10)?,
                    b1: u8_at(11)?,
                    a1: u8_at(12)?,
                    angle: angle as f32,
                }
            }
            "circle_gradient" => DrawCommand::CircleGradient {
                cx: i32_at(0)?,
                cy: i32_at(1)?,
                radius: i32_at(2)?,
                r0: u8_at(3)?,
                g0: u8_at(4)?,
                b0: u8_at(5)?,
                a0: u8_at(6)?,
                r1: u8_at(7)?,
                g1: u8_at(8)?,
                b1: u8_at(9)?,
                a1: u8_at(10)?,
            },
            "shadow" => DrawCommand::Shadow {
                x: i32_at(0)?,
                y: i32_at(1)?,
                w: u32_at(2)?,
                h: u32_at(3)?,
                radius: u32_at(4)?,
                blur: u32_at(5)?,
                spread: i32_at(6)?,
                dx: i32_at(7)?,
                dy: i32_at(8)?,
                r: u8_at(9)?,
                g: u8_at(10)?,
                b: u8_at(11)?,
                a: opt_u8(12, 255),
            },
            "clip" => DrawCommand::Clip {
                x: i32_at(0)?,
                y: i32_at(1)?,
                w: u32_at(2)?,
                h: u32_at(3)?,
                radius: opt_u32(4, 0),
            },
            "clip_none" => DrawCommand::ClipNone,
            "clip_push" => DrawCommand::ClipPush {
                x: i32_at(0)?,
                y: i32_at(1)?,
                w: u32_at(2)?,
                h: u32_at(3)?,
                radius: opt_u32(4, 0),
            },
            "clip_pop" => DrawCommand::ClipPop,
            "create_canvas" => DrawCommand::CreateCanvas {
                id: id_at(0)?,
                w: u32_at(1)?,
                h: u32_at(2)?,
            },
            "set_target" => DrawCommand::SetTarget { id: id_at(0)? },
            "draw_canvas" => DrawCommand::DrawCanvas {
                id: id_at(0)?,
                x: i32_at(1)?,
                y: i32_at(2)?,
                a: opt_u8(3, 255),
                w: opt_u32(4, 0),
                h: opt_u32(5, 0),
            },
            "snapshot" => DrawCommand::Snapshot {
                id: id_at(0)?,
                x: i32_at(1)?,
                y: i32_at(2)?,
            },
            "blur_canvas" => DrawCommand::BlurCanvas {
                id: id_at(0)?,
                radius: u32_at(1)?,
            },
            "rects" => DrawCommand::Rects {
                rects: match arg(0)? {
                    Value::F64Array(id) => heap
                        .get_f64_array(*id)
                        .chunks_exact(5)
                        .map(|c| {
                            let argb = c[4] as u32;
                            BatchRect {
                                x: c[0] as i32,
                                y: c[1] as i32,
                                w: c[2].max(0.0) as u32,
                                h: c[3].max(0.0) as u32,
                                r: (argb >> 16) as u8,
                                g: (argb >> 8) as u8,
                                b: argb as u8,
                                a: (argb >> 24) as u8,
                            }
                        })
                        .collect(),
                    other => {
                        return Err(format!(
                            "rects command needs a packed array, got {}",
                            other.type_name()
                        ));
                    }
                },
            },
            "layer" => DrawCommand::Layer { n: i32_at(0)? },
            "mute" => DrawCommand::Mute {
                on: matches!(arg(0)?, Value::Bool(true)),
            },
            "cache_begin" => DrawCommand::CacheBegin {
                id: id_at(0)?,
                w: u32_at(1)?,
                h: u32_at(2)?,
            },
            "cache_end" => DrawCommand::CacheEnd { id: id_at(0)? },
            "cache_draw" => DrawCommand::CacheDraw {
                id: id_at(0)?,
                x: i32_at(1)?,
                y: i32_at(2)?,
            },
            _ => DrawCommand::Host { tag, data },
        };
        Ok(cmd)
    }
}

/// A size argument of a draw command as a `u32`: negative is 0, and past
/// `u32::MAX` is `u32::MAX`.
fn size_u32(n: i64) -> u32 {
    n.clamp(0, u32::MAX as i64) as u32
}

#[cfg(test)]
mod size_tests {
    use super::size_u32;

    /// A negative width once wrapped to 4294967206, and petal-sdl's fill and
    /// outline then drew it differently (found by the damage oracle on the
    /// spreadsheet example).
    #[test]
    fn a_negative_size_is_zero() {
        assert_eq!(size_u32(-90), 0);
        assert_eq!(size_u32(0), 0);
        assert_eq!(size_u32(120), 120);
        assert_eq!(size_u32(i64::MAX), u32::MAX);
    }
}

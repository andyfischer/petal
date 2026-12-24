//! Script-side: the standard draw natives and their registration.

use super::*;

// ── Script-side: the standard draw natives ───────────────────────────────

/// The colour argument at `index` as the three channel values a draw command
/// carries: a `{r, g, b}` record, or a packed `0xRRGGBB` int. This is what
/// lets `draw_rect(x, y, w, h, c)` be one native call rather than a prelude
/// function unpacking the record first.
pub(crate) fn color_arg(state: &PetalCxt, index: usize, who: &str) -> Result<[Value; 3], String> {
    match state.get_value(index)? {
        Value::Map(id) => {
            let map = state.heap().get_map(id);
            let ch = |name: &str| -> Result<Value, String> {
                match map.get(name) {
                    Some(v) => num_as_i64(v).map(Value::Int).ok_or_else(|| {
                        format!(
                            "{who}() expects a number for colour field '{name}', got {}",
                            v.type_name()
                        )
                    }),
                    None => Err(format!(
                        "{who}() expects a colour record with field '{name}'"
                    )),
                }
            };
            Ok([ch("r")?, ch("g")?, ch("b")?])
        }
        Value::Int(n) => Ok([
            Value::Int((n >> 16) & 0xff),
            Value::Int((n >> 8) & 0xff),
            Value::Int(n & 0xff),
        ]),
        other => Err(format!(
            "{who}() expects a colour (a {{r, g, b}} record, or a packed int r * 65536 + g * 256 + b) at arg {index}, got {}",
            other.type_name()
        )),
    }
}

/// The `{x, y, w, h}` record at `index` as four integer pixel values.
fn rect_arg(state: &PetalCxt, index: usize, who: &str) -> Result<[Value; 4], String> {
    let v = state.get_value(index)?;
    let Value::Map(id) = v else {
        return Err(format!(
            "{who}() expects a rect record at arg {index}, got {}",
            v.type_name()
        ));
    };
    let map = state.heap().get_map(id);
    let field = |name: &str| -> Result<Value, String> {
        match map.get(name) {
            Some(v) => num_as_i64(v).map(Value::Int).ok_or_else(|| {
                format!(
                    "{who}() expects a number for rect field '{name}', got {}",
                    v.type_name()
                )
            }),
            None => Err(format!("{who}() expects a rect with field '{name}'")),
        }
    };
    Ok([field("x")?, field("y")?, field("w")?, field("h")?])
}


/// The row of a draw native: it pushes one command into the `draw_commands`
/// buffer and nothing else.
pub const DRAW: NativeEffects = NativeEffects::PURE.with_emits();

/// The row of a text measurer: a pure function of its arguments and the
/// host's font tables (`text_advance`, `text_advances`, `text_vertical`,
/// `text_fonts`, `text_default_font`), which are bindings outside the named
/// input classes — so a probe on `BINDINGS`, re-evaluable at validation.
const MEASURES_TEXT: NativeEffects = NativeEffects::probe(InputClasses::BINDINGS);

/// Register the standard draw natives, the offscreen-canvas ops included
/// (see [`register_canvas`]).
pub fn register_draw(env: &mut Env) {
    register(env, "draw_image", native_draw_image, DRAW);
    // The host answers these from what it has loaded; see `bind_image_sizes`.
    register(
        env,
        "image_size",
        native_image_size,
        NativeEffects::probe(InputClasses::BINDINGS),
    );
    register(
        env,
        "image_load",
        native_image_load,
        NativeEffects::probe(InputClasses::BINDINGS).with_emits(),
    );
    register(env, "clear", native_clear, DRAW);
    register(env, "draw_rect", native_draw_rect, DRAW);
    register(env, "draw_rect_rounded", native_draw_rect_rounded, DRAW);
    register(env, "draw_rect_outline", native_draw_rect_outline, DRAW);
    register(
        env,
        "draw_rect_rounded_outline",
        native_draw_rect_rounded_outline,
        DRAW,
    );
    register(env, "draw_rect_gradient", native_draw_rect_gradient, DRAW);
    register(
        env,
        "draw_rect_gradient_rounded",
        native_draw_rect_gradient_rounded,
        DRAW,
    );
    register(env, "draw_circle_gradient", native_draw_circle_gradient, DRAW);
    register(env, "draw_shadow", native_draw_shadow, DRAW);
    register(env, "draw_line", native_draw_line, DRAW);
    register(env, "draw_polyline", native_draw_polyline, DRAW);
    register(env, "draw_circle", native_draw_circle, DRAW);
    register(env, "draw_circle_outline", native_draw_circle_outline, DRAW);
    register(env, "draw_ellipse", native_draw_ellipse, DRAW);
    register(env, "draw_ellipse_outline", native_draw_ellipse_outline, DRAW);
    register(env, "fill_arc", native_fill_arc, DRAW);
    register(env, "fill_triangle", native_fill_triangle, DRAW);
    register(env, "fill_poly", native_fill_poly, DRAW);
    register(env, "fill_polygon", native_fill_polygon, DRAW);
    register(env, "fill_fan", native_fill_fan, DRAW);
    register(env, "draw_text", native_draw_text, DRAW);
    register(env, "clip", native_clip, DRAW);
    register(env, "clip_none", native_clip_none, DRAW);
    register(env, "clip_push", native_clip_push, DRAW);
    register(env, "clip_pop", native_clip_pop, DRAW);
    // Draw layers, retained layers and batches (`crate::compose`).
    crate::compose::register_compose(env);
    register(env, "text_width", native_text_width, MEASURES_TEXT);
    register(env, "text_advance", native_text_advance, MEASURES_TEXT);
    // The other axis, and the fitting that needs both. `text_width` answers
    // how wide a run is; `text_metrics` answers where its ink sits relative to
    // the `y` a script hands `draw_text`, which is what vertical centring has
    // always had to guess. `text_wrap` / `text_ellipsize` / `text_index_at`
    // are the walks over the advance table a script would otherwise write as a
    // `text_width` call per character, per frame.
    register(env, "text_metrics", native_text_metrics, MEASURES_TEXT);
    register(env, "text_wrap", native_text_wrap, MEASURES_TEXT);
    register(env, "text_ellipsize", native_text_ellipsize, MEASURES_TEXT);
    register(env, "text_index_at", native_text_index_at, MEASURES_TEXT);
    // `font(name)` resolves the name against the host's font source, which is
    // attached once at startup: a pure function of its argument for the life
    // of the process. `fonts()` lists that source, and says so as a host read.
    // Pure, and deliberately not `CONST`: the answer is the host's font
    // provider's, so the same name resolves differently on another host (or
    // after the provider is swapped), and a static value must not keep it.
    register(env, "font", native_font, NativeEffects::PURE);
    register(
        env,
        "fonts",
        native_fonts,
        NativeEffects::reads(InputClasses::HOST_DATA),
    );
    // The layer natives are part of the standard set: the `ui` prelude's
    // `layer` / `snapshot` / `draw_material` helpers name them at module load,
    // so a host that left them out would fail to load the prelude at all. A
    // host with no render targets simply ignores the commands (a canvas it
    // never made draws nothing), which is the degradation the prelude is
    // written against — see `draw_material`.
    register_canvas(env);
    // Last, so every native above keeps the id it has always had. On a host
    // without sub-pixel commands it only checks its argument: every
    // coordinate is whole pixels there whatever the script asks for.
    register(env, "pixel_snap", native_pixel_snap, DRAW);
}

/// How a host wants the draw natives: what [`register_draw_with`] takes.
/// The default is what [`register_draw`] registers. Construct it with
/// `..Default::default()`, so a field added later does not break the call.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DrawOptions {
    /// Keep fractional coordinates. The geometry natives (positions, sizes,
    /// radii, stroke widths) put a script's number into the buffer as it is
    /// rather than truncating it, `pixel_snap` takes effect, and the host
    /// drains with [`take_frame_commands`] to get [`SubCommand`]s.
    ///
    /// [`take_draw_commands`] and every other whole-pixel drain still work on
    /// such an env and return exactly what they return on a default one.
    pub subpixel: bool,
}

/// [`register_draw`] with [`DrawOptions`]. With the defaults it *is*
/// `register_draw`: the same natives, the same ids, the same raw buffer.
///
/// It registers the canvas natives too; a host must not call
/// [`register_canvas`] after it, which would put the whole-pixel
/// `draw_canvas` back.
pub fn register_draw_with(env: &mut Env, options: DrawOptions) {
    register_draw(env);
    if options.subpixel {
        crate::subpixel::register_subpixel(env);
    }
}

/// `pixel_snap(on)` on a host without sub-pixel commands: nothing to do
/// (every coordinate is already whole pixels), but the argument is checked
/// the same as everywhere, so a script that is wrong on one host is wrong on
/// all of them.
fn native_pixel_snap(state: &mut PetalCxt) -> NativeResult {
    let on = state.get_value(1)?;
    crate::subpixel::PixelSnap::from_arg(&on)?;
    state.push_nil();
    Ok(1)
}

/// Register the offscreen-canvas natives (`create_canvas`, `draw_to`,
/// `draw_to_screen`, `draw_canvas`, `snapshot_to`, `blur_canvas`). Included
/// in [`register_draw`]; kept public for a host that composes its own set.
/// A host that handles the canvas commands must call [`reset_canvas_ids`]
/// before each frame so ids stay stable.
///
/// `create_canvas` and the two `draw_to`s advance the canvas counters as
/// well as emitting, which no replay reproduces: a scope that opens a layer
/// is never memoized.
pub fn register_canvas(env: &mut Env) {
    // Their effect is the context's canvas counters: contained, so a
    // speculative run (`petal::dm::spec`) draws the layers as a live one.
    register(env, "create_canvas", native_create_canvas, DRAW.with_effect().contained());
    register(env, "draw_to", native_draw_to, DRAW.with_effect().contained());
    register(env, "draw_to_screen", native_draw_to_screen, DRAW.with_effect().contained());
    register(env, "draw_canvas", native_draw_canvas, DRAW);
    register(env, "snapshot_to", native_snapshot_to, DRAW);
    register(env, "blur_canvas", native_blur_canvas, DRAW);
}

/// Binding holding the sizes of the images the host has ready: a record of
/// `{w, h}` records keyed by source. What `image_size` and `image_load`
/// answer from.
pub const SYM_IMAGE_SIZES: &str = "image_sizes";

/// Output buffer `image_load` pushes the sources a script asked for into.
pub const IMAGE_REQUESTS_BUFFER: &str = "image_requests";

/// Publish the images the host has ready, with their pixel sizes. Replaces
/// the previous set; call it when an image finishes loading (the script
/// re-runs if it asked about one).
pub fn bind_image_sizes(env: &mut Env, images: &[(&str, u32, u32)]) {
    let mut record: petal::heap::RecordMap = petal::heap::record_map_with_capacity(images.len());
    for (source, w, h) in images {
        let mut size: petal::heap::RecordMap = petal::heap::record_map_with_capacity(2);
        size.insert("w".to_string(), Value::Int(*w as i64));
        size.insert("h".to_string(), Value::Int(*h as i64));
        let id = env.heap_mut().alloc_map(size);
        record.insert((*source).to_string(), Value::Map(id));
    }
    let id = env.heap_mut().alloc_map(record);
    let sym = env.intern_symbol(SYM_IMAGE_SIZES);
    env.set_binding(sym, Value::Map(id));
}

/// Drain the sources scripts asked for with `image_load` since the last
/// call, each once, in the order first asked.
pub fn take_image_requests(env: &mut Env) -> Vec<String> {
    let sym = env.intern_symbol(IMAGE_REQUESTS_BUFFER);
    let mut out: Vec<String> = Vec::new();
    for v in env.take_output_buffer(sym) {
        if let Value::String(id) = v {
            let s = env.heap().get_string(id).to_string();
            if !out.contains(&s) {
                out.push(s);
            }
        }
    }
    out
}

/// Requests a host that never calls [`take_image_requests`] may leave
/// queued before they are dropped.
const MAX_IMAGE_REQUESTS: usize = 1024;

/// Drop the queued `image_load` requests once nobody is draining them. A
/// script asks again on every frame it is still waiting, so nothing is lost
/// to a host that starts draining later. Called by `bind_input`.
pub(crate) fn cap_image_requests(env: &mut Env) {
    let sym = env.intern_symbol(IMAGE_REQUESTS_BUFFER);
    if env.output_buffer(sym).len() > MAX_IMAGE_REQUESTS {
        env.clear_output_buffer(sym);
    }
}

fn image_size_value(state: &mut PetalCxt, source: &str) -> Value {
    match state.binding_named(SYM_IMAGE_SIZES) {
        Value::Map(id) => match state.heap().get_map(id).get(source) {
            Some(v @ Value::Map(_)) => *v,
            _ => Value::Nil,
        },
        _ => Value::Nil,
    }
}

/// `image_size(source)` → `{w, h}` in pixels, or `nil` while the host does
/// not have the image.
fn native_image_size(state: &mut PetalCxt) -> NativeResult {
    let source = state.get_string(1)?;
    let v = image_size_value(state, &source);
    state.push_value(v);
    Ok(1)
}

/// `image_load(source)` → whether the host has the image ready. Asking is
/// also the request: the source goes into [`IMAGE_REQUESTS_BUFFER`] for the
/// host to load, so a script can call this every frame until it says yes.
fn native_image_load(state: &mut PetalCxt) -> NativeResult {
    let source = state.get_string(1)?;
    let ready = !matches!(image_size_value(state, &source), Value::Nil);
    if !ready {
        let v = Value::String(state.heap_mut().alloc_string(source));
        let sym = state.intern_symbol(IMAGE_REQUESTS_BUFFER);
        state.push_output(sym, v);
    }
    state.push_bool(ready);
    Ok(1)
}

/// Emit a draw command into the `draw_commands` output buffer.
pub fn emit_draw(state: &mut PetalCxt, tag: &str, data: Vec<Value>) {
    let sym = state.intern_symbol(DRAW_COMMANDS_SYMBOL);
    state.emit(sym, tag, data);
}

/// Collect the first `n` arguments (1-indexed) as integer `Value`s — the
/// common shape for draw commands whose arguments are all numbers.
fn int_args(state: &PetalCxt, n: usize) -> Result<Vec<Value>, String> {
    (1..=n).map(|i| state.get_int(i).map(Value::Int)).collect()
}

/// Read an optional 1-indexed integer arg, or `default` if the caller omitted
/// it — how the draw natives accept trailing alpha / width without breaking
/// callers that use the short (opaque, hairline) form.
pub(crate) fn opt_int(state: &PetalCxt, index: usize, default: i64) -> Result<i64, String> {
    if state.arg_count() >= index {
        state.get_int(index)
    } else {
        Ok(default)
    }
}

/// `clear(r, g, b)` or `clear(c)` — fill the drawable with one colour. The
/// one-argument form takes what `draw_rect` does: a `{r, g, b}` record (a hex
/// literal) or a packed `0xRRGGBB` int. Either way the host sees the same
/// three-channel command.
fn native_clear(state: &mut PetalCxt) -> NativeResult {
    let args = match state.arg_count() {
        1 => color_arg(state, 1, "clear")?.to_vec(),
        3 => int_args(state, 3)?,
        n => return Err(format!("clear() takes (c) or (r, g, b); got {n} arguments")),
    };
    emit_draw(state, "clear", args);
    state.push_nil();
    Ok(1)
}

// `draw_rect(x, y, w, h, r, g, b, [a])` — trailing alpha is optional (opaque).
/// `draw_image(source, x, y, w, h, [alpha], [radius], [tint], [sx, sy, sw,
/// sh], [slice_l, slice_t, slice_r, slice_b])` — draw a host-resolved bitmap,
/// optionally with rounded corners (an avatar, a card thumbnail), multiplied
/// by a tint colour, taken from a sub-rect of the image (an atlas cell), and
/// nine-sliced. See [`DrawCommand::Image`].
fn native_draw_image(state: &mut PetalCxt) -> NativeResult {
    let source = state.get_string(1)?;
    let source = Value::String(state.heap_mut().alloc_string(source));
    let mut args = vec![source];
    for index in 2..=5 {
        args.push(Value::Int(state.get_int(index)?));
    }
    args.push(Value::Int(opt_int(state, 6, 255)?));
    args.push(Value::Int(opt_int(state, 7, 0)?)); // radius
    // The extended tail (args 8–16) is optional: the call dispatches on its
    // argument count. (Said here, not only in `image_tail`, so
    // tools/extract-stdlib.ts still documents draw_image as variadic.)
    if state.arg_count() >= 8 {
        image_tail(state, &mut args)?;
    }
    emit_draw(state, "image", args);
    state.push_nil();
    Ok(1)
}

/// `draw_image`'s extended tail, args 8–16: tint, source rect, nine-slice
/// insets. Nothing is appended for a plain call, so it emits the 7-arg
/// command it always has.
pub(crate) fn image_tail(state: &mut PetalCxt, args: &mut Vec<Value>) -> Result<(), String> {
    let n = state.arg_count();
    if n >= 8 {
        // tint: a colour, or nil for none.
        args.push(match state.get_value(8)? {
            Value::Nil => Value::Nil,
            _ => {
                let [r, g, b] = color_arg(state, 8, "draw_image")?;
                let mut c: petal::heap::RecordMap = petal::heap::record_map_with_capacity(3);
                c.insert("r".to_string(), r);
                c.insert("g".to_string(), g);
                c.insert("b".to_string(), b);
                Value::Map(state.heap_mut().alloc_map(c))
            }
        });
        // sx, sy, sw, sh, then slice l, t, r, b — all optional, 0 when absent.
        for index in 9..=16 {
            args.push(Value::Int(opt_int(state, index, 0)?));
        }
    }
    Ok(())
}

/// `draw_rect` in its three shapes, told apart by the argument count alone:
///
/// - `(x, y, w, h, r, g, b, [a])` — flat,
/// - `(x, y, w, h, c, [a])` — flat coordinates and a colour,
/// - `(rect, c, [a])` — a rect record and a colour.
///
/// A colour is a `{r, g, b}` record or a packed `0xRRGGBB` int. All three are
/// this one native, so the commonest draw call in any UI costs no Petal
/// instructions beyond the call itself.
fn native_draw_rect(state: &mut PetalCxt) -> NativeResult {
    let n = state.arg_count();
    let args = if n >= 7 {
        let mut args = int_args(state, 7)?;
        args.push(Value::Int(opt_int(state, 8, 255)?)); // a
        args
    } else if n >= 5 {
        let mut args = int_args(state, 4)?;
        args.extend(color_arg(state, 5, "draw_rect")?);
        args.push(Value::Int(opt_int(state, 6, 255)?));
        args
    } else if n >= 2 {
        let mut args = rect_arg(state, 1, "draw_rect")?.to_vec();
        args.extend(color_arg(state, 2, "draw_rect")?);
        args.push(Value::Int(opt_int(state, 3, 255)?));
        args
    } else {
        return Err(format!(
            "draw_rect() takes (rect, c, [a]), (x, y, w, h, c, [a]) or (x, y, w, h, r, g, b, [a]); got {n} arguments"
        ));
    };
    emit_draw(state, "rect", args);
    state.push_nil();
    Ok(1)
}

// `draw_rect_rounded(x, y, w, h, radius, r, g, b, [a])`. Emits a `rect` with a
// corner radius — the same extended variant, so hosts without rounded support
// still draw a square rect.
fn native_draw_rect_rounded(state: &mut PetalCxt) -> NativeResult {
    let x = state.get_int(1)?;
    let y = state.get_int(2)?;
    let w = state.get_int(3)?;
    let h = state.get_int(4)?;
    let radius = state.get_int(5)?;
    let r = state.get_int(6)?;
    let g = state.get_int(7)?;
    let b = state.get_int(8)?;
    let a = opt_int(state, 9, 255)?;
    emit_draw(
        state,
        "rect",
        vec![
            Value::Int(x),
            Value::Int(y),
            Value::Int(w),
            Value::Int(h),
            Value::Int(r),
            Value::Int(g),
            Value::Int(b),
            Value::Int(a),
            Value::Int(radius),
        ],
    );
    state.push_nil();
    Ok(1)
}

// `draw_rect_outline(x, y, w, h, r, g, b, [a], [width])`.
fn native_draw_rect_outline(state: &mut PetalCxt) -> NativeResult {
    let mut args = int_args(state, 7)?;
    args.push(Value::Int(opt_int(state, 8, 255)?)); // a
    args.push(Value::Int(opt_int(state, 9, 1)?)); // width
    args.push(Value::Int(0)); // radius: square corners
    emit_draw(state, "rect_outline", args);
    state.push_nil();
    Ok(1)
}

/// `draw_rect_rounded_outline(x, y, w, h, radius, r, g, b, [a], [width])` —
/// the stroked sibling of `draw_rect_rounded`. Emits the same `rect_outline`
/// command with a corner radius, so a host that only draws square outlines
/// still draws the frame (rather than nothing).
fn native_draw_rect_rounded_outline(state: &mut PetalCxt) -> NativeResult {
    let x = state.get_int(1)?;
    let y = state.get_int(2)?;
    let w = state.get_int(3)?;
    let h = state.get_int(4)?;
    let radius = state.get_int(5)?;
    let r = state.get_int(6)?;
    let g = state.get_int(7)?;
    let b = state.get_int(8)?;
    let a = opt_int(state, 9, 255)?;
    let width = opt_int(state, 10, 1)?;
    emit_draw(
        state,
        "rect_outline",
        vec![
            Value::Int(x),
            Value::Int(y),
            Value::Int(w),
            Value::Int(h),
            Value::Int(r),
            Value::Int(g),
            Value::Int(b),
            Value::Int(a),
            Value::Int(width),
            Value::Int(radius),
        ],
    );
    state.push_nil();
    Ok(1)
}

/// Build the flat `rect_gradient` arg list. Shared by the square and rounded
/// natives so the two can never drift in field order.
#[allow(clippy::too_many_arguments)]
fn rect_gradient_args(
    x: i64,
    y: i64,
    w: i64,
    h: i64,
    radius: i64,
    c0: [i64; 4],
    c1: [i64; 4],
    angle: f64,
) -> Vec<Value> {
    vec![
        Value::Int(x),
        Value::Int(y),
        Value::Int(w),
        Value::Int(h),
        Value::Int(radius),
        Value::Int(c0[0]),
        Value::Int(c0[1]),
        Value::Int(c0[2]),
        Value::Int(c0[3]),
        Value::Int(c1[0]),
        Value::Int(c1[1]),
        Value::Int(c1[2]),
        Value::Int(c1[3]),
        Value::Float(angle),
    ]
}

/// Read the two gradient stops (`r0 g0 b0 a0 r1 g1 b1 a1`) starting at
/// 1-indexed argument `first`.
pub(crate) fn gradient_stops(state: &PetalCxt, first: usize) -> Result<([i64; 4], [i64; 4]), String> {
    let stop = |i: usize| -> Result<[i64; 4], String> {
        Ok([
            state.get_int(i)?,
            state.get_int(i + 1)?,
            state.get_int(i + 2)?,
            state.get_int(i + 3)?,
        ])
    };
    Ok((stop(first)?, stop(first + 4)?))
}

/// `draw_rect_gradient(x, y, w, h, r0, g0, b0, a0, r1, g1, b1, a1, angle)` —
/// a rect filled with a linear gradient along `angle` (radians, clockwise from
/// +x, screen y-down). Both stops carry an alpha, so the fade-to-transparent
/// scrim under a caption is one command.
fn native_draw_rect_gradient(state: &mut PetalCxt) -> NativeResult {
    let x = state.get_int(1)?;
    let y = state.get_int(2)?;
    let w = state.get_int(3)?;
    let h = state.get_int(4)?;
    let (c0, c1) = gradient_stops(state, 5)?;
    let angle = get_num(state, 13, "draw_rect_gradient")?;
    let args = rect_gradient_args(x, y, w, h, 0, c0, c1, angle);
    emit_draw(state, "rect_gradient", args);
    state.push_nil();
    Ok(1)
}

/// `draw_rect_gradient_rounded(x, y, w, h, radius, r0, g0, b0, a0, r1, g1, b1,
/// a1, angle)` — [`native_draw_rect_gradient`] with rounded corners, the same
/// way `draw_rect_rounded` relates to `draw_rect`.
fn native_draw_rect_gradient_rounded(state: &mut PetalCxt) -> NativeResult {
    let x = state.get_int(1)?;
    let y = state.get_int(2)?;
    let w = state.get_int(3)?;
    let h = state.get_int(4)?;
    let radius = state.get_int(5)?;
    let (c0, c1) = gradient_stops(state, 6)?;
    let angle = get_num(state, 14, "draw_rect_gradient_rounded")?;
    let args = rect_gradient_args(x, y, w, h, radius, c0, c1, angle);
    emit_draw(state, "rect_gradient", args);
    state.push_nil();
    Ok(1)
}

/// `draw_circle_gradient(cx, cy, radius, r0, g0, b0, a0, r1, g1, b1, a1)` — a
/// disc shading from the center color to the rim color: the glow, the vignette,
/// the soft spotlight.
fn native_draw_circle_gradient(state: &mut PetalCxt) -> NativeResult {
    let cx = state.get_int(1)?;
    let cy = state.get_int(2)?;
    let radius = state.get_int(3)?;
    let (c0, c1) = gradient_stops(state, 4)?;
    emit_draw(
        state,
        "circle_gradient",
        vec![
            Value::Int(cx),
            Value::Int(cy),
            Value::Int(radius),
            Value::Int(c0[0]),
            Value::Int(c0[1]),
            Value::Int(c0[2]),
            Value::Int(c0[3]),
            Value::Int(c1[0]),
            Value::Int(c1[1]),
            Value::Int(c1[2]),
            Value::Int(c1[3]),
        ],
    );
    state.push_nil();
    Ok(1)
}

/// `draw_shadow(x, y, w, h, radius, blur, spread, dx, dy, r, g, b, [a])` — the
/// CSS box-shadow of the rounded rect (`x`, `y`, `w`, `h`, `radius`). The
/// argument order is CSS's, with the casting shape first.
fn native_draw_shadow(state: &mut PetalCxt) -> NativeResult {
    let x = state.get_int(1)?;
    let y = state.get_int(2)?;
    let w = state.get_int(3)?;
    let h = state.get_int(4)?;
    let radius = state.get_int(5)?;
    let blur = state.get_int(6)?;
    let spread = state.get_int(7)?;
    let dx = state.get_int(8)?;
    let dy = state.get_int(9)?;
    let r = state.get_int(10)?;
    let g = state.get_int(11)?;
    let b = state.get_int(12)?;
    let a = opt_int(state, 13, 255)?;
    emit_draw(
        state,
        "shadow",
        vec![
            Value::Int(x),
            Value::Int(y),
            Value::Int(w),
            Value::Int(h),
            Value::Int(radius),
            Value::Int(blur.max(0)),
            Value::Int(spread),
            Value::Int(dx),
            Value::Int(dy),
            Value::Int(r),
            Value::Int(g),
            Value::Int(b),
            Value::Int(a),
        ],
    );
    state.push_nil();
    Ok(1)
}

// `draw_line(x1, y1, x2, y2, r, g, b, [a], [width])`.
fn native_draw_line(state: &mut PetalCxt) -> NativeResult {
    let mut args = int_args(state, 7)?;
    args.push(Value::Int(opt_int(state, 8, 255)?)); // a
    args.push(Value::Int(opt_int(state, 9, 1)?)); // width
    emit_draw(state, "line", args);
    state.push_nil();
    Ok(1)
}

// `draw_circle(cx, cy, radius, r, g, b, [a])`.
fn native_draw_circle(state: &mut PetalCxt) -> NativeResult {
    let mut args = int_args(state, 6)?;
    args.push(Value::Int(opt_int(state, 7, 255)?)); // a
    emit_draw(state, "circle", args);
    state.push_nil();
    Ok(1)
}

// `draw_circle_outline(cx, cy, radius, r, g, b, [a], [width])` — a hollow
// circle, stroked `width` px inward from `radius`. Emitted as the `rx == ry`
// case of `ellipse_outline` so a host implements one stroked-conic path.
fn native_draw_circle_outline(state: &mut PetalCxt) -> NativeResult {
    let cx = state.get_int(1)?;
    let cy = state.get_int(2)?;
    let radius = state.get_int(3)?;
    // Read r/g/b as named bindings rather than a loop: the stdlib doc
    // extractor recovers a native's signature from `let <name> = state.get_*`
    // bindings, and a loop index leaves it with no name to report.
    let r = state.get_int(4)?;
    let g = state.get_int(5)?;
    let b = state.get_int(6)?;
    let mut args = vec![
        Value::Int(cx),
        Value::Int(cy),
        Value::Int(radius),
        Value::Int(radius),
        Value::Int(r),
        Value::Int(g),
        Value::Int(b),
    ];
    args.push(Value::Int(opt_int(state, 7, 255)?)); // a
    args.push(Value::Int(opt_int(state, 8, 1)?)); // width
    emit_draw(state, "ellipse_outline", args);
    state.push_nil();
    Ok(1)
}

// `draw_ellipse(cx, cy, rx, ry, r, g, b, [a])`.
fn native_draw_ellipse(state: &mut PetalCxt) -> NativeResult {
    let mut args = int_args(state, 7)?;
    args.push(Value::Int(opt_int(state, 8, 255)?)); // a
    emit_draw(state, "ellipse", args);
    state.push_nil();
    Ok(1)
}

// `draw_ellipse_outline(cx, cy, rx, ry, r, g, b, [a], [width])`.
fn native_draw_ellipse_outline(state: &mut PetalCxt) -> NativeResult {
    let mut args = int_args(state, 7)?;
    args.push(Value::Int(opt_int(state, 8, 255)?)); // a
    args.push(Value::Int(opt_int(state, 9, 1)?)); // width
    emit_draw(state, "ellipse_outline", args);
    state.push_nil();
    Ok(1)
}

/// Read a 1-indexed argument as f64 — for the angle/radius args of `fill_arc`,
/// where an int would quantize a sweep to whole radians.
pub(crate) fn get_num(state: &PetalCxt, index: usize, name: &str) -> Result<f64, String> {
    match state.get_value(index)? {
        Value::Int(n) => Ok(n as f64),
        Value::Float(f) => Ok(f),
        other => Err(format!(
            "{name}() arg {index} must be a number, got {}",
            other.type_name()
        )),
    }
}

// `fill_arc(cx, cy, r_in, r_out, a0, a1, r, g, b, [a])` — one annular sector:
// the donut wedge that every pie/gauge chart otherwise hand-rolls as a quad
// fan. Angles are radians, clockwise from +x (screen y-down). `r_in = 0` is a
// solid pie slice; a sweep of `TAU` is a full ring.
fn native_fill_arc(state: &mut PetalCxt) -> NativeResult {
    let cx = state.get_int(1)?;
    let cy = state.get_int(2)?;
    let r_in = get_num(state, 3, "fill_arc")?;
    let r_out = get_num(state, 4, "fill_arc")?;
    let a0 = get_num(state, 5, "fill_arc")?;
    let a1 = get_num(state, 6, "fill_arc")?;
    let r = state.get_int(7)?;
    let g = state.get_int(8)?;
    let b = state.get_int(9)?;
    let a = opt_int(state, 10, 255)?;
    emit_draw(
        state,
        "arc",
        vec![
            Value::Int(cx),
            Value::Int(cy),
            Value::Float(r_in),
            Value::Float(r_out),
            Value::Float(a0),
            Value::Float(a1),
            Value::Int(r),
            Value::Int(g),
            Value::Int(b),
            Value::Int(a),
        ],
    );
    state.push_nil();
    Ok(1)
}

// `fill_triangle(x1, y1, x2, y2, x3, y3, r, g, b, [a])`.
fn native_fill_triangle(state: &mut PetalCxt) -> NativeResult {
    let mut args = int_args(state, 9)?;
    args.push(Value::Int(opt_int(state, 10, 255)?)); // a
    emit_draw(state, "triangle", args);
    state.push_nil();
    Ok(1)
}

/// The `x` and `y` fields of an `{x, y}` point record, or why it is not one.
pub(crate) fn record_point(tag: &str, id: petal::heap::MapId, heap: &Heap) -> Result<(Value, Value), String> {
    let map = heap.get_map(id);
    match (map.get("x"), map.get("y")) {
        (Some(x), Some(y)) => Ok((*x, *y)),
        _ => Err(format!("{tag} record points must have x and y fields")),
    }
}

fn coord_to_i32(v: &Value) -> Result<i32, String> {
    match v {
        Value::Int(n) => Ok(*n as i32),
        Value::Float(f) => Ok(*f as i32),
        _ => Err("fill_poly() point coords must be numbers".to_string()),
    }
}

/// Read a point-list argument, validating it up front (the host re-reads the
/// same list when it decodes the command, so a bad point must be rejected here
/// where the script's own call site is still on the stack). `min` is the
/// smallest point count the shape means anything at.
pub(crate) fn point_list_arg(state: &PetalCxt, index: usize, name: &str, min: usize) -> Result<Value, String> {
    let points_value = state.get_value(index)?;
    let list_id = match points_value {
        Value::List(id) => id,
        other => {
            return Err(format!(
                "{name}() expects a list of points, got {}",
                other.type_name()
            ));
        }
    };

    let elements: Vec<Value> = state.heap().get_list(list_id).to_vec();
    for el in &elements {
        match el {
            Value::Vec2(_) => {}
            Value::List(pid) => {
                let coords = state.heap().get_list(*pid);
                if coords.len() != 2 {
                    return Err(format!(
                        "{name}() list points must have exactly 2 coords [x, y]"
                    ));
                }
                coord_to_i32(&coords[0])?;
                coord_to_i32(&coords[1])?;
            }
            Value::Map(mid) => {
                let (x, y) = record_point(&format!("{name}()"), *mid, state.heap())?;
                coord_to_i32(&x)?;
                coord_to_i32(&y)?;
            }
            other => {
                return Err(format!(
                    "{name}() points must be vec2, [x, y] lists or {{x, y}} records, got {}",
                    other.type_name()
                ));
            }
        }
    }

    if elements.len() < min {
        return Err(format!("{name}() needs at least {min} points"));
    }
    Ok(points_value)
}

fn native_fill_poly(state: &mut PetalCxt) -> NativeResult {
    let points_value = point_list_arg(state, 1, "fill_poly", 3)?;
    let r = state.get_int(2)?;
    let g = state.get_int(3)?;
    let b = state.get_int(4)?;
    let a = opt_int(state, 5, 255)?;

    emit_draw(
        state,
        "poly",
        vec![
            points_value,
            Value::Int(r),
            Value::Int(g),
            Value::Int(b),
            Value::Int(a),
        ],
    );
    state.push_nil();
    Ok(1)
}

/// `fill_polygon(points, r, g, b, [a])` — fill a **simple** polygon, concave
/// allowed. `fill_poly` fans from the first vertex, which only fills a convex
/// outline correctly; this triangulates properly, so a star fills as a star
/// instead of needing to be hand-fanned into triangles by the caller.
fn native_fill_polygon(state: &mut PetalCxt) -> NativeResult {
    let points_value = point_list_arg(state, 1, "fill_polygon", 3)?;
    let r = state.get_int(2)?;
    let g = state.get_int(3)?;
    let b = state.get_int(4)?;
    let a = opt_int(state, 5, 255)?;
    emit_draw(
        state,
        "polygon",
        vec![
            points_value,
            Value::Int(r),
            Value::Int(g),
            Value::Int(b),
            Value::Int(a),
        ],
    );
    state.push_nil();
    Ok(1)
}

/// `fill_fan(cx, cy, points, r, g, b, [a])` — a triangle fan from an explicit
/// center. The cheap star/pie/gauge shape for an outline every vertex of which
/// the center can see; `fill_polygon` is the general case.
fn native_fill_fan(state: &mut PetalCxt) -> NativeResult {
    let cx = state.get_int(1)?;
    let cy = state.get_int(2)?;
    let points_value = point_list_arg(state, 3, "fill_fan", 2)?;
    let r = state.get_int(4)?;
    let g = state.get_int(5)?;
    let b = state.get_int(6)?;
    let a = opt_int(state, 7, 255)?;
    emit_draw(
        state,
        "fan",
        vec![
            Value::Int(cx),
            Value::Int(cy),
            points_value,
            Value::Int(r),
            Value::Int(g),
            Value::Int(b),
            Value::Int(a),
        ],
    );
    state.push_nil();
    Ok(1)
}

/// `draw_polyline(points, r, g, b, [a], [width])` — one stroked open path with
/// round joins and caps. The point of it being a single command rather than N
/// `draw_line` calls is translucency: the whole stroke is composited once, so
/// overlapping segments and joins don't darken where they meet.
///
/// The colour may also be one argument — `draw_polyline(points, c, [a],
/// [width])`, `c` a `{r, g, b}` record or (with at most three arguments) a
/// packed `0xRRGGBB` int. Four arguments with a number second is the flat
/// `(points, r, g, b)`.
fn native_draw_polyline(state: &mut PetalCxt) -> NativeResult {
    let points_value = point_list_arg(state, 1, "draw_polyline", 1)?;
    let n = state.arg_count();
    let one_colour = n < 4 || (n == 4 && matches!(state.get_value(2)?, Value::Map(_)));
    let (rgb, next) = if one_colour {
        (color_arg(state, 2, "draw_polyline")?, 3)
    } else {
        (
            [
                Value::Int(state.get_int(2)?),
                Value::Int(state.get_int(3)?),
                Value::Int(state.get_int(4)?),
            ],
            5,
        )
    };
    let a = opt_int(state, next, 255)?;
    let width = opt_int(state, next + 1, 1)?;
    let [r, g, b] = rgb;
    emit_draw(
        state,
        "polyline",
        vec![points_value, r, g, b, Value::Int(a), Value::Int(width)],
    );
    state.push_nil();
    Ok(1)
}

/// `draw_text(text, x, y, size, r, g, b, [a])` — the flat form every host has
/// always had — or `draw_text(text, x, y, style)`, where `style` is a
/// [`TextStyle`] record naming a face, weight, italic, and letter-spacing.
/// The prelude wraps the styled form as `draw_text(text, pos, style)`.
fn native_draw_text(state: &mut PetalCxt) -> NativeResult {
    let text = state.get_string(1)?;
    let x = state.get_int(2)?;
    let y = state.get_int(3)?;

    let styled = state.arg_count() == 4 && matches!(state.get_value(4)?, Value::Map(_));
    let args = match styled {
        true => {
            let style_value = state.get_value(4)?;
            let style = TextStyle::from_value(state, &style_value)?;
            // `shadow` and `outline` are drawn here, as copies of the run
            // under it, so every host has them and a script draws a string
            // once: the shadow first, then the outline ring, then the text.
            for under in text_decorations(state, &style_value, &style) {
                let (dx, dy, deco) = under;
                let args = deco.emit_args(state, text.clone(), x + dx, y + dy);
                emit_draw(state, "text", args);
            }
            style.emit_args(state, text, x, y)
        }
        false => {
            let style = TextStyle {
                size: state.get_int(4)?,
                r: state.get_int(5)? as u8,
                g: state.get_int(6)? as u8,
                b: state.get_int(7)? as u8,
                a: opt_int(state, 8, 255)? as u8,
                ..TextStyle::default()
            };
            style.emit_args(state, text, x, y)
        }
    };
    emit_draw(state, "text", args);
    state.push_nil();
    Ok(1)
}

/// The copies of a styled run drawn under it: `(dx, dy, style)` for the
/// style's `shadow` and `outline`, in draw order.
///
/// - `shadow: true`, or `{dx, dy, color, a}` — one copy offset by
///   (`dx`, `dy`) (default 1, 1), black at alpha 160 unless said otherwise.
/// - `outline: true`, a colour, or `{color, width, a}` — copies offset to the
///   eight neighbours at `width` px (default 1), black unless said otherwise.
///
/// A decoration's alpha is scaled by the text's own, so a fading label takes
/// its shadow with it.
pub(crate) fn text_decorations(
    state: &PetalCxt,
    style_value: &Value,
    style: &TextStyle,
) -> Vec<(i64, i64, TextStyle)> {
    let Value::Map(id) = style_value else {
        return Vec::new();
    };
    let heap = state.heap();
    let fields = heap.get_map(*id);
    let mut out = Vec::new();
    let scale = |a: i64| -> u8 { (a.clamp(0, 255) * style.a as i64 / 255) as u8 };
    // A decoration spec → (the record's fields if it is one, its colour).
    let spec = |v: &Value| -> Option<(Option<petal::heap::MapId>, (u8, u8, u8))> {
        match v {
            Value::Bool(true) => Some((None, (0, 0, 0))),
            Value::Map(mid) => {
                let m = heap.get_map(*mid);
                if m.get("r").is_some() {
                    // A bare colour record.
                    color_of(v, heap).map(|(r, g, b, _)| (None, (r, g, b)))
                } else {
                    let c = m
                        .get("color")
                        .and_then(|c| color_of(c, heap))
                        .map_or((0, 0, 0), |(r, g, b, _)| (r, g, b));
                    Some((Some(*mid), c))
                }
            }
            Value::Int(_) => color_of(v, heap).map(|(r, g, b, _)| (None, (r, g, b))),
            _ => None,
        }
    };
    let field = |mid: Option<petal::heap::MapId>, name: &str, default: i64| -> i64 {
        mid.and_then(|m| heap.get_map(m).get(name).and_then(num_as_i64))
            .unwrap_or(default)
    };
    if let Some((mid, (r, g, b))) = fields.get("shadow").and_then(&spec) {
        let deco = TextStyle {
            r,
            g,
            b,
            a: scale(field(mid, "a", 160)),
            ..style.clone()
        };
        out.push((field(mid, "dx", 1), field(mid, "dy", 1), deco));
    }
    if let Some((mid, (r, g, b))) = fields.get("outline").and_then(&spec) {
        let w = field(mid, "width", 1).max(1);
        let deco = TextStyle {
            r,
            g,
            b,
            a: scale(field(mid, "a", 255)),
            ..style.clone()
        };
        for (dx, dy) in [
            (-w, -w),
            (0, -w),
            (w, -w),
            (-w, 0),
            (w, 0),
            (-w, w),
            (0, w),
            (w, w),
        ] {
            out.push((dx, dy, deco.clone()));
        }
    }
    out
}

/// `clip(x, y, w, h, [radius])` — *replace* the active clip. `clip_none`
/// clears it.
fn native_clip(state: &mut PetalCxt) -> NativeResult {
    let mut args = int_args(state, 4)?;
    args.push(Value::Int(opt_int(state, 5, 0)?)); // radius
    emit_draw(state, "clip", args);
    state.push_nil();
    Ok(1)
}

fn native_clip_none(state: &mut PetalCxt) -> NativeResult {
    emit_draw(state, "clip_none", vec![]);
    state.push_nil();
    Ok(1)
}

/// `clip_push(x, y, w, h, [radius])` — clip *inside* the enclosing clip
/// (intersected with it), restored by `clip_pop()`. The composable form: a
/// widget that clips its own contents no longer has to know, or destroy, the
/// clip its caller set.
///
/// With a sixth argument — the clip already in force, as the prelude tracks
/// it (`nil` or an `{x, y, w, h, prev}` record) — it returns the new clip in
/// that shape: the intersection, with `prev` pointing at the one it replaced
/// (and the clip as asked for in `ox, oy, ow, oh, radius`).
/// That is how the prelude knows the clip without a native having to keep
/// one (see `crate::hit`); a plain five-argument call returns `nil` as ever.
fn native_clip_push(state: &mut PetalCxt) -> NativeResult {
    let mut args = int_args(state, 4)?;
    args.push(Value::Int(opt_int(state, 5, 0)?)); // radius
    let tracked = state.arg_count() >= 6;
    let result = if tracked {
        let prev = state.get_value(6)?;
        let (mut x0, mut y0) = (state.get_float(1)?, state.get_float(2)?);
        let (mut x1, mut y1) = (x0 + state.get_float(3)?, y0 + state.get_float(4)?);
        if let Value::Map(id) = prev {
            let map = state.heap().get_map(id);
            let f = |name: &str| map.get(name).and_then(num_as_f64).unwrap_or(0.0);
            let (px, py, pw, ph) = (f("x"), f("y"), f("w"), f("h"));
            x0 = x0.max(px);
            y0 = y0.max(py);
            x1 = x1.min(px + pw);
            y1 = y1.min(py + ph);
        }
        let mut map: petal::heap::RecordMap = petal::heap::record_map_with_capacity(11);
        map.insert("x".to_string(), Value::Float(x0));
        map.insert("y".to_string(), Value::Float(y0));
        map.insert("w".to_string(), Value::Float((x1 - x0).max(0.0)));
        map.insert("h".to_string(), Value::Float((y1 - y0).max(0.0)));
        map.insert("prev".to_string(), prev);
        // The clip as it was asked for, so the prelude can lift it and put
        // it back (`ui_overlay`).
        map.insert("ox".to_string(), args[0]);
        map.insert("oy".to_string(), args[1]);
        map.insert("ow".to_string(), args[2]);
        map.insert("oh".to_string(), args[3]);
        map.insert("radius".to_string(), args[4]);
        map.insert("base".to_string(), Value::Bool(false));
        Some(Value::Map(state.heap_mut().alloc_map(map)))
    } else {
        None
    };
    emit_draw(state, "clip_push", args);
    match result {
        Some(v) => state.push_value(v),
        None => state.push_nil(),
    }
    Ok(1)
}

fn native_clip_pop(state: &mut PetalCxt) -> NativeResult {
    emit_draw(state, "clip_pop", vec![]);
    state.push_nil();
    Ok(1)
}

fn native_create_canvas(state: &mut PetalCxt) -> NativeResult {
    let w = state.get_int(1)?;
    let h = state.get_int(2)?;
    let sym = state.intern_symbol(CANVAS_ID_COUNTER);
    let id = state.next_counter(sym) as i64;
    emit_draw(
        state,
        "create_canvas",
        vec![Value::Int(id), Value::Int(w), Value::Int(h)],
    );
    state.push_int(id);
    Ok(1)
}

/// Switch the active target to `id` and return the target it replaced: the
/// value a caller hands back to `draw_to` when it is done, so layers nest
/// without a stack anyone has to keep.
fn switch_target(state: &mut PetalCxt, id: i64) -> NativeResult {
    let sym = state.intern_symbol(CANVAS_TARGET);
    let prev = state.peek_counter(sym) as i64;
    state.set_counter(sym, id.max(0) as u64);
    emit_draw(state, "set_target", vec![Value::Int(id)]);
    state.push_int(prev);
    Ok(1)
}

/// `draw_to(id)` — redirect drawing into canvas `id` (0 = the screen).
/// Returns the previously active target.
fn native_draw_to(state: &mut PetalCxt) -> NativeResult {
    let id = state.get_int(1)?;
    switch_target(state, id)
}

/// `draw_to_screen()` — `draw_to(0)`; returns the previously active target.
fn native_draw_to_screen(state: &mut PetalCxt) -> NativeResult {
    switch_target(state, 0)
}

/// `draw_canvas(id, x, y, [a, [w, h]])` — composite a canvas onto the
/// current target at opacity `a` (0–255), scaled into `w`×`h` when both are
/// given (0 = natural size).
fn native_draw_canvas(state: &mut PetalCxt) -> NativeResult {
    let mut args = int_args(state, 3)?;
    args.push(Value::Int(opt_int(state, 4, 255)?));
    args.push(Value::Int(opt_int(state, 5, 0)?));
    args.push(Value::Int(opt_int(state, 6, 0)?));
    emit_draw(state, "draw_canvas", args);
    state.push_nil();
    Ok(1)
}

/// `snapshot_to(id, x, y)` — copy the current target's pixels under the
/// canvas-sized rect at (`x`, `y`) into canvas `id`.
fn native_snapshot_to(state: &mut PetalCxt) -> NativeResult {
    let args = int_args(state, 3)?;
    emit_draw(state, "snapshot", args);
    state.push_nil();
    Ok(1)
}

/// `blur_canvas(id, radius)` — Gaussian-blur canvas `id` in place.
fn native_blur_canvas(state: &mut PetalCxt) -> NativeResult {
    let id = state.get_int(1)?;
    let radius = get_num(state, 2, "blur_canvas")?.max(0.0).round() as i64;
    emit_draw(
        state,
        "blur_canvas",
        vec![Value::Int(id), Value::Int(radius)],
    );
    state.push_nil();
    Ok(1)
}

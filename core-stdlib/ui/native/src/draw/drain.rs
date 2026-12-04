//! Host-side: draining and clearing the per-frame draw buffer.

use super::*;

// ── Host-side: drain / clear ──────────────────────────────────────────────

/// A drained buffer, decoded: the commands that decoded, the raw value each
/// came from, the [`PixelSnap`] mode in force where it was emitted, and its
/// index in the raw buffer. `pixel_snap` markers are consumed here, before
/// decoding, so they never become a [`DrawCommand::Host`]; dropping them (and
/// any command that fails to decode) never shifts an index, because each kept
/// command carries its own raw index.
pub(crate) struct Drained {
    pub cmds: Vec<DrawCommand>,
    pub values: Vec<Value>,
    pub snaps: Vec<PixelSnap>,
    pub at: Vec<usize>,
}

pub(crate) fn decode_buffer(values: &[Value], heap: &Heap) -> Drained {
    let mut d = Drained {
        cmds: Vec::with_capacity(values.len()),
        values: Vec::with_capacity(values.len()),
        snaps: Vec::new(),
        at: Vec::with_capacity(values.len()),
    };
    // A frame starts at the default mode; only a subpixel host's
    // `pixel_snap` emits a marker, so `snaps` stays all-default otherwise.
    let mut snap = PixelSnap::default();
    for (i, v) in values.iter().enumerate() {
        if let Some(mode) = crate::subpixel::snap_marker(v, heap) {
            snap = mode;
            continue;
        }
        match DrawCommand::from_value(v, heap) {
            Ok(cmd) => {
                d.cmds.push(cmd);
                d.values.push(*v);
                d.snaps.push(snap);
                d.at.push(i);
            }
            Err(e) => eprintln!("[petal-ui draw] {}", e),
        }
    }
    d
}

/// Drain the `draw_commands` output buffer and decode it into a renderable
/// command list. Malformed commands are skipped (logged to stderr).
///
/// Every coordinate is whole pixels: on a host registered with
/// [`DrawOptions::subpixel`], a fractional coordinate is truncated here,
/// exactly as the natives of a host without it truncate it. Such a host
/// drains with [`take_frame_commands`] instead.
pub fn take_draw_commands(env: &mut Env) -> Vec<DrawCommand> {
    let sym = env.intern_symbol(DRAW_COMMANDS_SYMBOL);
    let values = env.take_output_buffer(sym);
    let d = decode_buffer(&values, env.heap());
    // Layers sorted, retained layers resolved, batches lowered — whatever
    // this host did not ask to handle itself (see `crate::compose`).
    crate::compose::compose_items(env, None, d.cmds, d.values, &d.snaps)
        .into_iter()
        .map(|item| item.cmd)
        .collect()
}

/// [`take_draw_commands`], but each command paired with the call chain that drew
/// it — the source attribution behind hit-testing a rendered scene back to the
/// code that produced it.
///
/// The chain is empty for any command the runtime could not attribute, and for
/// *every* command unless the host turned tracing on first
/// (`env.enable_emit_trace(true)`); this is a drain, not a switch, so a host that
/// forgets gets an untraced list rather than an error.
///
/// It is a chain rather than a single site because most `draw_*` names in the
/// `ui` prelude are Petal functions wrapping the natives — so the innermost call
/// site is prelude code, not the sketch. Pick the frame you want with
/// [`petal::provenance::pick_frame`], then resolve it with
/// [`petal::provenance::CallSite`]. Resolve against the program that was
/// *running* when the frame drew: an id survives neither a recompile nor a hot
/// reload, which is why `CallSite::resolve` rejects an out-of-range id rather
/// than guessing.
pub fn take_draw_commands_traced(env: &mut Env) -> Vec<(DrawCommand, EmitSite)> {
    let sym = env.intern_symbol(DRAW_COMMANDS_SYMBOL);
    let values = env.take_output_buffer(sym);
    let mut origins = env.take_output_origins(sym);
    let d = decode_buffer(&values, env.heap());
    // Index into `origins` by each command's raw index rather than zipping: a
    // command that fails to decode, or a `pixel_snap` marker, is skipped, and
    // zipping would silently shift every later command's attribution onto
    // the wrong call site.
    let sites = take_sites(&mut origins, &d.at);
    // A command the drain made (a retained layer's content, a lowered batch)
    // is attributed to the command it came from.
    crate::compose::compose_items(env, None, d.cmds, d.values, &d.snaps)
        .into_iter()
        .map(|item| (item.cmd, site_of(&sites, item.from)))
        .collect()
}

/// The emit site of each kept command, by its raw index.
pub(crate) fn take_sites(origins: &mut [EmitSite], at: &[usize]) -> Vec<EmitSite> {
    at.iter()
        .map(|&i| origins.get_mut(i).map(std::mem::take).unwrap_or_default())
        .collect()
}

pub(crate) fn site_of(sites: &[EmitSite], from: Option<usize>) -> EmitSite {
    from.and_then(|i| sites.get(i).cloned()).unwrap_or_default()
}

/// Discard any buffered draw commands (defensive clear at the top of a frame).
pub fn clear_draw_commands(env: &mut Env) {
    let sym = env.intern_symbol(DRAW_COMMANDS_SYMBOL);
    env.clear_output_buffer(sym);
}

/// [`take_draw_commands`] for a *forked* stack: a fork's draw commands — and
/// the heap objects (string tags, list args) they reference — live in the
/// fork's context, so both the drain and the decode target `stack_id`'s heap.
pub fn take_draw_commands_for(env: &mut Env, stack_id: StackKey) -> Vec<DrawCommand> {
    let sym = env.intern_symbol(DRAW_COMMANDS_SYMBOL);
    let values = env.take_output_buffer_for(stack_id, sym);
    let d = match env.heap_for(stack_id) {
        Some(heap) => decode_buffer(&values, heap),
        None => return Vec::new(),
    };
    crate::compose::compose_items(env, Some(stack_id), d.cmds, d.values, &d.snaps)
        .into_iter()
        .map(|item| item.cmd)
        .collect()
}

/// Reset the per-frame offscreen-canvas id counter so `create_canvas` hands
/// out stable ids each frame. Call before each run (only needed with
/// [`register_canvas`]).
pub fn reset_canvas_ids(env: &mut Env) {
    let c = env.intern_symbol(CANVAS_ID_COUNTER);
    env.reset_counter(c, 1);
    // A frame starts on the framebuffer whatever the last one ended on — a
    // script that errored mid-layer must not leave the next frame drawing
    // into a canvas that no longer exists.
    let t = env.intern_symbol(CANVAS_TARGET);
    env.reset_counter(t, 0);
}

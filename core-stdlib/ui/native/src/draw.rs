//! Layer 2: the standard draw-command vocabulary.
//!
//! Draw natives don't render — they `emit` a tagged command into the
//! `draw_commands` output buffer; the host drains it after the run with
//! [`take_draw_commands`] and rasterizes. The vocabulary is a shared default,
//! not a ceiling:
//!
//! - Hosts may ignore commands they don't support (e.g. a host without
//!   offscreen render targets skips the canvas ops — which is why
//!   [`register_canvas`] is separate from [`register_draw`]). A host that
//!   *does* have render targets gets the whole layer model: canvases are
//!   drawn into ([`DrawCommand::SetTarget`]), read back from what is already
//!   painted ([`DrawCommand::Snapshot`]), filtered in place
//!   ([`DrawCommand::BlurCanvas`]), and composited with opacity and scaling
//!   ([`DrawCommand::DrawCanvas`]). Every effect that needs an offscreen
//!   buffer — a backdrop material, group opacity, a glow — is a short
//!   sequence of those four rather than a command of its own, so a new effect
//!   is one more *operation on a canvas id* and not a new pass every host has
//!   to learn.
//! - Hosts may register extra natives that `emit` their own tags into the
//!   same buffer; those decode as [`DrawCommand::Host`] and keep their place
//!   in the command order.
//!
//! Coordinates are logical pixels, `(0, 0)` at the drawable's top-left,
//! whole pixels in a [`DrawCommand`]. A host that draws at fractional
//! positions opts in with [`register_draw_with`] and drains
//! [`SubCommand`]s with [`take_frame_commands`]; see [`crate::subpixel`].
//! Colors are 0–255 sRGB components.

use crate::params::register;
use petal::env::Env;
use petal::execution_context::EmitSite;
use petal::heap::Heap;
use petal::native_fn::{InputClasses, NativeEffects, NativeResult, PetalCxt};
use petal::stack::StackKey;
use petal::value::Value;
use serde::Serialize;

use crate::text::{native_text_advance, native_text_width};

/// Buffered-output channel carrying draw commands to the renderer.
pub const DRAW_COMMANDS_SYMBOL: &str = "draw_commands";

/// Per-frame offscreen-canvas id counter (ids 1-based; 0 is the framebuffer).
pub const CANVAS_ID_COUNTER: &str = "canvas_id";

/// The render target the script is currently drawing into (0 = the
/// framebuffer), kept host-side so `draw_to` can return the target it
/// replaced. That return value is what lets a prelude helper nest layers with
/// plain closures and no shared stack: `let prev = draw_to(c); body(); draw_to(prev)`.
pub const CANVAS_TARGET: &str = "canvas_target";

/// The font metrics and text measurement subsystem lives in [`crate::text`];
/// it is re-exported here so a host reaches the whole draw contract — the
/// commands and the measurements that feed them — through one path.
pub use crate::text::{
    DEFAULT_TEXT_ADVANCE, DEFAULT_TEXT_SIZE, FontMetrics, FontProvider, FontSource, REGULAR_WEIGHT,
    SYM_TEXT_ADVANCE, SYM_TEXT_ADVANCES, SYM_TEXT_DEFAULT_FONT, SYM_TEXT_FONTS, SYM_TEXT_VERTICAL,
    TextStyle, VerticalMetrics, bind_default_font_name, bind_font_metrics,
    bind_font_variant_metrics, bind_text_advance_table, bind_text_metrics,
    bind_text_vertical_metrics, clear_font_cache, font_variant_key, swap_font_provider,
};

/// Sub-pixel draw commands, for a host registered with
/// [`DrawOptions::subpixel`]; see [`crate::subpixel`].
pub use crate::subpixel::{
    FrameCommand, PixelSnap, SubCommand, take_frame_commands, take_frame_commands_for,
    take_frame_commands_snapped, take_frame_commands_snapped_traced, take_frame_commands_traced,
};

// The natives `register_draw` installs from that module; not re-exported,
// since a host registers them through `register_draw` rather than by hand.
use crate::text::{
    native_font, native_fonts, native_text_ellipsize, native_text_index_at, native_text_metrics,
    native_text_wrap,
};

mod command;
mod drain;
mod natives;
#[cfg(test)]
mod tests;

pub use command::*;
pub use drain::*;
pub use natives::*;

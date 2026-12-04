//! petal-sdl — an SDL2 desktop host for Petal programs.
//!
//! This crate is layered so apps can build on it without copying it:
//!
//! - The **generic game loop** ([`game_loop`]) owns platform policy — SDL init,
//!   the window/canvas, the event pump, frame timing, the
//!   agent/headless/screenshot/record modes, hot reload, and pointer grab. It
//!   drives a [`Host`] for the per-app parts (natives, painting, capture).
//! - The **default host** ([`DefaultHost`]) is what the shipped `petal-sdl`
//!   binary runs: an SDL-canvas renderer over the `petal-ui` draw vocabulary,
//!   plus an example browser and sandboxed file I/O. Pure-Petal sample apps use
//!   this binary unchanged.
//! - Apps that need a **different renderer or native set** (e.g. `petal-fps`'s
//!   software 3D rasterizer) implement their own [`Host`] and reuse everything
//!   else from this crate — see `docs/usage/building-apps.md`.
//!
//! The reusable building blocks ([`input`] SDL translation and gamepad
//! folding, [`events`] safe polling under sdl2-compat and painting during a
//! live resize, [`audio`] queued-sample output, [`sfx`] procedural sound-effect
//! synthesis and [`sound`] its `sfx`/`synth` natives and mixer, [`protocol`] agent JSON,
//! [`watcher`] hot reload, [`screenshot`] PNG encoding, [`font`] ladder and [`glyph`] its pure-Rust rasterizer,
//! [`renderer`] SDL-canvas primitives, [`screen_texture`] uploading only a
//! frame's damage, [`hidpi`] point-to-pixel scaling) are
//! public so hosts can compose them.

mod agent;
pub mod audio;
pub mod default_host;
pub mod edit_mode;
pub mod events;
pub mod font;
pub mod glyph;
pub mod game_loop;
pub mod hidpi;
pub mod input;
pub mod native_fns;
pub mod protocol;
pub mod renderer;
pub mod screen_texture;
pub mod screenshot;
pub mod sfx;
pub mod sound;
pub mod timeline;
pub mod watcher;

pub use audio::AudioOutput;
pub use default_host::DefaultHost;
pub use game_loop::{
    EscapeAction, GameConfig, Host, ScriptSwitch, run_agent, run_game, run_headless, run_record,
    run_screenshot,
};
pub use input::Gamepads;
pub use timeline::Timeline;

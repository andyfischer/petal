//! Layer 0: the standard input contract.
//!
//! The host translates its native events (SDL, winit, a debug server…) into
//! [`InputEvent`]s and feeds them to an [`InputState`] as they arrive. Once
//! per script frame it calls [`InputState::begin_frame`], then
//! [`bind_input`], then runs the script. `InputState` owns the semantics:
//! *level* state (`mouse_x`, held keys/buttons) persists across frames, while
//! *edge* state (pressed/released/scroll/text/click-count) is visible to
//! exactly the one frame that follows the events.
//!
//! Button ids are standardized as 0 = left, 1 = right, 2 = middle — hosts
//! translate their platform's numbering at the event boundary.

use std::collections::HashSet;

use crate::params::register;
use petal::env::Env;
use petal::native_fn::{InputClasses, NativeEffects, NativeResult, PetalCxt};
use petal::value::Value;

use crate::UI_VERSION;

pub mod buttons {
    pub const LEFT: u8 = 0;
    pub const RIGHT: u8 = 1;
    pub const MIDDLE: u8 = 2;
}

/// Pointer distance (px) a left press must travel before it becomes a drag.
pub const DRAG_THRESHOLD: i32 = 3;
/// Maximum seconds between presses that chain into a double/triple click.
pub const MULTI_CLICK_SECONDS: f64 = 0.4;
/// Maximum pointer travel (px) between presses that chain into a multi-click.
pub const MULTI_CLICK_RADIUS: i32 = 4;

// ── Binding (uniform) names — the host↔script vocabulary ─────────────────

pub const SYM_MOUSE_X: &str = "mouse_x";
pub const SYM_MOUSE_Y: &str = "mouse_y";
pub const SYM_MOUSE_DX: &str = "mouse_dx";
pub const SYM_MOUSE_DY: &str = "mouse_dy";
pub const SYM_KEYS_DOWN: &str = "keys_down";
pub const SYM_KEYS_PRESSED: &str = "keys_pressed";
pub const SYM_KEYS_RELEASED: &str = "keys_released";
pub const SYM_BUTTONS_DOWN: &str = "mouse_buttons_down";
pub const SYM_BUTTONS_PRESSED: &str = "mouse_buttons_pressed";
pub const SYM_BUTTONS_RELEASED: &str = "mouse_buttons_released";
pub const SYM_SCROLL_X: &str = "scroll_x";
pub const SYM_SCROLL_Y: &str = "scroll_y";
pub const SYM_MODIFIERS: &str = "modifiers";
pub const SYM_DRAG_ACTIVE: &str = "drag_active";
pub const SYM_DRAG_START_X: &str = "drag_start_x";
pub const SYM_DRAG_START_Y: &str = "drag_start_y";
pub const SYM_CLICK_COUNT: &str = "click_count";
pub const SYM_TEXT_INPUT: &str = "text_input";
/// This frame's key presses and typed text, in the order they happened
/// (`keys_typed()`): a list of `{key, text, shift, ctrl, alt, cmd}`.
pub const SYM_KEYS_TYPED: &str = "keys_typed";
/// The debug overlays the host has switched on (a list of names, `"drag"`
/// for `ui/drag`'s `drag_debug`), read by `ui_debug(name)`. A host toggles
/// one with [`InputState::toggle_debug`] from a key of its own (F8 in
/// petal-sdl, Cmd/Ctrl+Shift+G in Garden).
pub const SYM_UI_DEBUG: &str = "ui_debug_flags";
pub const SYM_DT: &str = "dt";
pub const SYM_FRAME_COUNT: &str = "frame_count";
/// Absolute monotonic clock in seconds, read fresh from the host each frame
/// (never a running sum of `dt`). Backs the `time()` native and the prelude's
/// `elapsed()`.
pub const SYM_TIME: &str = "time";
pub const SYM_SCREEN_WIDTH: &str = "screen_width";
pub const SYM_SCREEN_HEIGHT: &str = "screen_height";

/// Output channel: pointer grab/release requests emitted by `grab_mouse()` /
/// `release_mouse()`. Hosts that support pointer lock (native windows) honor
/// it via [`take_mouse_grab`]; hosts that don't may leave it undrained.
pub const MOUSE_GRAB_SIGNAL: &str = "mouse_grab";

const MOD_SHIFT: i64 = 1;
const MOD_CTRL: i64 = 2;
const MOD_ALT: i64 = 4;
const MOD_CMD: i64 = 8;

/// Canonical key names. Hosts map their platform's key events onto these
/// spellings so scripts are portable across embedders. The list is core's
/// ([`petal::keys`]), so the compiler can check a key name written as a
/// literal against the same vocabulary.
pub use petal::keys::KEY_NAMES;

pub fn is_canonical_key(name: &str) -> bool {
    petal::keys::is_canonical_key(name)
}

/// The error for a key name outside [`KEY_NAMES`], listing the vocabulary. Every
/// host boundary that accepts key names from outside (scenario files, Garden's
/// debug server) rejects with this message rather than silently driving
/// nothing.
pub fn non_canonical_key_error(name: &str) -> String {
    let hint = match petal::keys::suggest_key(name) {
        Some(k) => format!(" (did you mean `{k}`?)"),
        None => String::new(),
    };
    format!(
        "`{name}` is not a canonical key name{hint} (see petal_ui::input::KEY_NAMES): expected one of {}",
        KEY_NAMES.join(", ")
    )
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub cmd: bool,
}

impl Modifiers {
    /// The chord as a bitmask — `1=shift 2=ctrl 4=alt 8=cmd`, the encoding a
    /// script reads through `modifiers`.
    pub fn bits(self) -> u8 {
        (self.shift as u8) * MOD_SHIFT as u8
            | (self.ctrl as u8) * MOD_CTRL as u8
            | (self.alt as u8) * MOD_ALT as u8
            | (self.cmd as u8) * MOD_CMD as u8
    }

    /// Whether a **command** modifier is held (`Cmd`/`Ctrl`/`Alt`). Shift is
    /// excluded: it only shifts the character.
    pub fn any_command(self) -> bool {
        self.cmd || self.ctrl || self.alt
    }

    fn to_bits(self) -> i64 {
        self.bits() as i64
    }

    /// The chord a `modifiers` bitmask encodes.
    pub fn from_bits(bits: i64) -> Self {
        Self {
            shift: bits & MOD_SHIFT != 0,
            ctrl: bits & MOD_CTRL != 0,
            alt: bits & MOD_ALT != 0,
            cmd: bits & MOD_CMD != 0,
        }
    }
}

/// A normalized host input event. Key names must be canonical (see
/// [`KEY_NAMES`]); button ids use the [`buttons`] numbering.
#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    MouseMove {
        x: i32,
        y: i32,
    },
    /// Raw relative pointer motion, independent of the absolute position.
    /// Deltas accumulate within a frame and are read via `mouse_dx()` /
    /// `mouse_dy()`. This is what makes mouselook work while the pointer is
    /// grabbed/locked (absolute position stops moving, but deltas keep coming).
    MouseRelative {
        dx: i32,
        dy: i32,
    },
    MouseDown {
        button: u8,
    },
    MouseUp {
        button: u8,
    },
    /// Wheel/trackpad scroll in lines. Fractional deltas accumulate across
    /// frames with carry, so slow trackpad scrolling still moves.
    Scroll {
        dx: f64,
        dy: f64,
    },
    /// A key went down. Feeding OS auto-repeat events here is deliberate:
    /// each one re-fires the `key_pressed` edge (held-key list navigation)
    /// while `key_down` is unaffected.
    KeyDown {
        key: String,
    },
    KeyUp {
        key: String,
    },
    /// Typed text (post-layout, pre-IME). Read by `text_input()`.
    Text {
        text: String,
    },
    /// The current modifier chord. Hosts that deliver modifiers as ordinary
    /// keys ("shift" down/up) may skip this and let scripts use `key_down`.
    Modifiers(Modifiers),
}

/// One entry of `keys_typed()`: a key going down (`key` set, `text` empty;
/// an OS auto-repeat is one more), or text the OS typed (`text` set, `key`
/// empty), with the modifiers held at that moment.
#[derive(Clone, Debug, PartialEq)]
pub struct Typed {
    pub key: String,
    pub text: String,
    pub mods: Modifiers,
}

/// Accumulates [`InputEvent`]s and derives the per-frame snapshot scripts
/// read through the standard natives.
///
/// Time is advanced only by [`begin_frame`](Self::begin_frame)'s `dt`, so
/// multi-click detection is deterministic and testable — there is no wall
/// clock inside.
#[derive(Default, Clone)]
pub struct InputState {
    // Level state (persists).
    pub mouse_x: i32,
    pub mouse_y: i32,
    keys_down: HashSet<String>,
    buttons_down: HashSet<u8>,
    mods: Modifiers,
    drag_press: Option<(i32, i32)>,
    drag_active: bool,
    /// Where the left button last went down. Unlike `drag_press` it survives
    /// the release, so the frame that sees the release can still ask where
    /// the press landed (`interact().click`).
    last_press: (i32, i32),

    // Pending edges (since the last begin_frame).
    pending_keys_pressed: HashSet<String>,
    pending_keys_released: HashSet<String>,
    pending_buttons_pressed: HashSet<u8>,
    pending_buttons_released: HashSet<u8>,
    pending_scroll: (f64, f64),
    pending_mouse_dx: i32,
    pending_mouse_dy: i32,
    pending_text: String,
    pending_typed: Vec<Typed>,
    pending_click_count: i64,

    // The current frame's edges (what bind_input publishes).
    frame_keys_pressed: HashSet<String>,
    frame_keys_released: HashSet<String>,
    frame_buttons_pressed: HashSet<u8>,
    frame_buttons_released: HashSet<u8>,
    frame_scroll: (i64, i64),
    frame_mouse_dx: i32,
    frame_mouse_dy: i32,
    frame_text: String,
    frame_typed: Vec<Typed>,
    frame_click_count: i64,

    // Multi-click chain: (time, x, y, count) of the last left press.
    last_click: Option<(f64, i32, i32, i64)>,
    now: f64,

    /// Debug overlays the host switched on (`ui_debug(name)`); sorted, so
    /// the bound list is the same from run to run.
    debug_flags: std::collections::BTreeSet<String>,
}

impl InputState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Apply one host event. Level state updates immediately; edges
    /// accumulate until the next [`begin_frame`](Self::begin_frame).
    pub fn event(&mut self, ev: InputEvent) {
        match ev {
            InputEvent::MouseMove { x, y } => {
                self.mouse_x = x;
                self.mouse_y = y;
                if let Some((sx, sy)) = self.drag_press {
                    if !self.drag_active
                        && ((x - sx).abs() >= DRAG_THRESHOLD || (y - sy).abs() >= DRAG_THRESHOLD)
                    {
                        self.drag_active = true;
                    }
                }
            }
            InputEvent::MouseDown { button } => {
                self.buttons_down.insert(button);
                self.pending_buttons_pressed.insert(button);
                if button == buttons::LEFT {
                    self.last_press = (self.mouse_x, self.mouse_y);
                    self.drag_press = Some((self.mouse_x, self.mouse_y));
                    self.drag_active = false;
                    let count = match self.last_click {
                        Some((t, x, y, c))
                            if self.now - t <= MULTI_CLICK_SECONDS
                                && (self.mouse_x - x).abs() <= MULTI_CLICK_RADIUS
                                && (self.mouse_y - y).abs() <= MULTI_CLICK_RADIUS =>
                        {
                            c + 1
                        }
                        _ => 1,
                    };
                    self.last_click = Some((self.now, self.mouse_x, self.mouse_y, count));
                    self.pending_click_count = count;
                }
            }
            InputEvent::MouseUp { button } => {
                self.buttons_down.remove(&button);
                self.pending_buttons_released.insert(button);
                if button == buttons::LEFT {
                    self.drag_press = None;
                    self.drag_active = false;
                }
            }
            InputEvent::Scroll { dx, dy } => {
                self.pending_scroll.0 += dx;
                self.pending_scroll.1 += dy;
            }
            InputEvent::MouseRelative { dx, dy } => {
                self.pending_mouse_dx += dx;
                self.pending_mouse_dy += dy;
            }
            InputEvent::KeyDown { key } => {
                self.pending_typed.push(Typed { key: key.clone(), text: String::new(), mods: self.mods });
                self.pending_keys_pressed.insert(key.clone());
                self.keys_down.insert(key);
            }
            InputEvent::KeyUp { key } => {
                self.keys_down.remove(&key);
                self.pending_keys_released.insert(key);
            }
            InputEvent::Text { text } => {
                if !text.is_empty() {
                    self.pending_text.push_str(&text);
                    self.pending_typed.push(Typed { key: String::new(), text, mods: self.mods });
                }
            }
            InputEvent::Modifiers(m) => self.mods = m,
        }
    }

    /// Start a script frame: advance the clock by `dt` seconds and promote
    /// pending edges into the frame snapshot (clearing the previous one).
    /// Every edge is delivered to exactly one frame.
    pub fn begin_frame(&mut self, dt: f64) {
        self.now += dt;
        self.frame_keys_pressed = std::mem::take(&mut self.pending_keys_pressed);
        self.frame_keys_released = std::mem::take(&mut self.pending_keys_released);
        self.frame_buttons_pressed = std::mem::take(&mut self.pending_buttons_pressed);
        self.frame_buttons_released = std::mem::take(&mut self.pending_buttons_released);
        // Integer lines this frame; the fractional remainder carries over.
        let wx = self.pending_scroll.0.trunc();
        let wy = self.pending_scroll.1.trunc();
        self.pending_scroll.0 -= wx;
        self.pending_scroll.1 -= wy;
        self.frame_scroll = (wx as i64, wy as i64);
        self.frame_mouse_dx = std::mem::take(&mut self.pending_mouse_dx);
        self.frame_mouse_dy = std::mem::take(&mut self.pending_mouse_dy);
        self.frame_text = std::mem::take(&mut self.pending_text);
        self.frame_typed = std::mem::take(&mut self.pending_typed);
        self.frame_click_count = std::mem::take(&mut self.pending_click_count);
    }

    /// Replace the level state with an absolute snapshot — for
    /// protocol-driven hosts (agent/debug servers) whose messages say "these
    /// keys and buttons are down now". Edges are derived by diffing against
    /// the current level state and fed through [`event`](Self::event), so
    /// drag and click-count semantics still apply.
    pub fn apply_absolute(
        &mut self,
        keys_down: &[String],
        buttons_down: Option<&[u8]>,
        mouse: Option<(i32, i32)>,
    ) {
        if let Some((x, y)) = mouse {
            self.event(InputEvent::MouseMove { x, y });
        }
        let new_keys: HashSet<String> = keys_down.iter().cloned().collect();
        for k in self
            .keys_down
            .difference(&new_keys)
            .cloned()
            .collect::<Vec<_>>()
        {
            self.event(InputEvent::KeyUp { key: k });
        }
        for k in new_keys
            .difference(&self.keys_down)
            .cloned()
            .collect::<Vec<_>>()
        {
            self.event(InputEvent::KeyDown { key: k });
        }
        // `None` leaves the held buttons untouched (a keys-only message);
        // `Some(&[])` explicitly releases everything.
        if let Some(buttons) = buttons_down {
            let new_buttons: HashSet<u8> = buttons.iter().copied().collect();
            for b in self
                .buttons_down
                .difference(&new_buttons)
                .copied()
                .collect::<Vec<_>>()
            {
                self.event(InputEvent::MouseUp { button: b });
            }
            for b in new_buttons
                .difference(&self.buttons_down)
                .copied()
                .collect::<Vec<_>>()
            {
                self.event(InputEvent::MouseDown { button: b });
            }
        }
    }

    /// Queue raw relative pointer motion (e.g. from an SDL `MouseMotion`
    /// xrel/yrel or a protocol `mouse_delta`). Accumulates like the other edge
    /// state and is delivered to the next frame promoted by
    /// [`begin_frame`](Self::begin_frame), read via `mouse_dx()`/`mouse_dy()`.
    pub fn move_relative(&mut self, dx: i32, dy: i32) {
        self.event(InputEvent::MouseRelative { dx, dy });
    }

    /// Queue typed text (e.g. from a debug-protocol `input` command or an SDL
    /// text event). Like the edge state, it is delivered to the next frame
    /// promoted by [`begin_frame`](Self::begin_frame) and read via
    /// `text_input()`.
    pub fn type_text(&mut self, text: &str) {
        self.event(InputEvent::Text {
            text: text.to_string(),
        });
    }

    /// The typed text delivered to the current frame (what `text_input()`
    /// reads). Empty unless [`type_text`](Self::type_text) / an
    /// [`InputEvent::Text`] arrived before the last `begin_frame`.
    pub fn frame_text(&self) -> &str {
        &self.frame_text
    }

    /// The current frame's key presses and typed text, in order (what
    /// `keys_typed()` reads).
    pub fn frame_typed(&self) -> &[Typed] {
        &self.frame_typed
    }

    /// Whether `key` was pressed during the current frame (an edge promoted
    /// by the last [`begin_frame`](Self::begin_frame)). A host reads this for
    /// its own chords — a debugger's freeze key — before the script runs.
    pub fn was_key_pressed(&self, key: &str) -> bool {
        self.frame_keys_pressed.contains(key)
    }

    pub fn is_key_down(&self, key: &str) -> bool {
        self.keys_down.contains(key)
    }

    pub fn is_button_down(&self, button: u8) -> bool {
        self.buttons_down.contains(&button)
    }

    pub fn drag_active(&self) -> bool {
        self.drag_active
    }

    pub fn drag_start(&self) -> Option<(i32, i32)> {
        self.drag_press
    }

    /// Whether `button` is held right now (level state, not a frame edge).
    pub fn button_down(&self, button: u8) -> bool {
        self.buttons_down.contains(&button)
    }

    /// Switch the debug overlay `name` on or off (`ui_debug(name)` in a
    /// script; `"drag"` is `ui/drag`'s `drag_debug`). Level state: it holds
    /// until switched again.
    pub fn set_debug(&mut self, name: &str, on: bool) {
        if on {
            self.debug_flags.insert(name.to_string());
        } else {
            self.debug_flags.remove(name);
        }
    }

    /// Flip the debug overlay `name`, returning whether it is now on — what a
    /// host's debug key calls.
    pub fn toggle_debug(&mut self, name: &str) -> bool {
        let on = !self.debug_flags.contains(name);
        self.set_debug(name, on);
        on
    }

    /// Whether the debug overlay `name` is on.
    pub fn debug_on(&self, name: &str) -> bool {
        self.debug_flags.contains(name)
    }

    /// Where the left button last went down — `(0, 0)` before any press.
    /// Still set after the release, which `drag_start` is not.
    pub fn last_press(&self) -> (i32, i32) {
        self.last_press
    }
}

// ── Host-side: bind the snapshot into the Env before a run ───────────────

/// Bind the per-frame input uniforms. Call after
/// [`InputState::begin_frame`], before running the script.
pub fn bind_input(env: &mut Env, input: &InputState) {
    bind_str_list(env, SYM_KEYS_DOWN, input.keys_down.iter());
    bind_str_list(env, SYM_KEYS_PRESSED, input.frame_keys_pressed.iter());
    bind_str_list(env, SYM_KEYS_RELEASED, input.frame_keys_released.iter());
    bind_int_list(
        env,
        SYM_BUTTONS_DOWN,
        input.buttons_down.iter().map(|b| *b as i64),
    );
    bind_int_list(
        env,
        SYM_BUTTONS_PRESSED,
        input.frame_buttons_pressed.iter().map(|b| *b as i64),
    );
    bind_int_list(
        env,
        SYM_BUTTONS_RELEASED,
        input.frame_buttons_released.iter().map(|b| *b as i64),
    );
    bind_int(env, SYM_MOUSE_X, input.mouse_x as i64);
    bind_int(env, SYM_MOUSE_Y, input.mouse_y as i64);
    bind_int(env, SYM_MOUSE_DX, input.frame_mouse_dx as i64);
    bind_int(env, SYM_MOUSE_DY, input.frame_mouse_dy as i64);
    bind_int(env, SYM_SCROLL_X, input.frame_scroll.0);
    bind_int(env, SYM_SCROLL_Y, input.frame_scroll.1);
    bind_int(env, SYM_MODIFIERS, input.mods.to_bits());
    bind_int(env, SYM_DRAG_ACTIVE, input.drag_active as i64);
    // The frame of the release still answers with the press: it is the frame
    // that commits a drag. That goes for a press and a release that both
    // came since the last frame, too.
    let released = input.frame_buttons_released.contains(&0);
    let (sx, sy) = input
        .drag_press
        .or(released.then_some(input.last_press))
        .unwrap_or((input.mouse_x, input.mouse_y));
    bind_int(env, SYM_DRAG_START_X, sx as i64);
    bind_int(env, SYM_DRAG_START_Y, sy as i64);
    bind_int(env, SYM_CLICK_COUNT, input.frame_click_count);
    bind_str_list(env, SYM_UI_DEBUG, input.debug_flags.iter());
    let text = Value::String(env.heap_mut().alloc_string(input.frame_text.clone()));
    let s = env.intern_symbol(SYM_TEXT_INPUT);
    env.set_binding(s, text);
    let typed: Vec<Value> = input
        .frame_typed
        .iter()
        .map(|t| typed_value(env.heap_mut(), &t.key, &t.text, t.mods))
        .collect();
    let list = Value::List(env.heap_mut().alloc_list(typed));
    let s = env.intern_symbol(SYM_KEYS_TYPED);
    env.set_binding(s, list);
    // The clipboard is an input too (the prelude's `clipboard_get()`).
    crate::clipboard::bind_clipboard(env, input);
    // Last frame's registered rects become this frame's hit-test registry,
    // and the pointer's floor is worked out against them (see `crate::hit`).
    crate::hit::roll(env, input);
    // A host that draws no images never drains the `image_load` requests;
    // keep them from piling up (a script asks again every frame it waits).
    crate::draw::cap_image_requests(env);
    // Nor does a host that shows no cursor drain the shapes asked for.
    crate::cursor::discard(env);
}

/// Bind the per-frame dt (seconds) + frame_count uniforms.
pub fn bind_frame_info(env: &mut Env, dt: f64, frame_count: i64) {
    let s = env.intern_symbol(SYM_DT);
    env.set_binding(s, Value::Float(dt));
    bind_int(env, SYM_FRAME_COUNT, frame_count);
}

/// Bind the absolute clock (seconds) exposed to scripts as `time()`. Hosts
/// pass a value read straight from a monotonic source each frame (e.g.
/// `start.elapsed().as_secs_f64()`) — never a running sum of `dt`, which is the
/// whole point of `elapsed()` avoiding accumulation drift.
pub fn bind_time(env: &mut Env, seconds: f64) {
    let s = env.intern_symbol(SYM_TIME);
    env.set_binding(s, Value::Float(seconds));
}

/// Bind the drawable size in logical pixels (set on init/resize; persists).
pub fn bind_dimensions(env: &mut Env, width: i32, height: i32) {
    bind_int(env, SYM_SCREEN_WIDTH, width as i64);
    bind_int(env, SYM_SCREEN_HEIGHT, height as i64);
}

/// The binding [`bind_host_palette`] fills and the `ui` prelude reads (through
/// the core `binding` builtin — no native involved, so embedders that never
/// bind it stay untouched): a record of `{ r, g, b, a }` color records keyed
/// by the host's semantic names, in Garden's `palette()` vocabulary
/// (`window_bg`, `panel`, `text`, `text_mut`, `text_dim`, `accent`, `border`,
/// `border_focused`, `sel`, `hover`, `green`, `orange`, `red`, …).
pub const HOST_PALETTE_BINDING: &str = "__ui_host_palette";

/// Publish the host's palette so `ui_theme()` — and with it every prelude
/// widget — defaults to the host's colors with zero script-side setup
/// (resolution: explicit `theme_set` > this palette > the built-in theme).
/// Call it once at startup, or each frame beside [`bind_input`] when the
/// palette can change live. Hosts that never call it lose nothing: the
/// prelude falls back to its built-in dark theme.
pub fn bind_host_palette(env: &mut Env, colors: &[(&str, [u8; 4])]) {
    let mut record: petal::heap::RecordMap =
        petal::heap::record_map_with_capacity(colors.len());
    for (key, [r, g, b, a]) in colors {
        let mut color: petal::heap::RecordMap = petal::heap::record_map_with_capacity(4);
        color.insert("r".to_string(), Value::Int(*r as i64));
        color.insert("g".to_string(), Value::Int(*g as i64));
        color.insert("b".to_string(), Value::Int(*b as i64));
        color.insert("a".to_string(), Value::Int(*a as i64));
        let id = env.heap_mut().alloc_map(color);
        record.insert((*key).to_string(), Value::Map(id));
    }
    let id = env.heap_mut().alloc_map(record);
    let sym = env.intern_symbol(HOST_PALETTE_BINDING);
    env.set_binding(sym, Value::Map(id));
}

/// Read back the bound drawable size (e.g. for screenshot sizing).
pub fn dimensions(env: &mut Env) -> (u32, u32) {
    let read = |env: &mut Env, name: &str| -> i64 {
        let s = env.intern_symbol(name);
        match env.binding(s) {
            Some(Value::Int(n)) => n,
            Some(Value::Float(f)) => f as i64,
            _ => 0,
        }
    };
    (
        read(env, SYM_SCREEN_WIDTH).max(0) as u32,
        read(env, SYM_SCREEN_HEIGHT).max(0) as u32,
    )
}

/// Drain the pointer grab/release request channel, returning the last request
/// the script made this frame — `Some(true)` to grab/lock the pointer,
/// `Some(false)` to release, `None` if it made no request. Hosts that support
/// pointer lock call this after running a frame and reconcile it with their
/// window; hosts that don't can ignore it (the buffer is harmless if undrained,
/// but draining keeps it from growing).
pub fn take_mouse_grab(env: &mut Env) -> Option<bool> {
    let s = env.intern_symbol(MOUSE_GRAB_SIGNAL);
    let vals = env.take_output_buffer(s);
    vals.into_iter().rev().find_map(|v| match v {
        Value::Bool(b) => Some(b),
        _ => None,
    })
}

/// One `keys_typed()` entry as a record.
fn typed_value(heap: &mut petal::heap::Heap, key: &str, text: &str, mods: Modifiers) -> Value {
    let mut map = petal::heap::record_map_with_capacity(6);
    map.insert("key".to_string(), Value::String(heap.alloc_string(key.to_string())));
    map.insert("text".to_string(), Value::String(heap.alloc_string(text.to_string())));
    map.insert("shift".to_string(), Value::Bool(mods.shift));
    map.insert("ctrl".to_string(), Value::Bool(mods.ctrl));
    map.insert("alt".to_string(), Value::Bool(mods.alt));
    map.insert("cmd".to_string(), Value::Bool(mods.cmd));
    Value::Map(heap.alloc_map(map))
}

fn bind_int(env: &mut Env, name: &str, v: i64) {
    let s = env.intern_symbol(name);
    env.set_binding(s, Value::Int(v));
}

fn bind_str_list<'a>(env: &mut Env, name: &str, items: impl Iterator<Item = &'a String>) {
    let vals: Vec<Value> = items
        .map(|k| Value::String(env.heap_mut().alloc_string(k.clone())))
        .collect();
    let list = Value::List(env.heap_mut().alloc_list(vals));
    let s = env.intern_symbol(name);
    env.set_binding(s, list);
}

fn bind_int_list(env: &mut Env, name: &str, items: impl Iterator<Item = i64>) {
    let vals: Vec<Value> = items.map(Value::Int).collect();
    let list = Value::List(env.heap_mut().alloc_list(vals));
    let s = env.intern_symbol(name);
    env.set_binding(s, list);
}

// ── Script-side: the standard input natives ──────────────────────────────

/// Register the standard input/timing natives and the hit-testing natives
/// the `ui` module's widgets are built on. The host must also call
/// [`bind_input`] / [`bind_frame_info`] / [`bind_dimensions`] each frame —
/// the natives only read those bindings.
pub fn register_input(env: &mut Env) {
    register_input_module(env);
    // Layered hit testing and the target registry (`interact`, `ui_layer`,
    // `pointer_captured`, `ui_target_rect` in the prelude). Declared by `ui`,
    // not `ui/input`, which is why they are not in `register_input_module`.
    crate::hit::register_hit(env);
}

/// Register exactly the natives the `ui/input` module declares: input,
/// timing and the frame, without the hit-testing natives only `ui` uses. For
/// a host whose scripts write `import ui/input` and never `import ui` (a
/// console with its own video), so that its natives agree with
/// `verify_interface(&[.., "ui/input"])`.
pub fn register_input_module(env: &mut Env) {
    // Every reader is a probe: a pure function of its arguments and one
    // input class, re-evaluated at validation so a memoized scope survives a
    // pointer move that did not change its answer.
    const POINTER: NativeEffects = NativeEffects::probe(InputClasses::POINTER);
    const KEYBOARD: NativeEffects = NativeEffects::probe(InputClasses::KEYBOARD);
    const CLOCK: NativeEffects = NativeEffects::probe(InputClasses::CLOCK);
    const VIEWPORT: NativeEffects = NativeEffects::probe(InputClasses::VIEWPORT);
    register(env, "mouse_x", native_mouse_x, POINTER);
    register(env, "mouse_y", native_mouse_y, POINTER);
    register(env, "hovered", native_hovered, POINTER);
    register(env, "mouse_dx", native_mouse_dx, POINTER);
    register(env, "mouse_dy", native_mouse_dy, POINTER);
    register(env, "mouse_down", native_mouse_down, POINTER);
    register(env, "mouse_pressed", native_mouse_pressed, POINTER);
    register(env, "mouse_released", native_mouse_released, POINTER);
    register(env, "scroll_x", native_scroll_x, POINTER);
    register(env, "scroll_y", native_scroll_y, POINTER);
    register(env, "key_down", native_key_down, KEYBOARD);
    register(env, "key_pressed", native_key_pressed, KEYBOARD);
    register(env, "key_released", native_key_released, KEYBOARD);
    register(env, "mod_shift", native_mod_shift, KEYBOARD);
    register(env, "mod_ctrl", native_mod_ctrl, KEYBOARD);
    register(env, "mod_alt", native_mod_alt, KEYBOARD);
    register(env, "mod_cmd", native_mod_cmd, KEYBOARD);
    register(env, "drag_active", native_drag_active, POINTER);
    register(env, "drag_start_x", native_drag_start_x, POINTER);
    register(env, "drag_start_y", native_drag_start_y, POINTER);
    register(env, "click_count", native_click_count, POINTER);
    register(env, "text_input", native_text_input, KEYBOARD);
    // The grab signals push into an output buffer the host drains.
    register(
        env,
        "grab_mouse",
        native_grab_mouse,
        NativeEffects::PURE.with_emits(),
    );
    register(
        env,
        "release_mouse",
        native_release_mouse,
        NativeEffects::PURE.with_emits(),
    );
    register(env, "dt", native_dt, CLOCK);
    // `time` hands out a clock value (`petal::ramp`): a float that knows it
    // is moving, so `time() - shown < 2.0` or `int(time() * 2) % 2` asks for
    // a run when its answer changes and not on every frame. It does not
    // tick: a scope that only asked such questions replays between them.
    // `frame_count` answers something new every frame; `dt` may repeat (a
    // fixed step), so it does not tick either.
    register(env, "time", native_time, CLOCK);
    register(env, "frame_count", native_frame_count, CLOCK.ticks());
    register(env, "screen_width", native_screen_width, VIEWPORT);
    register(env, "screen_height", native_screen_height, VIEWPORT);
    // The one constant function in petal-ui: a number compiled into the
    // library. Everything else here reads an input class, emits, or (like
    // `font`) answers from host state.
    register(env, "ui_version", native_ui_version, NativeEffects::CONST);
    // A host's debug key flips it, so it is keyboard input. Registered last
    // so it does not shift the natives before it.
    register(env, "ui_debug", native_ui_debug, KEYBOARD);
    // A mark unique to this run, and whether a kept mark is this run's: what
    // `focus_owner`, `drag_update` and the modal used `frame_count()` for
    // ("was this set during this run?"). The answer does not depend on which
    // frame it is, so neither reads the frame count as a dependency, and an
    // idle script that asks is not woken every frame.
    register(env, "ui_run_mark", native_run_mark, CLOCK);
    register(env, "ui_same_run", native_same_run, CLOCK);
    // After every native before it, so it shifts none of their indexes.
    register(env, "keys_typed", native_keys_typed, KEYBOARD);
}

fn run_mark(state: &mut PetalCxt) -> i64 {
    match state.binding_untracked(SYM_FRAME_COUNT).1 {
        Value::Int(n) => n,
        Value::Float(f) => f as i64,
        _ => 0,
    }
}

/// `_ui_run_mark()`: a number unique to this run (the host's frame count,
/// read without making it a dependency). Keep it to ask `_ui_same_run` later.
fn native_run_mark(state: &mut PetalCxt) -> NativeResult {
    let m = run_mark(state);
    state.push_int(m);
    Ok(1)
}

/// `_ui_same_run(m)`: whether `m` is this run's mark.
fn native_same_run(state: &mut PetalCxt) -> NativeResult {
    let m = match state.get_value(1)? {
        Value::Int(n) => n,
        Value::Float(f) => f as i64,
        _ => i64::MIN,
    };
    let now = run_mark(state);
    state.push_bool(m == now);
    Ok(1)
}

fn binding_int(state: &mut PetalCxt, name: &str) -> i64 {
    match state.binding_named(name) {
        Value::Int(n) => n,
        Value::Float(f) => f as i64,
        _ => 0,
    }
}

fn binding_float(state: &mut PetalCxt, name: &str) -> f64 {
    match state.binding_named(name) {
        Value::Float(f) => f,
        Value::Int(n) => n as f64,
        _ => 0.0,
    }
}

fn binding_has_str(state: &mut PetalCxt, name: &str, needle: &str) -> bool {
    let list_id = match state.binding_named(name) {
        Value::List(id) => id,
        _ => return false,
    };
    state
        .heap()
        .get_list(list_id)
        .iter()
        .any(|v| matches!(v, Value::String(s) if state.heap().get_string(*s) == needle))
}

fn binding_has_int(state: &mut PetalCxt, name: &str, needle: i64) -> bool {
    let list_id = match state.binding_named(name) {
        Value::List(id) => id,
        _ => return false,
    };
    state
        .heap()
        .get_list(list_id)
        .iter()
        .any(|v| matches!(v, Value::Int(n) if *n == needle))
}

fn push_binding_int(state: &mut PetalCxt, name: &str) -> NativeResult {
    let v = binding_int(state, name);
    state.push_int(v);
    Ok(1)
}

fn push_binding_bool(state: &mut PetalCxt, name: &str) -> NativeResult {
    let v = binding_int(state, name) != 0;
    state.push_bool(v);
    Ok(1)
}

fn push_mod(state: &mut PetalCxt, bit: i64) -> NativeResult {
    let mods = binding_int(state, SYM_MODIFIERS);
    state.push_bool(mods & bit != 0);
    Ok(1)
}

fn native_mouse_x(state: &mut PetalCxt) -> NativeResult {
    push_binding_int(state, SYM_MOUSE_X)
}

/// `hovered(r)` — whether the pointer is inside rect `r` (`{x, y, w, h}`):
/// `mouse_x() >= r.x && mouse_x() < r.x + r.w`, and likewise for y, exactly as
/// the prelude's `point_in` spells it.
///
/// A native rather than a prelude function for the memo's sake
/// (`petal::memo`): a native that reads a binding is recorded as a *probe*
/// with its arguments and its answer, and a scope stays valid while the
/// answer holds. Written in Petal, the probes would be `mouse_x()` and
/// `mouse_y()` themselves, and every widget that asks about the pointer would
/// re-run on every pointer move; as a native, a row re-runs only when the
/// pointer crosses its edge.
fn native_hovered(state: &mut PetalCxt) -> NativeResult {
    let r = state.get_value(1)?;
    let Value::Map(id) = r else {
        return Err(format!(
            "hovered() expects a rect record, got {}",
            r.type_name()
        ));
    };
    let field = |state: &PetalCxt, name: &str| -> Result<f64, String> {
        match state.heap().get_map(id).get(name) {
            Some(Value::Int(n)) => Ok(*n as f64),
            Some(Value::Float(f)) => Ok(*f),
            Some(other) => Err(format!(
                "hovered() expects a number for rect field '{name}', got {}",
                other.type_name()
            )),
            None => Err(format!("hovered() expects a rect with field '{name}'")),
        }
    };
    let (x, y, w, h) = (
        field(state, "x")?,
        field(state, "y")?,
        field(state, "w")?,
        field(state, "h")?,
    );
    let px = binding_int(state, SYM_MOUSE_X) as f64;
    let py = binding_int(state, SYM_MOUSE_Y) as f64;
    let inside = px >= x && px < x + w && py >= y && py < y + h;
    state.push_bool(inside);
    Ok(1)
}

fn native_mouse_y(state: &mut PetalCxt) -> NativeResult {
    push_binding_int(state, SYM_MOUSE_Y)
}

fn native_mouse_dx(state: &mut PetalCxt) -> NativeResult {
    push_binding_int(state, SYM_MOUSE_DX)
}

fn native_mouse_dy(state: &mut PetalCxt) -> NativeResult {
    push_binding_int(state, SYM_MOUSE_DY)
}

fn native_mouse_down(state: &mut PetalCxt) -> NativeResult {
    let b = state.get_int(1)?;
    let down = binding_has_int(state, SYM_BUTTONS_DOWN, b);
    state.push_bool(down);
    Ok(1)
}

fn native_mouse_pressed(state: &mut PetalCxt) -> NativeResult {
    let b = state.get_int(1)?;
    let v = binding_has_int(state, SYM_BUTTONS_PRESSED, b);
    state.push_bool(v);
    Ok(1)
}

fn native_mouse_released(state: &mut PetalCxt) -> NativeResult {
    let b = state.get_int(1)?;
    let v = binding_has_int(state, SYM_BUTTONS_RELEASED, b);
    state.push_bool(v);
    Ok(1)
}

fn native_scroll_x(state: &mut PetalCxt) -> NativeResult {
    push_binding_int(state, SYM_SCROLL_X)
}

fn native_scroll_y(state: &mut PetalCxt) -> NativeResult {
    push_binding_int(state, SYM_SCROLL_Y)
}

fn native_ui_debug(state: &mut PetalCxt) -> NativeResult {
    let name = state.get_string(1)?;
    let v = binding_has_str(state, SYM_UI_DEBUG, &name);
    state.push_bool(v);
    Ok(1)
}

fn native_key_down(state: &mut PetalCxt) -> NativeResult {
    let name = state.get_string(1)?;
    let v = binding_has_str(state, SYM_KEYS_DOWN, &name);
    state.push_bool(v);
    Ok(1)
}

fn native_key_pressed(state: &mut PetalCxt) -> NativeResult {
    let name = state.get_string(1)?;
    let v = binding_has_str(state, SYM_KEYS_PRESSED, &name);
    state.push_bool(v);
    Ok(1)
}

fn native_key_released(state: &mut PetalCxt) -> NativeResult {
    let name = state.get_string(1)?;
    let v = binding_has_str(state, SYM_KEYS_RELEASED, &name);
    state.push_bool(v);
    Ok(1)
}

fn native_mod_shift(state: &mut PetalCxt) -> NativeResult {
    push_mod(state, MOD_SHIFT)
}

fn native_mod_ctrl(state: &mut PetalCxt) -> NativeResult {
    push_mod(state, MOD_CTRL)
}

fn native_mod_alt(state: &mut PetalCxt) -> NativeResult {
    push_mod(state, MOD_ALT)
}

fn native_mod_cmd(state: &mut PetalCxt) -> NativeResult {
    push_mod(state, MOD_CMD)
}

fn native_drag_active(state: &mut PetalCxt) -> NativeResult {
    push_binding_bool(state, SYM_DRAG_ACTIVE)
}

fn native_drag_start_x(state: &mut PetalCxt) -> NativeResult {
    push_binding_int(state, SYM_DRAG_START_X)
}

fn native_drag_start_y(state: &mut PetalCxt) -> NativeResult {
    push_binding_int(state, SYM_DRAG_START_Y)
}

fn native_click_count(state: &mut PetalCxt) -> NativeResult {
    push_binding_int(state, SYM_CLICK_COUNT)
}

fn native_text_input(state: &mut PetalCxt) -> NativeResult {
    let text = match state.binding_named(SYM_TEXT_INPUT) {
        Value::String(id) => state.heap().get_string(id).to_string(),
        _ => String::new(),
    };
    state.push_string(text);
    Ok(1)
}

/// `keys_typed()` — this frame's key presses and typed text, in order. A host
/// that binds the input uniforms itself rather than through [`bind_input`]
/// (Garden's panels) has no such list: it is pieced together from
/// `keys_pressed` and `text_input`, the keys first, with the modifiers as
/// they are now. That loses only what the host never kept, the order.
fn native_keys_typed(state: &mut PetalCxt) -> NativeResult {
    if let v @ Value::List(_) = state.binding_named(SYM_KEYS_TYPED) {
        state.push_value(v);
        return Ok(1);
    }
    let mods = Modifiers::from_bits(binding_int(state, SYM_MODIFIERS));
    let keys: Vec<String> = match state.binding_named(SYM_KEYS_PRESSED) {
        Value::List(id) => state
            .heap()
            .get_list(id)
            .iter()
            .filter_map(|v| match v {
                Value::String(s) => Some(state.heap().get_string(*s).to_string()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let text = match state.binding_named(SYM_TEXT_INPUT) {
        Value::String(id) => state.heap().get_string(id).to_string(),
        _ => String::new(),
    };
    let mut items: Vec<Value> = keys.iter().map(|k| typed_value(state.heap_mut(), k, "", mods)).collect();
    if !text.is_empty() {
        items.push(typed_value(state.heap_mut(), "", &text, mods));
    }
    let list = state.heap_mut().alloc_list(items);
    state.push_value(Value::List(list));
    Ok(1)
}

fn native_grab_mouse(state: &mut PetalCxt) -> NativeResult {
    let sym = state.intern_symbol(MOUSE_GRAB_SIGNAL);
    state.push_output(sym, Value::Bool(true));
    state.push_nil();
    Ok(1)
}

fn native_release_mouse(state: &mut PetalCxt) -> NativeResult {
    let sym = state.intern_symbol(MOUSE_GRAB_SIGNAL);
    state.push_output(sym, Value::Bool(false));
    state.push_nil();
    Ok(1)
}

fn native_dt(state: &mut PetalCxt) -> NativeResult {
    let v = binding_float(state, SYM_DT);
    state.push_float(v);
    Ok(1)
}

/// `time()` — absolute clock in seconds since the host started, read fresh each
/// frame. Unlike accumulating `dt()`, it does not drift; `elapsed()` builds on
/// it. Returns 0.0 under hosts that don't publish a clock via [`bind_time`].
///
/// The answer is a clock value ([`PetalCxt::clock_value`]): to the script a
/// float, to the frame gate a value whose comparisons and roundings carry
/// their own expiry. See docs/internals/clock-values.md.
fn native_time(state: &mut PetalCxt) -> NativeResult {
    let v = match state.clock_value(SYM_TIME) {
        v @ (Value::Ramp(_) | Value::Float(_)) => v,
        Value::Int(n) => Value::Float(n as f64),
        _ => Value::Float(0.0),
    };
    state.push_value(v);
    Ok(1)
}

fn native_frame_count(state: &mut PetalCxt) -> NativeResult {
    push_binding_int(state, SYM_FRAME_COUNT)
}

fn native_screen_width(state: &mut PetalCxt) -> NativeResult {
    push_binding_int(state, SYM_SCREEN_WIDTH)
}

fn native_screen_height(state: &mut PetalCxt) -> NativeResult {
    push_binding_int(state, SYM_SCREEN_HEIGHT)
}

fn native_ui_version(state: &mut PetalCxt) -> NativeResult {
    state.push_int(UI_VERSION);
    Ok(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(input: &mut InputState, key: &str) {
        input.event(InputEvent::KeyDown {
            key: key.to_string(),
        });
    }

    #[test]
    fn edges_are_delivered_to_exactly_one_frame() {
        let mut input = InputState::new();
        press(&mut input, "j");
        input.begin_frame(0.016);
        assert!(input.frame_keys_pressed.contains("j"));
        assert!(input.is_key_down("j"));
        input.begin_frame(0.016);
        assert!(!input.frame_keys_pressed.contains("j"));
        assert!(input.is_key_down("j"), "level state persists");
        input.event(InputEvent::KeyUp {
            key: "j".to_string(),
        });
        input.begin_frame(0.016);
        assert!(input.frame_keys_released.contains("j"));
        assert!(!input.is_key_down("j"));
    }

    #[test]
    fn keys_typed_keeps_every_press_its_order_and_its_modifiers() {
        let mut input = InputState::new();
        let cmd = Modifiers { cmd: true, ..Modifiers::default() };
        input.event(InputEvent::Text { text: "a".into() });
        press(&mut input, "backspace");
        press(&mut input, "backspace");
        input.event(InputEvent::Modifiers(cmd));
        press(&mut input, "z");
        input.event(InputEvent::Modifiers(Modifiers::default()));
        input.event(InputEvent::Text { text: String::new() });
        input.begin_frame(0.016);
        let got: Vec<(&str, &str, bool)> =
            input.frame_typed().iter().map(|t| (t.key.as_str(), t.text.as_str(), t.mods.cmd)).collect();
        assert_eq!(
            got,
            vec![("", "a", false), ("backspace", "", false), ("backspace", "", false), ("z", "", true)],
            "both backspaces, in order, and z with the cmd held then (empty text is no entry)"
        );
        assert_eq!(input.frame_keys_pressed.len(), 2, "the summary has each key once");
        input.begin_frame(0.016);
        assert!(input.frame_typed().is_empty(), "delivered to one frame");
    }

    #[test]
    fn relative_motion_accumulates_then_resets_each_frame() {
        let mut input = InputState::new();
        input.move_relative(3, -2);
        input.move_relative(1, 5);
        input.begin_frame(0.016);
        assert_eq!((input.frame_mouse_dx, input.frame_mouse_dy), (4, 3));
        // No motion this frame → deltas fall back to zero (edge, not level).
        input.begin_frame(0.016);
        assert_eq!((input.frame_mouse_dx, input.frame_mouse_dy), (0, 0));
    }

    #[test]
    fn scroll_fraction_carries_across_frames() {
        let mut input = InputState::new();
        for _ in 0..3 {
            input.event(InputEvent::Scroll { dx: 0.0, dy: 0.4 });
            input.begin_frame(0.016);
        }
        // 0.4 + 0.4 + 0.4 = 1.2 → one whole line by the third frame.
        assert_eq!(input.frame_scroll.1, 1);
    }

    #[test]
    fn drag_requires_movement_past_threshold() {
        let mut input = InputState::new();
        input.event(InputEvent::MouseMove { x: 100, y: 100 });
        input.event(InputEvent::MouseDown {
            button: buttons::LEFT,
        });
        input.begin_frame(0.016);
        assert!(!input.drag_active());
        input.event(InputEvent::MouseMove { x: 102, y: 100 });
        assert!(!input.drag_active(), "2px is under the threshold");
        input.event(InputEvent::MouseMove { x: 104, y: 100 });
        assert!(input.drag_active());
        assert_eq!(input.drag_start(), Some((100, 100)));
        input.event(InputEvent::MouseUp {
            button: buttons::LEFT,
        });
        assert!(!input.drag_active());
    }

    #[test]
    fn click_count_chains_within_window_and_radius() {
        let mut input = InputState::new();
        input.event(InputEvent::MouseMove { x: 50, y: 50 });
        input.event(InputEvent::MouseDown {
            button: buttons::LEFT,
        });
        input.event(InputEvent::MouseUp {
            button: buttons::LEFT,
        });
        input.begin_frame(0.1);
        assert_eq!(input.frame_click_count, 1);

        input.event(InputEvent::MouseDown {
            button: buttons::LEFT,
        });
        input.event(InputEvent::MouseUp {
            button: buttons::LEFT,
        });
        input.begin_frame(0.1);
        assert_eq!(input.frame_click_count, 2, "double click");

        // Too far away: chain resets.
        input.event(InputEvent::MouseMove { x: 90, y: 50 });
        input.event(InputEvent::MouseDown {
            button: buttons::LEFT,
        });
        input.begin_frame(0.1);
        assert_eq!(input.frame_click_count, 1);

        // Too late: chain resets.
        input.event(InputEvent::MouseUp {
            button: buttons::LEFT,
        });
        input.begin_frame(1.0);
        input.event(InputEvent::MouseDown {
            button: buttons::LEFT,
        });
        input.begin_frame(0.016);
        assert_eq!(input.frame_click_count, 1);
    }
}

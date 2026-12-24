//! The pointer's shape, behind the prelude's `set_cursor(name)`.
//!
//! Not a native: `set_cursor(name)` checks the name and is then
//! `push_output(symbol("ui_cursor"), name)`, an output like a draw command. So
//! a host that shows no cursor registers nothing, a memoized scope that asked
//! for a shape asks again when it replays, and a speculative run leaves none.
//!
//! A host that shows one calls [`take_cursor`] after each run and gives the
//! pointer that shape. **Only after a run**: a frame the gate skipped pushed
//! nothing, which is not the script asking for the default shape, and a host
//! that took it for that would drop the hand as soon as the pointer rests.
//! [`crate::frame_core::FrameCore::cursor`] keeps to this for the hosts on it.

use petal::env::Env;
use petal::value::Value;

/// Output channel: the shapes the script asked for this frame (`set_cursor`).
/// The last entry wins.
pub const CURSOR_SIGNAL: &str = "ui_cursor";

/// A shape a script can ask for. The names are CSS's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Cursor {
    #[default]
    Default,
    Pointer,
    Text,
    Grab,
    Grabbing,
    EwResize,
    NsResize,
}

impl Cursor {
    /// Every shape, in the order `set_cursor`'s error lists them.
    pub const ALL: [Cursor; 7] = [
        Cursor::Default,
        Cursor::Pointer,
        Cursor::Text,
        Cursor::Grab,
        Cursor::Grabbing,
        Cursor::EwResize,
        Cursor::NsResize,
    ];

    /// The name a script asks for it by, which is also the CSS one.
    pub fn name(self) -> &'static str {
        match self {
            Cursor::Default => "default",
            Cursor::Pointer => "pointer",
            Cursor::Text => "text",
            Cursor::Grab => "grab",
            Cursor::Grabbing => "grabbing",
            Cursor::EwResize => "ew-resize",
            Cursor::NsResize => "ns-resize",
        }
    }

    fn from_name(name: &str) -> Option<Cursor> {
        Cursor::ALL.into_iter().find(|c| c.name() == name)
    }
}

/// Drain what the last run asked for with `set_cursor` and return the last of
/// it, [`Cursor::Default`] when it asked for nothing. Call it after a run,
/// where the host drains its draw commands, and not on a frame the gate
/// skipped (see the module docs).
pub fn take_cursor(env: &mut Env) -> Cursor {
    let sym = env.intern_symbol(CURSOR_SIGNAL);
    let asked = env.take_output_buffer(sym);
    asked
        .into_iter()
        .rev()
        .find_map(|v| match v {
            Value::String(id) => Cursor::from_name(env.heap().get_string(id)),
            _ => None,
        })
        .unwrap_or_default()
}

/// Throw away what no host took, so the buffer of a host that shows no cursor
/// cannot grow. [`crate::input::bind_input`] calls it.
pub(crate) fn discard(env: &mut Env) {
    let sym = env.intern_symbol(CURSOR_SIGNAL);
    env.clear_output_buffer(sym);
}

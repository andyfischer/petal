//! When the next frame has to run: what a host that sleeps between frames
//! asks after each one.
//!
//! A frame loop runs the script 60 times a second and lets the frame gate
//! (`Env::run_needed`) skip the runs that would change nothing. An
//! event-driven host goes one step further and does not wake up for those
//! frames at all. The two are the same program: the event-driven host runs
//! exactly the frames the loop's gate would have let through, and sleeps
//! through the rest. What it needs to know is how long it may sleep, and
//! [`next_wake`] is that answer:
//!
//! ```text
//! loop:
//!   match next_wake(env, stack):
//!     NextFrame  → poll events, wait for vsync
//!     At(t)      → wait for an event, at most until the clock reads t
//!     OnEvent    → wait for an event
//!   bind the clock and the inputs
//!   if env.run_needed(stack): run, paint, present
//! ```
//!
//! A host with its own reasons to run (a file watcher, a worker that
//! finished, a document that changed) reports them as it always did, through
//! `Env::note_host_data_changed` or `Env::invalidate_run`, and wakes itself
//! up to do so. Anything a native reads that is not declared that way is a
//! frame that never comes: in a frame loop a missed dependency is one stale
//! frame, here it is a frozen window.

use petal::env::Env;
use petal::stack::StackKey;

use crate::input::{SYM_DT, SYM_FRAME_COUNT, SYM_TIME};

/// When the next frame has to run. See the module docs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Wake {
    /// On the next frame. The last run changed `state` (a click being
    /// applied, an animation in flight), drew random numbers, has not
    /// happened yet, or showed something that moves with the clock.
    NextFrame,
    /// When `time()` reaches this many seconds, unless an event comes first:
    /// the earliest moment an answer the last run got from the clock stops
    /// holding (a toast coming down, a caret's next blink).
    At(f64),
    /// Not until an input event or a change the host reports.
    OnEvent,
}

impl Wake {
    /// Seconds a host may sleep from the clock reading `now`: `Some(0.0)`
    /// for the next frame, `None` for no limit.
    pub fn sleep_for(self, now: f64) -> Option<f64> {
        match self {
            Wake::NextFrame => Some(0.0),
            Wake::At(t) => Some((t - now).max(0.0)),
            Wake::OnEvent => None,
        }
    }
}

/// When `stack_id`'s next frame has to run, going by its last run. Ask after
/// a frame, with the bindings still as that frame left them.
pub fn next_wake(env: &mut Env, stack_id: StackKey) -> Wake {
    if env.run_needed(stack_id) {
        return Wake::NextFrame;
    }
    // The bindings every frame changes. They read the same now as when the
    // run finished, so the gate above cannot see that they are about to move.
    for name in [SYM_TIME, SYM_DT, SYM_FRAME_COUNT] {
        let sym = env.intern_symbol(name);
        if env.last_run_read(stack_id, sym) {
            return Wake::NextFrame;
        }
    }
    match env.next_deadline(stack_id) {
        Some(t) => Wake::At(t),
        None => Wake::OnEvent,
    }
}

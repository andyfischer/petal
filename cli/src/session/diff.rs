//! `petal session diff` — not built yet; this file is its slot.
//!
//! petal session diff [--level text|syntax|ir|flow|state|visual] [--json]:
//! the impact report of the session's changes (P3/P4 of
//! docs/proposals/sessions.html).
//!
//! [`super::handle`] already routes `petal session diff <args>` here with the
//! arguments after the word unparsed (`SessionCommand::Other`); parse them
//! and do the work in this file. `ctx.store` is the open store and
//! `ctx.session()` the selected session.

use super::{Ctx, die};

pub(super) fn handle(_ctx: &Ctx, _args: &[String]) {
    die("'petal session diff' is not implemented yet");
}

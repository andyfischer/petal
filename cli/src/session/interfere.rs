//! `petal session interfere` — not built yet; this file is its slot.
//!
//! petal session interfere <a> <b>: compare two sessions' footprints and
//! reaches (P5).
//!
//! [`super::handle`] already routes `petal session interfere <args>` here with the
//! arguments after the word unparsed (`SessionCommand::Other`); parse them
//! and do the work in this file. `ctx.store` is the open store and
//! `ctx.session()` the selected session.

use super::{Ctx, die};

pub(super) fn handle(_ctx: &Ctx, _args: &[String]) {
    die("'petal session interfere' is not implemented yet");
}

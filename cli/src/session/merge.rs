//! `petal session merge` — not built yet; this file is its slot.
//!
//! petal session merge <a> <b> --into <c>: build a combined session, never
//! committing directly (P5).
//!
//! [`super::handle`] already routes `petal session merge <args>` here with the
//! arguments after the word unparsed (`SessionCommand::Other`); parse them
//! and do the work in this file. `ctx.store` is the open store and
//! `ctx.session()` the selected session.

use super::{Ctx, die};

pub(super) fn handle(_ctx: &Ctx, _args: &[String]) {
    die("'petal session merge' is not implemented yet");
}

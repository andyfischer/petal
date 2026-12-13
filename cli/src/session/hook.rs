//! `petal session hook` — not built yet; this file is its slot.
//!
//! petal session hook ...: the Claude Code PreToolUse hook that redirects
//! Read/Edit/Write of project files through the session when PETAL_SESSION is
//! set.
//!
//! [`super::handle`] already routes `petal session hook <args>` here with the
//! arguments after the word unparsed (`SessionCommand::Other`); parse them
//! and do the work in this file. `ctx.store` is the open store and
//! `ctx.session()` the selected session.

use super::{Ctx, die};

pub(super) fn handle(_ctx: &Ctx, _args: &[String]) {
    die("'petal session hook' is not implemented yet");
}

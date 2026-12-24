//! Three-way merges of base, disk and session content.
//!
//! Commit, rebase and status all ask the same question of a file the
//! session changed: given what the session started from (base), what is on
//! disk now and what the session has, what should the file become? The
//! trivial cases (one side unchanged, both sides equal) are settled here.
//! When both sides changed text, an installed [`MergeHook`] is asked first,
//! which is how core supplies a CST-aware merge without this crate depending
//! on core. A hook that returns [`MergeResult::Declined`] (or no hook) falls
//! back to a line-based diff3.
//!
//! A conflict is only ever reported. Nothing here produces conflict markers,
//! so nothing can write them into a source file.

use std::sync::Arc;

/// The texts of one file for a merge. `session` is "ours", `disk` is
/// "theirs".
#[derive(Debug, Clone, Copy)]
pub struct MergeInput<'a> {
    pub path: &'a str,
    pub base: &'a str,
    pub disk: &'a str,
    pub session: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeResult {
    Merged(String),
    /// Does not merge; the string says why, for the status report.
    Conflict(String),
    /// This merge does not handle the file (a CST merge on a non-Petal
    /// file); try the next one.
    Declined,
}

pub type MergeHook = Arc<dyn Fn(&MergeInput<'_>) -> MergeResult + Send + Sync>;

/// The fallback: diff3 over lines, and where that fails, lists of records
/// matched by their `id` ([`crate::keyed`]: two people adding or moving
/// neighbouring records in one list).
pub fn line_merge(input: &MergeInput<'_>) -> MergeResult {
    match diffy::merge(input.base, input.session, input.disk) {
        Ok(merged) => MergeResult::Merged(merged),
        // What is already there (the disk) comes first; the session's additions after it.
        Err(_) => match crate::keyed::merge(input.path, input.base, input.disk, input.session) {
            crate::keyed::Keyed::Merged(text) => MergeResult::Merged(text),
            crate::keyed::Keyed::Conflict(why) => MergeResult::Conflict(why),
            crate::keyed::Keyed::Declined => MergeResult::Conflict("both sides changed the same lines".into()),
        },
    }
}

/// The outcome of merging one file: the content it should have (`None` =
/// it should not exist), or why it conflicts.
pub(crate) type FileMerge = Result<Option<Vec<u8>>, String>;

/// Merges one file. `None` on any side means the file does not exist there.
pub(crate) fn merge_file(
    hook: Option<&MergeHook>,
    path: &str,
    base: Option<&[u8]>,
    disk: Option<&[u8]>,
    session: Option<&[u8]>,
) -> FileMerge {
    if disk == base || disk == session {
        return Ok(session.map(<[u8]>::to_vec));
    }
    if session == base {
        return Ok(disk.map(<[u8]>::to_vec));
    }
    let (Some(base), Some(disk), Some(session)) = (base, disk, session) else {
        return Err(match (base, disk, session) {
            (None, _, _) => "added on both sides with different content".into(),
            (_, None, _) => "deleted on disk, changed in the session".into(),
            _ => "deleted in the session, changed on disk".into(),
        });
    };
    let (Ok(base), Ok(disk), Ok(session)) = (
        std::str::from_utf8(base),
        std::str::from_utf8(disk),
        std::str::from_utf8(session),
    ) else {
        return Err("binary file changed on both sides".into());
    };
    let input = MergeInput {
        path,
        base,
        disk,
        session,
    };
    let result = match hook.map(|h| h(&input)) {
        Some(MergeResult::Declined) | None => line_merge(&input),
        Some(other) => other,
    };
    match result {
        MergeResult::Merged(text) => Ok(Some(text.into_bytes())),
        MergeResult::Conflict(why) => Err(why),
        MergeResult::Declined => Err("no merge handled the file".into()),
    }
}

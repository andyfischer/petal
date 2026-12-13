//! `petal session interfere <a> <b> [--level <l>] [--json]`: can two
//! sessions be combined?
//!
//! Each session gets its impact report against its own base (as `petal
//! session diff` makes it, and stored the same way), and core's
//! [`interfere`](petal::session_impact::interfere) compares the two: a
//! verdict (independent, textual only, interacting, conflicting), the
//! evidence for it, and advice. The verdict advises whoever merges; it is
//! not a gate (the sessions plan, Q12), so the command exits 0 whatever it
//! says, and non-zero only when it cannot answer.

use petal::session_impact::{self, Interference, Verdict};
use petal_session::SessionStore;

use super::diff::{self, Args, DiffRequest};
use super::{Ctx, die, print_json};

/// The verdict on `a` and `b`, with both reports computed at `level`.
pub(super) fn compare(store: &SessionStore, a: &str, b: &str, req: &DiffRequest) -> Interference {
    let ra = diff::session_impact(store, a, req);
    let rb = diff::session_impact(store, b, req);
    let fa = diff::changed_contents(store, a, &ra);
    let fb = diff::changed_contents(store, b, &rb);
    session_impact::interfere(&ra, &rb, &fa, &fb)
}

/// The human form: the verdict line, the evidence, the advice.
pub(super) fn render(a: &str, b: &str, i: &Interference) -> String {
    let mut out = format!(
        "`{a}` and `{b}`: {}{}\n",
        match i.verdict {
            Verdict::Independent => "independent",
            Verdict::TextualOnly => "textual overlap only",
            Verdict::Interacting => "interacting",
            Verdict::Conflicting => "conflicting",
        },
        if i.auto_merge_safe {
            " (safe to merge automatically)"
        } else {
            ""
        }
    );
    if !i.shared_files.is_empty() {
        out.push_str(&format!("both change: {}\n", i.shared_files.join(", ")));
    }
    for e in &i.evidence {
        out.push_str(&format!("  {:<18} {}: {}\n", e.kind, e.item, e.note));
    }
    out.push_str(&format!("{}\n", i.advice));
    out
}

pub(super) fn json(a: &str, b: &str, i: &Interference) -> serde_json::Value {
    let mut v = serde_json::to_value(i).unwrap_or_default();
    v["a"] = a.into();
    v["b"] = b.into();
    v
}

pub(super) fn handle(ctx: &Ctx, args: &[String]) {
    let parsed = Args::parse("interfere", args, &["--level"], &["--json"]);
    let [a, b] = parsed.positional.as_slice() else {
        die("usage: petal session interfere <a> <b> [--level <level>] [--json]");
    };
    if a == b {
        die("'petal session interfere' compares two different sessions");
    }
    for s in [a, b] {
        super::existing(&ctx.store, s);
    }
    let req = DiffRequest {
        level: diff::parse_level(parsed.value("--level")),
        ..DiffRequest::default()
    };
    let verdict = compare(&ctx.store, a, b, &req);
    if parsed.switch("--json") {
        print_json(&json(a, b, &verdict));
    } else {
        print!("{}", render(a, b, &verdict));
    }
}

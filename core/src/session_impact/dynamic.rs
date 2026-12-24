//! Level 6, dynamic: run the base's program and the session's on the same
//! inputs and compare what each call site emitted.
//!
//! The static level says which emit sites *may* change; this says which
//! *did*, on these inputs. Each side runs in its own `Env` (a program read
//! through that side's layer), starting from the same state document and
//! with the same bindings set before every run, with emit tracing on, so
//! every emitted value carries the call chain that produced it
//! ([`crate::provenance`]). A value is filed under the innermost frame of
//! its chain that is a call in a project file — the line a person wrote —
//! by the same edit-stable id the static level uses, so the two sides line
//! up even though their line numbers differ.
//!
//! A site that changed here but that the static walk did not reach is a
//! hole in the walk; it is listed (`changed_unreached`), never hidden.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use crate::env::RunOutcome;
use crate::source_fs::SourceFs;

use super::flow::Side;
use super::programs;
use super::{Ctx, DynamicImpact, DynamicOpts};

/// What one side emitted and printed.
#[derive(Default)]
struct Capture {
    /// Site id -> the values it emitted, in order, each with its channel.
    by_site: BTreeMap<String, Vec<serde_json::Value>>,
    labels: BTreeMap<String, String>,
    unattributed: Vec<serde_json::Value>,
    printed: Vec<String>,
    dropped: Vec<String>,
}

fn capture(ctx: &Ctx, fs: &Arc<dyn SourceFs>, entry: &Path, d: &DynamicOpts) -> Result<Capture, String> {
    let compiled = programs::compile(ctx, fs, entry, false)?;
    let mut env = compiled.env;
    let pid = compiled.pid;
    // The call table is read off the program this env runs.
    let (ids, labels) = {
        let program = env.get_program(pid).ok_or("program missing")?;
        let side = Side::new(ctx, program, env.native_table(), entry);
        let ids: std::collections::HashMap<crate::program::TermId, String> =
            side.calls.iter().map(|(t, c)| (*t, c.id.clone())).collect();
        let labels: BTreeMap<String, String> =
            side.calls.values().map(|c| (c.id.clone(), c.label.clone())).collect();
        (ids, labels)
    };
    let _scope = env.enter_source_fs();
    let stack = env.create_stack(pid)?;
    let mut out = Capture {
        labels,
        ..Default::default()
    };
    if let Some(doc) = &d.state {
        let loaded = env.load_state_storage(pid, stack, doc)?;
        out.dropped = loaded.dropped;
    }
    env.enable_emit_trace(true);
    for run in 0..d.runs.max(1) {
        for (name, json) in &d.bindings {
            let sym = env.intern_symbol(name);
            let value = env.value_from_storage_json(stack, json)?;
            env.set_binding_for(stack, sym, value);
        }
        if run > 0 {
            env.reset_stack(stack)?;
        }
        match env.run_bounded(stack, d.max_steps)? {
            RunOutcome::Done(_) => {}
            RunOutcome::Yielded { steps } => {
                return Err(format!("run {} did not finish within {steps} steps", run + 1));
            }
        }
        for sym in env.output_channels() {
            let channel = env.symbol_name(sym).unwrap_or("?").to_string();
            let values = env.take_output_buffer(sym);
            let origins = env.take_output_origins(sym);
            for (i, v) in values.iter().enumerate() {
                let json = serde_json::json!({
                    "channel": channel,
                    "value": crate::value::value_to_json_lossy(v, env.heap()),
                });
                let site = origins
                    .get(i)
                    .and_then(|o| o.chain.iter().find_map(|t| ids.get(t)));
                match site {
                    Some(id) => out.by_site.entry(id.clone()).or_default().push(json),
                    None => out.unattributed.push(json),
                }
            }
        }
        out.printed.extend(env.take_output());
    }
    Ok(out)
}

/// Run both sides of `entry` and add what differs to `out`.
pub(crate) fn run(
    ctx: &Ctx,
    entry: &Path,
    d: &DynamicOpts,
    reached: &BTreeSet<String>,
    out: &mut DynamicImpact,
    dropped: &mut BTreeSet<String>,
) {
    let rel = ctx.rel(entry);
    let run_side = |fs: &Arc<dyn SourceFs>, name: &str| -> Result<Capture, String> {
        if !fs.is_file(entry) {
            return Ok(Capture::default());
        }
        capture(ctx, fs, entry, d).map_err(|e| format!("{rel} ({name}): {e}"))
    };
    let (base, session) = match (run_side(&ctx.base, "base"), run_side(&ctx.session, "session")) {
        (Ok(b), Ok(s)) => (b, s),
        (b, s) => {
            out.errors.extend(b.err());
            out.errors.extend(s.err());
            return;
        }
    };
    dropped.extend(session.dropped.iter().cloned());
    let ids: BTreeSet<&String> = base.by_site.keys().chain(session.by_site.keys()).collect();
    for id in ids {
        let label = session
            .labels
            .get(id)
            .or_else(|| base.labels.get(id))
            .cloned()
            .unwrap_or_else(|| id.clone());
        if base.by_site.get(id) != session.by_site.get(id) {
            out.emit_sites_changed.push(label.clone());
            if !reached.contains(id) {
                out.changed_unreached.push(label);
            }
        } else {
            out.emit_sites_same += 1;
        }
    }
    out.printed_changed |= base.printed != session.printed;
    out.unattributed_changed |= base.unattributed != session.unattributed;
}

//! The `petal run --report emits` report: every buffered emit with the call
//! site it came from. This is the "observe" half of the direct-manipulation
//! protocol (docs/features/direct-manipulation.md); `propose-edit` is the
//! "act" half, and the `emit` indices here are what it addresses.

use crate::env::Env;
use crate::program::{Program, ProgramId};
use crate::provenance::{self, ArgKind, ArgSite, CallSite};
use crate::source_map::{ENTRY_FILE, SourceSpan};
use crate::static_value::StaticValue;

/// Build the `--report emits` report: for every channel the run emitted into,
/// each value with its resolved attribution — the frame `pick_frame` chose,
/// the callee name, the call span, and per-argument edit info.
pub(super) fn emit_trace_report(env: &Env, pid: ProgramId) -> serde_json::Value {
    let Some(program) = env.get_program(pid) else {
        return serde_json::json!({ "channels": {} });
    };
    let mut channels = serde_json::Map::new();
    for sym in env.output_channels() {
        let name = env.symbol_name(sym).unwrap_or("<unnamed>").to_string();
        let values = env.output_buffer(sym);
        let origins = env.output_origins(sym);
        let emits: Vec<serde_json::Value> = values
            .iter()
            .enumerate()
            .map(|(i, value)| {
                let mut entry = serde_json::json!({
                    "index": i,
                    "value": crate::value::value_to_json_lossy(value, env.heap()),
                });
                // Origins are index-aligned with values; a run with tracing
                // off (or an emit with nothing to attribute) reports the value
                // alone, which is a legitimate answer.
                let site = origins
                    .get(i)
                    .and_then(|o| provenance::pick_frame(program, &o.chain, ENTRY_FILE))
                    .and_then(|term| CallSite::resolve(program, term));
                if let Some(site) = site {
                    entry["term"] = serde_json::json!(site.term.0);
                    entry["callee"] = serde_json::json!(site.callee);
                    entry["span"] = span_json(&site.span);
                    entry["args"] = serde_json::Value::Array(
                        site.args
                            .iter()
                            .map(|a| arg_site_json(program, a))
                            .collect(),
                    );
                }
                entry
            })
            .collect();
        channels.insert(name, serde_json::Value::Array(emits));
    }
    serde_json::json!({ "channels": channels })
}

/// Add `key` and `native_args` from the speculative baseline to each emit of
/// the `--report emits` report, channel by channel, when the baseline emitted
/// as many values on that channel as the run did (otherwise the indices
/// might not name the same emits, and the channel is left as it was).
pub(super) fn merge_spec_emits(
    report: &mut serde_json::Value,
    spec: &[(String, serde_json::Value)],
) {
    let Some(channels) = report.get_mut("channels").and_then(|c| c.as_object_mut()) else {
        return;
    };
    for (name, emits) in channels.iter_mut() {
        let Some(emits) = emits.as_array_mut() else {
            continue;
        };
        let ours: Vec<&serde_json::Value> = spec
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, e)| e)
            .collect();
        if ours.len() != emits.len() {
            continue;
        }
        for (e, s) in emits.iter_mut().zip(ours) {
            e["key"] = s["key"].clone();
            e["native_args"] = s["native_args"].clone();
        }
    }
}

/// One argument of a resolved call, as the report's JSON: where it is written,
/// how editable it is, and where an edit would land.
fn arg_site_json(program: &Program, arg: &ArgSite) -> serde_json::Value {
    serde_json::json!({
        "index": arg.index,
        "kind": match arg.kind {
            ArgKind::Literal => "literal",
            ArgKind::Binding => "binding",
            ArgKind::Computed => "computed",
        },
        "value": arg.value.as_ref().map(static_value_json),
        "span": span_json(&arg.span),
        "editable_span": span_json(&arg.editable_span(program)),
    })
}

/// A `SourceSpan` as JSON (`null` for an unmapped one): 1-based line/column
/// plus char offsets, both ends.
pub(super) fn span_json(span: &Option<SourceSpan>) -> serde_json::Value {
    match span {
        Some(s) => serde_json::json!({
            "start": { "line": s.start.line, "column": s.start.column, "offset": s.start.offset },
            "end": { "line": s.end.line, "column": s.end.column, "offset": s.end.offset },
        }),
        None => serde_json::Value::Null,
    }
}

/// A scalar `StaticValue` as a JSON value; composites render as source text.
fn static_value_json(v: &StaticValue) -> serde_json::Value {
    match v {
        StaticValue::Str(s) => serde_json::json!(s),
        StaticValue::Int(n) => serde_json::json!(n),
        StaticValue::Float(f) => serde_json::json!(f),
        StaticValue::Bool(b) => serde_json::json!(b),
        StaticValue::Nil => serde_json::Value::Null,
        other => serde_json::json!(other.to_source()),
    }
}

/// Human-readable `--report emits` output: a header per channel, one line per
/// emit with its callee and line, and an indented line per editable argument.
pub(super) fn print_emit_trace_text(report: &serde_json::Value) {
    let empty = serde_json::Map::new();
    let channels = report
        .get("channels")
        .and_then(|c| c.as_object())
        .unwrap_or(&empty);
    println!();
    if channels.is_empty() {
        println!("Emitted values: none.");
        return;
    }
    for (name, emits) in channels {
        let emits = emits.as_array().map(Vec::as_slice).unwrap_or(&[]);
        println!(
            "Channel '{}' ({} emit{}):",
            name,
            emits.len(),
            if emits.len() == 1 { "" } else { "s" }
        );
        for e in emits {
            let idx = e.get("index").and_then(|v| v.as_u64()).unwrap_or(0);
            let callee = e
                .get("callee")
                .and_then(|v| v.as_str())
                .unwrap_or("<unattributed>");
            let line = e
                .pointer("/span/start/line")
                .and_then(|v| v.as_u64())
                .map(|l| format!(" [line {}]", l))
                .unwrap_or_default();
            let value = e.get("value").map(|v| v.to_string()).unwrap_or_default();
            println!("  [{}] {}{} <- {}", idx, callee, line, value);
            if let Some(raw) = e.get("native_args").and_then(|v| v.as_array()) {
                let raw: Vec<String> = raw.iter().map(|v| v.to_string()).collect();
                println!("      native args: [{}]", raw.join(", "));
            }
            for a in e
                .get("args")
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
            {
                let ai = a.get("index").and_then(|v| v.as_u64()).unwrap_or(0);
                let kind = a.get("kind").and_then(|v| v.as_str()).unwrap_or("?");
                let av = a.get("value").filter(|v| !v.is_null());
                let at = a
                    .pointer("/editable_span/start/line")
                    .and_then(|v| v.as_u64())
                    .map(|l| format!(" (edit line {})", l))
                    .unwrap_or_default();
                match av {
                    Some(v) => println!("      arg {}: {} = {}{}", ai, kind, v, at),
                    None => println!("      arg {}: {}", ai, kind),
                }
            }
        }
    }
}

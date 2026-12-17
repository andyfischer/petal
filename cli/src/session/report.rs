//! The human form of an impact report, as `petal session diff` and `merge`
//! print it.

use petal::session_impact::ImpactReport;

/// Items, at most `max` of them, then "and N more".
fn list(items: &[String], max: usize) -> String {
    let mut s = items
        .iter()
        .take(max)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if items.len() > max {
        s.push_str(&format!(", and {} more", items.len() - max));
    }
    s
}

/// The human form of a report: the summary paragraph, then a section per
/// level that has something to say.
pub(super) fn render(r: &ImpactReport, hunks: bool) -> String {
    let mut out = String::new();
    let head = match (&r.session, r.rev) {
        (Some(s), Some(rev)) => format!("session `{s}` @ rev {rev}: "),
        _ => String::new(),
    };
    out.push_str(&format!("{head}{}\n", r.summary));
    if r.files.is_empty() {
        out.push_str("\nno changes\n");
        return out;
    }

    out.push_str("\nfiles:\n");
    for f in &r.files {
        let mut what = Vec::new();
        if f.opaque {
            what.push("opaque".to_string());
        }
        if f.binary {
            what.push("binary".to_string());
        }
        if let Some(c) = f.change {
            what.push(match c {
                "none" => "layout only".to_string(),
                "values" => "values only".to_string(),
                "constructs" => "structural".to_string(),
                "full" => match &f.full_reason {
                    Some(why) => format!("unclassified: {why}"),
                    None => "unclassified".to_string(),
                },
                other => other.to_string(),
            });
        }
        let what = if what.is_empty() {
            String::new()
        } else {
            format!("  ({})", what.join(", "))
        };
        out.push_str(&format!("  {:<9} {}{what}\n", f.status, f.path));
        for v in &f.values {
            out.push_str(&format!(
                "      {} {} -> {}  (line {}{})\n",
                v.path.as_deref().unwrap_or(&v.decl),
                v.old,
                v.new,
                v.line,
                if v.config { ", setting" } else { "" }
            ));
        }
        for c in &f.constructs {
            out.push_str(&format!(
                "      {} {} {}  (line {})\n",
                c.edit, c.kind, c.decl, c.line
            ));
        }
        if hunks {
            for h in &f.hunks {
                out.push_str(&format!(
                    "      @@ -{},{} +{},{} @@\n",
                    h.old_start, h.old_lines, h.new_start, h.new_lines
                ));
                for line in &h.lines {
                    out.push_str(&format!("      {line}\n"));
                }
            }
        }
    }

    if !r.changed_decls.is_empty() {
        out.push_str(&format!(
            "\nchanged declarations: {}\n",
            list(&r.changed_decls, 20)
        ));
    }
    for p in &r.programs {
        let mut bits = Vec::new();
        if let Some(e) = &p.base_error {
            bits.push(format!("base does not compile: {e}"));
        }
        if let Some(e) = &p.session_error {
            bits.push(format!("session does not compile: {e}"));
        }
        match (p.ir_equal, p.ir_identical) {
            (Some(true), Some(true)) => bits.push("IR identical".into()),
            (Some(true), _) => bits.push("IR equal modulo names (a no-op refactor)".into()),
            (Some(false), _) if !p.differing_functions.is_empty() => bits.push(format!(
                "IR differs in {}",
                list(&p.differing_functions, 10)
            )),
            (Some(false), _) => bits.push("IR differs".into()),
            _ => {}
        }
        out.push_str(&format!("program {}: {}\n", p.entry, bits.join("; ")));
    }
    if let (Some(fp), Some(reach)) = (&r.footprint, &r.reach) {
        out.push_str(&format!("\nwrites: {}\n", list(&fp.decls, 20)));
        out.push_str(&format!(
            "reaches: {} declaration(s){}\n",
            reach.decls.len(),
            if reach.decls.is_empty() {
                String::new()
            } else {
                format!(": {}", list(&reach.decls, 20))
            }
        ));
        if !reach.state_keys.is_empty() {
            out.push_str(&format!("reaches state: {}\n", list(&reach.state_keys, 20)));
        }
    }
    if let Some(un) = &r.unchanged_guaranteed {
        out.push_str(&format!(
            "guaranteed unchanged: {} of {} declarations",
            un.decls, un.decls_total
        ));
        if un.emit_sites_total > 0 {
            out.push_str(&format!(
                ", {} of {} emit sites",
                un.emit_sites, un.emit_sites_total
            ));
        }
        out.push('\n');
    }
    if let Some(st) = &r.state {
        let mut bits = Vec::new();
        if !st.added.is_empty() {
            bits.push(format!("added {}", st.added.join(", ")));
        }
        if !st.removed.is_empty() {
            bits.push(format!("removed {}", st.removed.join(", ")));
        }
        for rn in &st.renamed {
            bits.push(format!("renamed {} -> {}", rn.from, rn.to));
        }
        if !st.written_by_reach.is_empty() {
            bits.push(format!(
                "written by reached code: {}",
                st.written_by_reach.join(", ")
            ));
        }
        if !st.transfer.lost.is_empty() {
            bits.push(format!(
                "a running program would lose {}",
                st.transfer.lost.join(", ")
            ));
        }
        if !bits.is_empty() {
            out.push_str(&format!("state: {}\n", bits.join("; ")));
        }
    }
    if let Some(v) = &r.visible
        && !v.reached.is_empty()
    {
        out.push_str(&format!("emit sites reached: {}\n", list(&v.reached, 20)));
    }
    if let Some(d) = &r.dynamic {
        out.push_str(&format!(
            "dynamic ({} run(s) on {}): {} site(s) changed{}{}\n",
            d.runs,
            d.inputs.as_deref().unwrap_or("the given inputs"),
            d.emit_sites_changed.len(),
            if d.emit_sites_changed.is_empty() {
                String::new()
            } else {
                format!(": {}", list(&d.emit_sites_changed, 20))
            },
            if d.printed_changed {
                "; printed output differs"
            } else {
                ""
            }
        ));
        if !d.changed_unreached.is_empty() {
            out.push_str(&format!(
                "  changed without being statically reached: {}\n",
                list(&d.changed_unreached, 20)
            ));
        }
        for e in &d.errors {
            out.push_str(&format!("  run error: {e}\n"));
        }
    }
    if let Some(e) = &r.effects {
        for n in &e.new_natives {
            out.push_str(&format!(
                "newly calls {}{}\n",
                n.name,
                if n.effects.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", n.effects.join(", "))
                }
            ));
        }
        if !e.dropped_natives.is_empty() {
            out.push_str(&format!(
                "no longer calls {}\n",
                e.dropped_natives.join(", ")
            ));
        }
    }
    if !r.caveats.is_empty() {
        out.push_str("\ncaveats:\n");
        for c in &r.caveats {
            let at =
                c.at.as_ref()
                    .or(c.decl.as_ref())
                    .map(|a| format!(" {a}"))
                    .unwrap_or_default();
            out.push_str(&format!("  {}{at}: {}\n", c.kind, c.note));
        }
    }
    out
}

//! Whether two sessions can be combined: the classic non-interference
//! check, over the footprints and reaches of their impact reports.
//!
//! | Verdict | When |
//! |---|---|
//! | independent | neither footprint meets the other's reach, and no hunks overlap |
//! | textual only | hunks overlap (neighbouring declarations), nothing else does |
//! | interacting | one session writes what the other's writes can reach |
//! | conflicting | both write one declaration or literal, differently |
//!
//! The verdict is advice to whoever merges, not a gate: it says what the
//! evidence is and how sure it is. A caveat of one report that lands in the
//! other's footprint or reach means the static answer is not the whole
//! story there; the verdict stands, but [`Interference::auto_merge_safe`] is
//! off and the advice says to run the dynamic check.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::source_map::FileId;

use super::text::{construct_decl, kind_label};
use super::{ImpactReport, module_of};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Independent,
    TextualOnly,
    Interacting,
    Conflicting,
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Independent => "independent",
            Verdict::TextualOnly => "textual_only",
            Verdict::Interacting => "interacting",
            Verdict::Conflicting => "conflicting",
        }
    }
}

/// One reason for the verdict.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Evidence {
    /// `same_literal` (both set it, to different values), `same_decl` (both
    /// changed it, differently), `identical_edit` (both made the same
    /// change: not a conflict), `a_reaches_b` / `b_reaches_a` (one writes
    /// what the other's writes reach), `overlapping_hunks`, `same_file`
    /// (one side deleted or added a file the other changed), `caveat`.
    pub kind: &'static str,
    /// What it is about: a declaration, a state slot, an emit site, a file.
    pub item: String,
    pub note: String,
}

/// The verdict on combining two sessions, with its evidence.
#[derive(Debug, Clone, Serialize)]
pub struct Interference {
    pub verdict: Verdict,
    pub evidence: Vec<Evidence>,
    /// Files both sessions changed.
    pub shared_files: Vec<String>,
    /// Independent, both reports reached the flow level, no caveat of
    /// either lands in the other's footprint or reach, and neither has a
    /// caveat without a declaration (an opaque or manifest file, a compile
    /// or run error, an unanalyzed source): merging in either
    /// order gives the same program as applying both.
    pub auto_merge_safe: bool,
    /// One paragraph for whoever merges.
    pub advice: String,
}

/// Compare two sessions' reports. `a_files` and `b_files` are each
/// session's content of the files it changed, keyed by the report's path
/// (`None` = deleted): what tells an identical edit from a conflicting one
/// when both sessions changed the same declaration.
pub fn interfere(
    a: &ImpactReport,
    b: &ImpactReport,
    a_files: &BTreeMap<String, Option<String>>,
    b_files: &BTreeMap<String, Option<String>>,
) -> Interference {
    let mut ev: Vec<Evidence> = Vec::new();
    let changed = |r: &ImpactReport| -> BTreeSet<String> {
        r.files
            .iter()
            .filter(|f| f.status != "unchanged")
            .map(|f| f.path.clone())
            .collect()
    };
    let shared: Vec<String> = changed(a).intersection(&changed(b)).cloned().collect();
    let mut conflicting = false;
    let mut textual = false;

    // Whole files: a deletion or an addition on either side of a shared file.
    for path in &shared {
        let fa = a.files.iter().find(|f| &f.path == path).unwrap();
        let fb = b.files.iter().find(|f| &f.path == path).unwrap();
        let (ca, cb) = (a_files.get(path), b_files.get(path));
        if ca.is_some() && ca == cb {
            ev.push(Evidence {
                kind: "identical_edit",
                item: path.clone(),
                note: format!("both sessions leave {path} with the same content"),
            });
            continue;
        }
        if fa.status != "modified" || fb.status != "modified" {
            conflicting = true;
            ev.push(Evidence {
                kind: "same_file",
                item: path.clone(),
                note: format!("{path} is {} in one session and {} in the other", fa.status, fb.status),
            });
            continue;
        }
        let overlap = fa.hunks.iter().any(|ha| {
            fb.hunks.iter().any(|hb| {
                let (a0, a1) = (ha.old_start, ha.old_start + ha.old_lines.max(1));
                let (b0, b1) = (hb.old_start, hb.old_start + hb.old_lines.max(1));
                a0 <= b1 && b0 <= a1
            })
        });
        if overlap {
            textual = true;
            ev.push(Evidence {
                kind: "overlapping_hunks",
                item: path.clone(),
                note: format!("both sessions changed lines of {path} within a few lines of each other"),
            });
        }
    }

    // Literals both set.
    let empty = Vec::new();
    let lits = |r: &ImpactReport| r.footprint.as_ref().map(|f| &f.literals).unwrap_or(&empty).clone();
    let (la, lb) = (lits(a), lits(b));
    let mut literal_decls: BTreeSet<String> = BTreeSet::new();
    for x in &la {
        for y in lb.iter().filter(|y| y.decl == x.decl && y.at == x.at) {
            literal_decls.insert(x.decl.clone());
            if x.new == y.new {
                ev.push(Evidence {
                    kind: "identical_edit",
                    item: format!("{} {}", x.decl, x.at),
                    note: format!("both set it to {}", y.new),
                });
            } else {
                conflicting = true;
                ev.push(Evidence {
                    kind: "same_literal",
                    item: format!("{} {}", x.decl, x.at),
                    note: format!("A sets it to {}, B to {} (was {})", x.new, y.new, x.old),
                });
            }
        }
    }

    // Declarations both wrote.
    let decls = |r: &ImpactReport| -> BTreeSet<String> {
        r.footprint.as_ref().map(|f| f.decls.iter().cloned().collect()).unwrap_or_else(|| r.changed_decls.iter().cloned().collect())
    };
    let (da, db) = (decls(a), decls(b));
    let structural = |r: &ImpactReport, d: &str| r.files.iter().any(|f| f.constructs.iter().any(|c| c.decl == d));
    let both: BTreeSet<String> = da.intersection(&db).cloned().collect();
    for d in &both {
        let literal_only = !structural(a, d) && !structural(b, d);
        if literal_only {
            // Both edited literals of one declaration: the same literal is
            // handled above; different literals compose.
            if !literal_decls.contains(d) {
                textual = true;
                ev.push(Evidence {
                    kind: "overlapping_hunks",
                    item: d.clone(),
                    note: format!("both sessions set literals of {d}, different ones"),
                });
            }
            continue;
        }
        let (ta, tb) = (decl_text(a_files, d), decl_text(b_files, d));
        if ta.is_some() && ta == tb {
            ev.push(Evidence {
                kind: "identical_edit",
                item: d.clone(),
                note: format!("both sessions changed {d} the same way"),
            });
        } else {
            conflicting = true;
            ev.push(Evidence {
                kind: "same_decl",
                item: d.clone(),
                note: format!("both sessions changed {d}, differently"),
            });
        }
    }

    // One writes what the other's writes reach.
    let mut interacting = false;
    let sets = |r: &ImpactReport| -> (BTreeSet<String>, BTreeSet<String>) {
        let mut fp = BTreeSet::new();
        let mut reach = BTreeSet::new();
        if let Some(f) = &r.footprint {
            fp.extend(f.decls.iter().map(|d| format!("decl {d}")));
            fp.extend(f.state_keys.iter().map(|d| format!("state {d}")));
            fp.extend(f.emit_site_ids.iter().map(|d| format!("emit {d}")));
        }
        if let Some(rc) = &r.reach {
            reach.extend(rc.decls.iter().map(|d| format!("decl {d}")));
            reach.extend(rc.state_keys.iter().map(|d| format!("state {d}")));
            reach.extend(rc.emit_site_ids.iter().map(|d| format!("emit {d}")));
        }
        (fp, reach)
    };
    let ((fa, ra), (fb, rb)) = (sets(a), sets(b));
    let both_items: BTreeSet<String> = both.iter().map(|d| format!("decl {d}")).collect();
    for (kind, fp, reach, who, other) in [("b_reaches_a", &fa, &rb, "A", "B"), ("a_reaches_b", &fb, &ra, "B", "A")] {
        for item in fp.intersection(reach) {
            if both_items.contains(item) {
                continue;
            }
            interacting = true;
            ev.push(Evidence {
                kind,
                item: item.clone(),
                note: format!("{who} writes {item}, which {other}'s changes can reach"),
            });
        }
    }

    // Caveats that land in the other session's territory.
    let mut caveat_hit = false;
    let territory = |fp: &BTreeSet<String>, reach: &BTreeSet<String>| -> BTreeSet<String> {
        fp.union(reach).filter_map(|s| s.strip_prefix("decl ").map(str::to_string)).collect()
    };
    let (ta, tb) = (territory(&fa, &ra), territory(&fb, &rb));
    // A caveat with no declaration (a changed file Petal does not analyze,
    // a manifest change, a program that does not compile or run, a source
    // no program includes) has no territory to intersect: the analysis has
    // a hole of unknown size, which an automatic merge must not ignore.
    let mut unscoped_hit = false;
    for (r, other, who) in [(a, &tb, "A"), (b, &ta, "B")] {
        for c in &r.caveats {
            if c.decl.is_none() {
                unscoped_hit = true;
                ev.push(Evidence {
                    kind: "caveat",
                    item: c.at.clone().unwrap_or_else(|| c.kind.to_string()),
                    note: format!("{who}'s analysis has a gap ({}: {})", c.kind, c.note),
                });
                continue;
            }
            if let Some(d) = &c.decl
                && other.contains(d)
            {
                caveat_hit = true;
                ev.push(Evidence {
                    kind: "caveat",
                    item: d.clone(),
                    note: format!("{who}'s analysis is not exact at {d} ({}: {})", c.kind, c.note),
                });
            }
        }
    }

    let verdict = if conflicting {
        Verdict::Conflicting
    } else if interacting {
        Verdict::Interacting
    } else if textual {
        Verdict::TextualOnly
    } else {
        Verdict::Independent
    };
    let flow_known = a.reach.is_some() && b.reach.is_some();
    let auto_merge_safe =
        verdict == Verdict::Independent && flow_known && !caveat_hit && !unscoped_hit;
    let mut advice = match verdict {
        Verdict::Independent => "The sessions are independent: neither writes anything the other's changes can reach, and their edits do not touch the same lines. Merging them in either order should give the program both describe.".to_string(),
        Verdict::TextualOnly => "The sessions touch neighbouring text but not each other's meaning. A declaration-level merge should combine them; check that each half's IR is unchanged by the merge.".to_string(),
        Verdict::Interacting => "The sessions interact: one writes something the other's changes can reach. Build the combined session and compare it with each alone (a dynamic diff on recorded inputs shows where the combination differs from the sum of the two).".to_string(),
        Verdict::Conflicting => "The sessions conflict: both write the same declaration or literal, differently. Choose between their intents (their purposes and edit logs say what each wanted) before merging.".to_string(),
    };
    if !flow_known {
        advice.push_str(" One of the reports stops before the flow level, so reach was not compared; rerun at --level flow or higher.");
    }
    if unscoped_hit {
        advice.push_str(" One report has a gap the analysis cannot place (a non-Petal or manifest file, or a program that does not compile or run), so it cannot say the sessions are independent there: check the combined result before trusting it.");
    }
    if caveat_hit {
        advice.push_str(" A caveat of one session lands in the other's footprint or reach, so the static answer is not the whole story there: run the dynamic check before trusting it.");
    }
    advice.push_str(" This is advice, not a gate.");

    Interference {
        verdict,
        evidence: ev,
        shared_files: shared,
        auto_merge_safe,
        advice,
    }
}

/// The text of declaration `decl` (`path::name`) in a session's files.
fn decl_text(files: &BTreeMap<String, Option<String>>, decl: &str) -> Option<String> {
    for (path, content) in files {
        let Some(src) = content else { continue };
        let module = module_of(path);
        if !decl.starts_with(&format!("{module}::")) {
            continue;
        }
        let Ok(cons) = crate::source_diff::top_level_constructs(src, FileId(0)) else {
            continue;
        };
        let chars: Vec<char> = src.chars().collect();
        let mut parts = Vec::new();
        for c in cons {
            if construct_decl(module, c.kind, c.name.as_deref()) == decl {
                let (s, e) = (c.span.start.offset as usize, (c.span.end.offset as usize).min(chars.len()));
                parts.push(format!("{} {}", kind_label(c.kind), chars[s.min(e)..e].iter().collect::<String>()));
            }
        }
        if !parts.is_empty() {
            return Some(parts.join("\n"));
        }
    }
    None
}

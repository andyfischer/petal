//! What `petal solve` prints: the edits, where the goals end up, what else
//! moved, and the command to run next.

use serde_json::Value as Json;

use super::{display_path, fmt_num, print_explain};
use crate::cold_sort::ColdSort;

fn list<'a>(v: &'a Json, key: &str) -> &'a [Json] {
    v[key].as_array().map_or(&[], Vec::as_slice)
}

fn plural(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// Whether the report has an answer that reaches every goal, or the goals
/// hold already.
pub fn reached(r: &Json) -> bool {
    let goals = list(r, "goals");
    list(r, "alternatives").iter().any(|a| a["verified"] == true)
        || (!goals.is_empty() && goals.iter().all(|g| g["holds_at_baseline"] == true))
}

/// `orrery.ptl:24  FIRST_ARM  27.0 -> 17.27`, aligned.
fn edits(a: &Json) -> Vec<String> {
    let rows: Vec<(String, String, String)> = list(a, "changes")
        .iter()
        .map(|c| {
            let file = c["path"].as_str().map_or_else(|| "line".to_string(), display_path);
            let name = match (c["binding"].as_str(), c["site"].as_str(), c["function"].as_str()) {
                // A field or an item of a record is named with the record.
                (Some(b), Some(s), _) if s.starts_with(['.', '[']) => format!("{b}{s}"),
                (_, Some(s), _) => s.to_string(),
                (Some(b), None, _) => b.rsplit("::").next().unwrap_or(b).to_string(),
                (None, None, Some(f)) => format!("in fn {f}"),
                _ => "number".into(),
            };
            let text = |k: &str| c[k].as_str().unwrap_or("?").to_string();
            (format!("{file}:{}", c["line"]), name, format!("{} -> {}", text("old_text"), text("new_text")))
        })
        .collect();
    let width = |f: &dyn Fn(&(String, String, String)) -> usize| rows.iter().map(f).max().unwrap_or(0);
    let (w0, w1) = (width(&|x| x.0.chars().count()), width(&|x| x.1.chars().count()));
    rows.iter().map(|(a, b, c)| format!("  {a:<w0$}  {b:<w1$}  {c}")).collect()
}

/// What a goal asks for: `616`, `<= 3`, `in 1..2`.
fn asked(g: &Json) -> String {
    if !g["at_most"].is_null() {
        format!("<= {}", fmt_num(&g["at_most"]))
    } else if !g["at_least"].is_null() {
        format!(">= {}", fmt_num(&g["at_least"]))
    } else if !g["within"].is_null() {
        format!("in {}..{}", fmt_num(&g["within"][0]), fmt_num(&g["within"][1]))
    } else {
        fmt_num(&g["target"])
    }
}

/// A goal's name: as it was given, else its channel and place.
fn name_of(g: &Json) -> String {
    if let Some(n) = g["name"].as_str() {
        return n.to_string();
    }
    let path: Vec<String> =
        list(g, "path").iter().map(|p| p.as_str().map_or_else(|| p.to_string(), str::to_string)).collect();
    let dot = if path.is_empty() { "" } else { "." };
    format!("{}[{}]{dot}{}", g["channel"].as_str().unwrap_or("?"), g["emit"], path.join("."))
}

/// Where every goal ends up under `a`, a line each; a `--keep` is one line.
fn outcome(r: &Json, a: &Json) -> Vec<String> {
    let (achieved, misses) = (list(a, "achieved"), list(a, "misses"));
    let mut lines = Vec::new();
    // (name, numbers, largest move, all within tolerance)
    let mut kept: Vec<(String, usize, f64, bool)> = Vec::new();
    // (pattern, what it asks, numbers, least, most, worst miss)
    let mut groups: Vec<(String, String, usize, f64, f64, f64)> = Vec::new();
    for (i, g) in list(r, "goals").iter().enumerate() {
        let miss = misses.get(i).and_then(Json::as_f64).unwrap_or(f64::INFINITY);
        let range = ["at_most", "at_least", "within"].iter().any(|k| !g[*k].is_null());
        let holds = miss <= if range { 0.0 } else { g["tolerance"].as_f64().unwrap_or(0.0) };
        if let Some(k) = g["keep"].as_str() {
            let at = kept.iter().position(|x| x.0 == k).unwrap_or_else(|| {
                kept.push((k.to_string(), 0, 0.0, true));
                kept.len() - 1
            });
            let x = &mut kept[at];
            *x = (x.0.clone(), x.1 + 1, x.2.max(miss), x.3 && holds);
            continue;
        }
        if let Some(name) = g["group"].as_str() {
            let (name, ask) = (name.to_string(), asked(g));
            let at = groups.iter().position(|x| x.0 == name && x.1 == ask).unwrap_or_else(|| {
                groups.push((name, ask, 0, f64::INFINITY, f64::NEG_INFINITY, 0.0));
                groups.len() - 1
            });
            let v = achieved.get(i).and_then(Json::as_f64).unwrap_or(f64::NAN);
            let x = &mut groups[at];
            (x.2, x.3, x.4) = (x.2 + 1, x.3.min(v), x.4.max(v));
            if !holds {
                x.5 = x.5.max(miss);
            }
            continue;
        }
        let got = achieved.get(i).map_or_else(|| "?".into(), fmt_num);
        let verdict = if holds { String::new() } else { format!("  MISSES by {}", fmt_num(&serde_json::json!(miss))) };
        lines.push(format!("  {}: {} -> {got}  (wanted {}){verdict}", name_of(g), fmt_num(&g["baseline"]), asked(g)));
    }
    let text = |v: f64| fmt_num(&serde_json::json!(v));
    for (name, ask, n, lo, hi, worst) in groups {
        let verdict = if worst > 0.0 { format!("  MISSES by {}", text(worst)) } else { String::new() };
        lines.push(format!("  {name}: {n} numbers, now {} to {}  (wanted {ask}){verdict}", text(lo), text(hi)));
    }
    for (name, n, worst, ok) in kept {
        let what = match (ok, worst > 0.0) {
            (true, false) => "stays exactly".to_string(),
            (true, true) => format!("stays, within {worst:.2e}"),
            (false, _) => format!("MOVES by {}", fmt_num(&serde_json::json!(worst))),
        };
        lines.push(format!("  {name}: {what}{}", if n > 1 { format!(" ({n} numbers)") } else { String::new() }));
    }
    lines
}

/// What else moved noticeably, the most first.
fn also_moved(a: &Json) -> Option<String> {
    let mut items: Vec<(f64, String)> = list(&a["collateral"], "items")
        .iter()
        .map(|c| {
            let by = c["max_move"].as_f64().unwrap_or(f64::INFINITY);
            let name = c["name"].as_str().or_else(|| c["label"].as_str()).unwrap_or("?");
            (by, name.to_string())
        })
        .filter(|(by, _)| *by >= 0.005)
        .collect();
    if items.is_empty() {
        return None;
    }
    items.cold_sort_by(|a, b| b.0.total_cmp(&a.0));
    let n = items.len();
    let mut out: Vec<String> = items
        .iter()
        .take(8)
        .map(|(by, name)| if by.is_finite() { format!("{name} ({by:.2})") } else { format!("{name} (gone)") })
        .collect();
    if n > 8 {
        out.push(format!("and {} more", n - 8));
    }
    Some(out.join(", "))
}

/// Print a [`propose`](super::propose) report as `petal solve` does.
/// `command` is the command line it answers, without `--apply`.
pub fn print_solve(r: &Json, command: &str) {
    // Beside an answer, an attempt that missed is noise.
    let found = list(r, "alternatives").iter().any(|a| a["verified"] == true);
    let alts: Vec<&Json> =
        list(r, "alternatives").iter().filter(|a| !found || a["verified"] == true).collect();
    let diag = &r["diagnostics"];
    for w in list(diag, "warnings").iter().filter_map(Json::as_str).filter(|w| !w.contains("already hold")) {
        println!("warning: {w}");
    }
    let suppressed: Vec<&str> = list(diag, "suppressed").iter().filter_map(Json::as_str).collect();
    if !suppressed.is_empty() {
        println!("not called while solving: {}", suppressed.join(", "));
    }
    let cost = format!(
        "{} in {:.1} s",
        plural(diag["runs"].as_u64().unwrap_or(0) as usize, "run"),
        diag["wall_ms"].as_f64().unwrap_or(0.0) / 1000.0
    );
    let Some(&best) = alts.first() else {
        if reached(r) {
            println!("Nothing to change: every goal holds already.");
        } else {
            println!("No number that may change moves the goals ({cost}).");
            print_next_after_miss(diag, command);
        }
        return print_explain(r);
    };
    if found {
        println!("Reaches every goal, checked by running it:");
    } else {
        println!("No answer reaches every goal. The closest:");
    }
    for l in edits(best) {
        println!("{l}");
    }
    println!("Then:");
    for l in outcome(r, best) {
        println!("{l}");
    }
    match also_moved(best) {
        Some(m) => println!("Also moves (by): {m}"),
        None => println!("Nothing else moves."),
    }
    for (key, what) in [
        ("regime_changed", "The program takes another branch somewhere with these numbers."),
        ("rng_order_changed", "Random draws come out in another order with these numbers."),
        ("stateful", "A changed number feeds `state`: later frames differ too."),
    ] {
        if best[key] == true {
            println!("{what}");
        }
    }
    for rej in list(best, "rejections") {
        println!("{}", super::rejection_line(rej));
    }
    for (i, a) in alts.iter().enumerate().skip(1) {
        let also = also_moved(a).map_or_else(|| "nothing else moves".into(), |m| format!("also moves {m}"));
        println!("Or, number {}:", i + 1);
        for l in edits(a) {
            println!("{l}");
        }
        println!("  {also}");
    }
    print_explain(r);
    println!("({cost})");
    if let Some(files) = r["applied"]["files"].as_array() {
        let files: Vec<String> = files.iter().filter_map(Json::as_str).map(display_path).collect();
        println!("Written to {}.", files.join(", "));
    } else if found {
        println!("Write it with `{command} --apply`");
        if alts.len() > 1 {
            println!("or another with `{command} --apply --pick 2`");
        }
        println!("If it changes a number that should stay, add --deny NAME, or --allow NAME for each that may change.");
    } else {
        print_next_after_miss(diag, command);
    }
}

fn print_next_after_miss(diag: &Json, command: &str) {
    if diag["stopped_by"] == "wall" {
        println!("It ran out of time; give it longer with `{command} --max-wall 60`");
    }
    println!("See which numbers were considered, and why others were not, with `{command} --explain`");
}

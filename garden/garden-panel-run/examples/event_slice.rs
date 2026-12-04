//! RESEARCH TOOL (event-runtime research, docs/dev/event-runtime-research.md):
//! how much of a program a single click really needs to re-run, and how much
//! of that the dataflow graph knows before the program runs.
//!
//!   event_slice <app.ptl> "x,y;x,y;..." [--json]
//!
//! For the app:
//!
//! - **(A) Static keys.** Every call in the app's own file whose dependency
//!   mask reads `POINTER` or `KEYBOARD` is a site that listens to input. The
//!   masks of its arguments (the rect or id it asks about) say how its key is
//!   known: `static` (constants and the viewport only: the compiler could
//!   route an event to it), `data` (state, cells or host data, but no input:
//!   routable from the last run's values), `input` (the key itself moves with
//!   the pointer, keyboard or clock), `unknown` (a call the analysis cannot
//!   resolve), or `global` (no key at all: `mouse_x()`, `mouse_pressed(0)`,
//!   reached by every event). Counted by site and by calls executed in a run.
//!
//! For each click point, with the pointer first moved there and left to
//! settle (so the hover and the click are measured apart):
//!
//! - **(B) The ideal slice.** The execution trace of each run of the instant
//!   (press, release, then runs until state settles, at most 4) is aligned
//!   with the run before it, event by event, by (term, occurrence). An event
//!   *must run* when an input or its result differs from the aligned one, or
//!   it has none (control flow changed). That is what a perfect term-level
//!   incremental runtime would re-execute; the rest it could skip.
//! - **(C) State.** The `state` declarations whose written value changed, and
//!   how many terms of the program read them: the static readers a click's
//!   writes reach.
//! - **(D) The memo.** The same instant under the `replay` policy: scopes
//!   re-run (misses + records) against scopes replayed (hits).
use petal::native_fn::InputClasses;
use petal::policy::RunPolicy;
use petal::program::{TermId, TermOp};
use petal::source_map::ENTRY_FILE;
use petal::static_classify::dep_classes::Deps;
use petal_ui_headless::harness::Headless;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

#[derive(Clone)]
struct Ev {
    term: TermId,
    occ: u32,
    ins: u64,
    out: u64,
    /// A value it read or made was collected before it could be shown.
    lost: bool,
}

fn h(s: &str) -> u64 {
    let mut x = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut x);
    x.finish()
}

/// The trace of the run just made, as hashed events, and how many values
/// had been collected before they could be read.
fn capture(ui: &mut Headless) -> (Vec<Ev>, usize) {
    let stack = ui.stack_id();
    let heap = ui.env.heap_for(stack).unwrap();
    let mut occ: HashMap<TermId, u32> = HashMap::new();
    let collected = std::cell::Cell::new(0usize);
    let show = |v: &petal::value::Value| {
        // A `var` cell is a fresh box every run: its identity is not a value.
        if matches!(v, petal::value::Value::Cell(_)) {
            return "<cell>".to_string();
        }
        if heap.is_live(*v) {
            petal::value::value_to_display_string(v, heap)
        } else {
            collected.set(collected.get() + 1);
            format!("<collected {}>", collected.get()) // never equal: counts as changed
        }
    };
    let mut out = Vec::new();
    for e in ui.env.trace().events() {
        let o = occ.entry(e.term_id).or_insert(0);
        *o += 1;
        let c0 = collected.get();
        let ins: String = e.inputs.iter().map(&show).collect::<Vec<_>>().join("\u{1}");
        let res = show(&e.result);
        out.push(Ev { term: e.term_id, occ: *o, ins: h(&ins), out: h(&res), lost: collected.get() != c0 });
    }
    (out, collected.get())
}

fn frame(ui: &mut Headless) -> (Vec<Ev>, usize) {
    ui.env.trace_mut().clear();
    ui.frame().unwrap_or_else(|e| panic!("frame: {e}"));
    capture(ui)
}

/// (events that must run, events whose result changed, total, changed state keys)
fn compare(prev: &[Ev], now: &[Ev], writes: &HashMap<TermId, u64>) -> (usize, usize, usize, HashSet<u64>, usize) {
    let before: HashMap<(TermId, u32), &Ev> = prev.iter().map(|e| ((e.term, e.occ), e)).collect();
    let (mut must, mut changed, mut unsure) = (0, 0, 0);
    let mut keys = HashSet::new();
    for e in now {
        if e.lost || before.get(&(e.term, e.occ)).is_some_and(|p| p.lost) {
            unsure += 1;
            continue;
        }
        match before.get(&(e.term, e.occ)) {
            Some(p) if p.ins == e.ins && p.out == e.out => {}
            Some(p) => {
                must += 1;
                if p.out != e.out {
                    changed += 1;
                }
                if p.ins != e.ins {
                    if let Some(k) = writes.get(&e.term) {
                        keys.insert(*k);
                    }
                }
            }
            None => {
                must += 1;
                changed += 1;
            }
        }
    }
    (must, changed, now.len(), keys, unsure)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = std::path::PathBuf::from(&args[1]);
    let points: Vec<(i32, i32)> = args[2]
        .split(';')
        .filter(|s| !s.is_empty())
        .map(|p| {
            let (x, y) = p.split_once(',').unwrap();
            (x.parse().unwrap(), y.parse().unwrap())
        })
        .collect();
    let json = args.iter().any(|a| a == "--json");
    let make = |policy: RunPolicy| -> Headless {
        let mut ui = Headless::from_file_with_setup(&path, 1200, 800, &[], |env| {
            garden_script::headless::register_panel_stubs(env)
        })
        .unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(2)
        });
        ui.env.set_seed(1);
        ui.set_policy(policy);
        ui
    };

    // ── (A) static keys ────────────────────────────────────────────────────
    let mut ui = make(RunPolicy::EXPLAIN);
    ui.env.trace_mut().set_capacity(20_000_000);
    ui.env.trace_mut().enable();
    let pid = ui.program_id();
    let program = ui.env.get_program(pid).unwrap();
    let analysis = ui.env.static_analysis(&program);
    let deps = analysis.dep_classes();
    let input = Deps::inputs(InputClasses::POINTER.union(InputClasses::KEYBOARD));
    let moving = Deps::inputs(InputClasses::POINTER.union(InputClasses::KEYBOARD).union(InputClasses::CLOCK)).union(Deps::TICKS);
    let data = Deps::STATE.union(Deps::VAR).union(Deps::MODULE_VAR).union(Deps::inputs(InputClasses::HOST_DATA));
    let mut site_kind: HashMap<TermId, &'static str> = HashMap::new();
    for t in &program.terms {
        let in_entry = program.source_map.get(t.id).is_some_and(|s| s.file == ENTRY_FILE && s.start.line > 0);
        if !in_entry {
            continue;
        }
        let args: &[TermId] = match t.op {
            TermOp::Call => t.inputs.get(1..).unwrap_or(&[]),
            TermOp::MethodCall { .. } | TermOp::BuiltinCall(_) => &t.inputs,
            _ => continue,
        };
        let call_mask = deps.term(t.id);
        if !call_mask.intersects(input) {
            continue;
        }
        // A draw or other effect consumes input; it does not test it.
        if call_mask.intersects(Deps::EFFECT.union(Deps::OUTPUT).union(Deps::COMMAND)) {
            continue;
        }
        // The key is what the input is tested against: the arguments that do
        // not themselves carry input (`r` in `point_in(px: mx, py: my, r: r)`,
        // `0` in `mouse_pressed(0)`, the id in `clicked(id)`).
        let keys: Vec<TermId> = args.iter().copied().filter(|a| !deps.term(*a).intersects(input)).collect();
        // Two shapes of site: a direct read (`mouse_pressed(0)`, `clicked(id)`:
        // no argument carries input), or a hit test (`point_in(px: mx, ...)`:
        // a raw input value, not one routed through state, tested against a
        // key). Anything else only carries input along.
        let held = Deps::STATE.union(Deps::VAR).union(Deps::MODULE_VAR);
        let direct = keys.len() == args.len();
        let raw = args.iter().any(|a| {
            let m = deps.term(*a);
            m.intersects(input) && !m.intersects(held)
        });
        if !direct && !(raw && !keys.is_empty()) {
            continue;
        }
        let key_mask = keys.iter().fold(Deps::CONST, |m, a| m | deps.term(*a));
        let kind = if keys.iter().all(|a| matches!(program.get_term(*a).op, TermOp::Constant(_))) {
            "global"
        } else if key_mask.intersects(Deps::UNKNOWN) {
            "unknown"
        } else if key_mask.intersects(moving) {
            "input"
        } else if key_mask.intersects(data) {
            "data"
        } else {
            "static"
        };
        if std::env::var_os("EVSL_SITES").is_some() {
            let line = program.source_map.get(t.id).map(|s| s.start.line).unwrap_or(0);
            let why: Vec<String> = args
                .iter()
                .map(|a| format!("{:?}:{:?}", program.get_term(*a).op, deps.term(*a)))
                .collect();
            eprintln!("{kind:7} L{line:4} {:?} {:?} <- {}", t.op, t.name, why.join(" | "));
        }
        site_kind.insert(t.id, kind);
    }

    let writes: HashMap<TermId, u64> = program
        .terms
        .iter()
        .filter(|t| matches!(t.op, TermOp::StateWrite))
        .filter_map(|t| t.state_key.map(|k| (t.id, k.0)))
        .collect();
    let mut readers_of: HashMap<u64, usize> = HashMap::new();
    for t in &program.terms {
        if matches!(t.op, TermOp::StateRead | TermOp::StateInit) {
            if let Some(k) = t.state_key {
                *readers_of.entry(k.0).or_default() += 1;
            }
        }
    }
    let state_terms: usize = readers_of.values().sum();
    let mut sites: HashMap<&str, usize> = HashMap::new();
    for k in site_kind.values() {
        *sites.entry(k).or_default() += 1;
    }

    // ── (B, C) the instants, traced ────────────────────────────────────────
    for _ in 0..3 {
        frame(&mut ui);
    }
    if std::env::var_os("EVSL_DEBUG").is_some() {
        // Two idle runs: what differs between them, by term.
        let (a, _) = frame(&mut ui);
        let (b, c) = frame(&mut ui);
        let before: HashMap<(TermId, u32), &Ev> = a.iter().map(|e| ((e.term, e.occ), e)).collect();
        let mut by: HashMap<TermId, usize> = HashMap::new();
        for e in &b {
            if before.get(&(e.term, e.occ)).is_none_or(|p| p.ins != e.ins || p.out != e.out) {
                *by.entry(e.term).or_default() += 1;
            }
        }
        let program = ui.env.get_program(pid).unwrap();
        let mut v: Vec<_> = by.into_iter().collect();
        v.sort_by_key(|x| std::cmp::Reverse(x.1));
        eprintln!("idle diff: {} events, collected {c}", v.iter().map(|x| x.1).sum::<usize>());
        for (t, n) in v.iter().take(15) {
            let term = program.get_term(*t);
            let sp = program.source_map.get(*t).map(|s| (s.file.0, s.start.line));
            eprintln!("  {n:5}  {:?} {:?} {:?}", term.op, term.name, sp);
        }
    }
    let mut idle = Some(frame(&mut ui).0);
    let mut per_click = Vec::new();
    let mut executed: HashMap<&'static str, usize> = HashMap::new();
    let mut total_collected = 0;
    for (i, &(x, y)) in points.iter().enumerate() {
        // Hover: move there, run until settled, against the settled run before.
        ui.mouse_move(x, y);
        let mut prev = idle.take().unwrap();
        let mut hover_runs = 0;
        let (mut hm, mut hc, mut ht) = (0, 0, 0);
        loop {
            let (now, c) = frame(&mut ui);
            total_collected += c;
            let (m, ch, tot, _, u) = compare(&prev, &now, &writes);
            prev = now;
            if hover_runs >= 1 && m == 0 && u == 0 {
                break;
            }
            hm += m;
            hc += ch;
            ht += tot;
            hover_runs += 1;
            if hover_runs > 6 {
                break;
            }
        }
        if i == 0 {
            for e in &prev {
                if let Some(k) = site_kind.get(&e.term) {
                    *executed.entry(k).or_default() += 1;
                }
            }
        }
        // The click: press, release, settle.
        let baseline = prev.clone();
        let (mut must, mut changed, mut total, mut runs, mut unsure) = (0, 0, 0, 0, 0);
        let mut keys = HashSet::new();
        let mut last = baseline;
        for step in 0..6 {
            if step == 0 {
                ui.mouse_down(0);
            }
            if step == 1 {
                ui.mouse_up(0);
            }
            let (now, c) = frame(&mut ui);
            total_collected += c;
            let (m, ch, tot, k, u) = compare(&last, &now, &writes);
            last = now;
            if step >= 2 && m == 0 && u == 0 {
                break;
            }
            runs += 1;
            must += m;
            changed += ch;
            total += tot;
            keys.extend(k);
            unsure += u;
        }
        idle = Some(last);
        let readers: usize = keys.iter().map(|k| readers_of.get(k).copied().unwrap_or(0)).sum();
        per_click.push(serde_json::json!({
            "x": x, "y": y, "runs": runs, "events": total, "must": must, "changed": changed,
            "hover_events": ht, "hover_must": hm, "hover_changed": hc,
            "unsure": unsure, "state_keys": keys.len(), "state_readers": readers,
        }));
    }

    // ── (D) the memo over the same instants ────────────────────────────────
    let mut mu = make(RunPolicy::REPLAY);
    for _ in 0..3 {
        mu.frame().unwrap();
    }
    let (mut hits, mut reran) = (0u64, 0u64);
    for &(x, y) in &points {
        mu.mouse_move(x, y);
        for _ in 0..3 {
            mu.frame().unwrap();
        }
        let s0 = mu.env.memo_stats(mu.stack_id()).unwrap_or_default();
        mu.mouse_down(0);
        mu.frame().unwrap();
        mu.mouse_up(0);
        mu.frame().unwrap();
        mu.frame().unwrap();
        let s1 = mu.env.memo_stats(mu.stack_id()).unwrap_or_default();
        hits += s1.hits - s0.hits;
        reran += (s1.misses - s0.misses) + (s1.records - s0.records);
    }

    let out = serde_json::json!({
        "app": path.display().to_string(),
        "sites": sites, "sites_executed": executed,
        "clicks": per_click, "state_read_terms": state_terms,
        "memo_hits": hits, "memo_reran": reran, "collected": total_collected,
    });
    if json {
        println!("{out}");
    } else {
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
    }
}

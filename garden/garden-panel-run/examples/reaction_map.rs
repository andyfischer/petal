//! SCRATCH EXPERIMENT (event-runtime research): a static "reaction map".
//! For every top-level statement of an app, the union of the dependency
//! classes of every term it executes (nested blocks included, function
//! bodies excluded), weighted by term count. Prints, per event class, the
//! share of top-level code that class can reach, and per user function,
//! whether its body may read the pointer, the clock, state...
use petal::env::Env;
use petal::native_fn::InputClasses;
use petal::program::{BlockId, TermId};
use petal::static_classify::dep_classes::Deps;
use std::collections::{HashMap, HashSet};

fn main() {
    let path = std::path::PathBuf::from(std::env::args().nth(1).expect("app.ptl"));
    let json = std::env::args().any(|a| a == "--json");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut env = Env::new();
    petal_ui::register_all(&mut env);
    garden_script::headless::register_panel_stubs(&mut env);
    if let Some(d) = path.parent() { env.add_module_path(d.to_path_buf()); }
    let pid = env.load_program_at(&source, &path).unwrap_or_else(|e| { eprintln!("{e}"); std::process::exit(2) });
    let program = env.get_program(pid).unwrap();
    let analysis = env.static_analysis(program);
    let deps = analysis.dep_classes();

    // Blocks that are function bodies: their terms do not run where declared.
    let fn_bodies: HashSet<BlockId> = program.functions.iter().map(|f| f.body_block).collect();
    // block -> the root statement it hangs under (None: inside a fn body)
    let mut memo: HashMap<BlockId, Option<TermId>> = HashMap::new();
    fn stmt_of(b: BlockId, p: &petal::program::Program, fnb: &HashSet<BlockId>, memo: &mut HashMap<BlockId, Option<TermId>>) -> Option<TermId> {
        if let Some(v) = memo.get(&b) { return *v; }
        let r = if fnb.contains(&b) { None } else {
            match p.blocks[b.0 as usize].parent_term_id {
                None => None, // root block itself handled by caller
                Some(t) => {
                    let tb = p.get_term(t).block_id;
                    if tb == p.root_block { Some(t) } else { stmt_of(tb, p, fnb, memo) }
                }
            }
        };
        memo.insert(b, r);
        r
    }
    let mut stmt_mask: HashMap<TermId, (Deps, usize)> = HashMap::new();
    for t in &program.terms {
        let s = if t.block_id == program.root_block { Some(t.id) } else { stmt_of(t.block_id, program, &fn_bodies, &mut memo) };
        let Some(s) = s else { continue };
        let e = stmt_mask.entry(s).or_insert((Deps::CONST, 0));
        e.0 |= deps.term(t.id);
        e.1 += 1;
    }
    let total: usize = stmt_mask.values().map(|v| v.1).sum();
    let classes: [(&str, Deps); 8] = [
        ("POINTER", Deps::inputs(InputClasses::POINTER)),
        ("KEYBOARD", Deps::inputs(InputClasses::KEYBOARD)),
        ("CLOCK", Deps::inputs(InputClasses::CLOCK)),
        ("VIEWPORT", Deps::inputs(InputClasses::VIEWPORT)),
        ("HOST_DATA", Deps::inputs(InputClasses::HOST_DATA)),
        ("STATE", Deps::STATE.union(Deps::VAR).union(Deps::MODULE_VAR)),
        ("TICKS", Deps::TICKS),
        ("UNKNOWN", Deps::UNKNOWN),
    ];
    let share = |m: Deps| -> f64 {
        let w: usize = stmt_mask.values().filter(|v| v.0.intersects(m)).map(|v| v.1).sum();
        100.0 * w as f64 / total.max(1) as f64
    };
    let none_input = Deps::inputs(InputClasses::POINTER.union(InputClasses::KEYBOARD).union(InputClasses::CLOCK).union(InputClasses::HOST_DATA).union(InputClasses::VIEWPORT))
        .union(Deps::STATE).union(Deps::VAR).union(Deps::MODULE_VAR).union(Deps::UNKNOWN).union(Deps::TICKS);
    let constant = 100.0 - share(none_input);
    // user fns
    let user: Vec<_> = deps.fns.iter().filter(|f| f.entry).collect();
    let fshare = |m: Deps| 100.0 * user.iter().filter(|f| f.may.intersects(m)).count() as f64 / user.len().max(1) as f64;
    if json {
        let mut o = serde_json::Map::new();
        o.insert("app".into(), path.display().to_string().into());
        o.insert("stmts".into(), stmt_mask.len().into());
        o.insert("terms".into(), total.into());
        o.insert("user_fns".into(), user.len().into());
        o.insert("const_pct".into(), constant.into());
        for (n, m) in classes { o.insert(format!("top_{n}"), share(m).into()); o.insert(format!("fn_{n}"), fshare(m).into()); }
        println!("{}", serde_json::Value::Object(o));
    } else {
        println!("{}: {} top-level statements, {} terms, {} user fns", path.display(), stmt_mask.len(), total, user.len());
        println!("  top-level code that is constant (no input, state, clock): {constant:.0}%");
        for (n, m) in classes { println!("  {n:9} top-level {:5.1}%   user fns {:5.1}%", share(m), fshare(m)); }
    }
}

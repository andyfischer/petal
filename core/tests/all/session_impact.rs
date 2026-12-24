//! The impact report of a session (`petal::session_impact`): small
//! multi-file projects on disk, a session as an overlay on them, and what
//! each level says about an edit — a layout edit changes nothing, a rename
//! is IR-equal, a tuned literal reaches exactly the emit sites that use it,
//! a new `state` shows in the state level — plus the interference verdict
//! between two sessions and the declaration-level three-way merge.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use petal::session_impact::{
    DynamicOpts, ImpactOpts, ImpactReport, Level, Verdict, impact, interfere, merge3,
};
use petal::source_fs::{DiskFs, OverlayFs, SourceFs};

/// A throwaway project directory, canonical, removed on drop.
struct Project {
    root: PathBuf,
}

impl Project {
    fn new(tag: &str, files: &[(&str, &str)]) -> Project {
        let root = std::env::temp_dir().join(format!("petal-impact-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        for (rel, text) in files {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, text).unwrap();
        }
        Project { root }
    }

    fn disk(&self) -> Arc<dyn SourceFs> {
        Arc::new(DiskFs)
    }

    /// A session over the disk with `edits` applied.
    fn session(&self, edits: &[(&str, &str)]) -> Session {
        let overlay = OverlayFs::new(self.disk());
        for (rel, text) in edits {
            overlay.set_text(&self.root.join(rel), text);
        }
        Session {
            fs: Arc::new(overlay),
            changed: edits.iter().map(|(r, _)| PathBuf::from(r)).collect(),
            files: edits.iter().map(|(r, t)| (r.to_string(), Some(t.to_string()))).collect(),
        }
    }

    fn impact(&self, s: &Session, level: Level) -> ImpactReport {
        impact(
            self.disk(),
            s.fs.clone(),
            &s.changed,
            ImpactOpts {
                level,
                project_root: Some(self.root.clone()),
                ..Default::default()
            },
        )
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct Session {
    fs: Arc<dyn SourceFs>,
    changed: Vec<PathBuf>,
    files: BTreeMap<String, Option<String>>,
}

fn json(r: &ImpactReport) -> String {
    serde_json::to_string_pretty(r).unwrap()
}

// ── A program with three emit sites ─────────────────────────────────────

const HUD: &str = "\
import io

let SPEED = 4
let COLOR = \"red\"
let out = symbol(\"draw\")

fn hud()
  push_output(out, SPEED * 2)
  push_output(out, COLOR)
end

hud()
push_output(out, \"title\")
";

#[test]
fn a_layout_only_edit_changes_nothing() {
    let p = Project::new("layout", &[("main.ptl", HUD)]);
    let relaid = HUD.replace("let SPEED = 4", "// how fast\nlet SPEED   =   4").replace("hud()\npush", "hud()\n\npush");
    let s = p.session(&[("main.ptl", &relaid)]);
    let r = p.impact(&s, Level::Effects);
    assert_eq!(r.files[0].change, Some("none"), "{}", json(&r));
    assert!(!r.files[0].hunks.is_empty(), "the text did change");
    assert_eq!(r.ir_equal, Some(true), "{}", json(&r));
    assert!(r.changed_decls.is_empty(), "{:?}", r.changed_decls);
    let reach = r.reach.as_ref().unwrap();
    assert!(reach.emit_sites.is_empty(), "{:?}", reach.emit_sites);
    let un = r.unchanged_guaranteed.as_ref().unwrap();
    assert_eq!((un.emit_sites, un.emit_sites_total), (3, 3), "{}", json(&r));
    assert!(r.summary.contains("layout-only in 1"), "{}", r.summary);
}

#[test]
fn a_rename_refactor_is_ir_equal() {
    let base = "\
fn helper(x)
  x + 1
end

let total = helper(2)
print(total)
";
    let renamed = base.replace("helper", "bump").replace("total", "sum");
    let p = Project::new("rename", &[("main.ptl", base)]);
    let s = p.session(&[("main.ptl", &renamed)]);
    let r = p.impact(&s, Level::Ir);
    assert_eq!(r.files[0].change, Some("constructs"), "{}", json(&r));
    assert_eq!(r.ir_equal, Some(true), "{}", json(&r));
    assert_eq!(r.programs[0].ir_identical, Some(false), "names are still different");
    assert!(r.summary.contains("IR-equal"), "{}", r.summary);
    // A real change is not.
    let s = p.session(&[("main.ptl", &base.replace("x + 1", "x + 2"))]);
    let r = p.impact(&s, Level::Ir);
    assert_eq!(r.ir_equal, Some(false));
    assert_eq!(r.programs[0].differing_functions, vec!["main::helper".to_string()], "{}", json(&r));
}

#[test]
fn tuning_a_literal_reaches_exactly_the_emit_sites_that_use_it() {
    let p = Project::new("tune", &[("main.ptl", HUD)]);
    let s = p.session(&[("main.ptl", &HUD.replace("let SPEED = 4", "let SPEED = 6"))]);
    let r = p.impact(&s, Level::Effects);
    let f = &r.files[0];
    assert_eq!(f.change, Some("values"), "{}", json(&r));
    assert_eq!(f.values[0].path.as_deref(), Some("SPEED"));
    assert_eq!(f.values[0].decl, "main::SPEED");
    assert_eq!(r.changed_decls, vec!["main::SPEED".to_string()]);

    let reach = r.reach.as_ref().unwrap();
    assert_eq!(reach.emit_sites, vec!["main.ptl:8 push_output".to_string()], "{}", json(&r));
    assert!(reach.decls.contains(&"main::hud".to_string()), "{:?}", reach.decls);
    assert!(!reach.decls.contains(&"main::COLOR".to_string()), "{:?}", reach.decls);
    let un = r.unchanged_guaranteed.as_ref().unwrap();
    assert_eq!((un.emit_sites, un.emit_sites_total), (2, 3));
    assert!(un.decl_names.contains(&"main::COLOR".to_string()), "{:?}", un.decl_names);
    let state = r.state.as_ref().unwrap();
    assert!(!state.shape_changed && state.transfer.keeps_all);
    assert!(r.summary.contains("1 of 3 emit sites"), "{}", r.summary);

    // Tuning the color reaches the other site in `hud`, not the first.
    let s = p.session(&[("main.ptl", &HUD.replace("\"red\"", "\"blue\""))]);
    let r = p.impact(&s, Level::Visible);
    assert_eq!(r.reach.as_ref().unwrap().emit_sites, vec!["main.ptl:9 push_output".to_string()], "{}", json(&r));
}

#[test]
fn a_literal_that_decides_a_branch_reaches_the_sites_under_it() {
    let base = "\
import io

let SPEED = 4
let out = symbol(\"draw\")

if SPEED > 3 then
  push_output(out, \"fast\")
end
push_output(out, \"always\")
";
    let p = Project::new("branch", &[("main.ptl", base)]);
    let s = p.session(&[("main.ptl", &base.replace("SPEED = 4", "SPEED = 2"))]);
    let r = p.impact(&s, Level::Visible);
    assert_eq!(r.reach.as_ref().unwrap().emit_sites, vec!["main.ptl:7 push_output".to_string()], "{}", json(&r));
}

#[test]
fn a_literal_in_a_module_reaches_its_importers_sites() {
    let config = "pub let SPEED = 4\npub let SIZE = 10\n";
    let main = "\
import io
import ./config

let out = symbol(\"draw\")
push_output(out, config.SPEED)
push_output(out, config.SIZE)
";
    let p = Project::new("module", &[("config.ptl", config), ("main.ptl", main)]);
    let s = p.session(&[("config.ptl", &config.replace("SPEED = 4", "SPEED = 5"))]);
    let r = p.impact(&s, Level::Visible);
    assert_eq!(r.programs.len(), 1, "the module is analyzed inside main: {}", json(&r));
    assert_eq!(r.programs[0].entry, "main.ptl");
    assert_eq!(r.reach.as_ref().unwrap().emit_sites, vec!["main.ptl:5 push_output".to_string()], "{}", json(&r));
}

#[test]
fn adding_a_state_variable_shows_in_the_state_level() {
    let p = Project::new("state", &[("main.ptl", HUD)]);
    let edited = HUD.replace("\nhud()\n", "\nstate hits = 0\nhits = hits + 1\nhud()\n");
    let s = p.session(&[("main.ptl", &edited)]);
    let r = p.impact(&s, Level::State);
    let st = r.state.as_ref().unwrap();
    assert_eq!(st.added, vec!["main::hits".to_string()], "{}", json(&r));
    assert!(st.shape_changed);
    assert!(st.transfer.keeps_all, "nothing the base had is lost");
    assert!(r.footprint.as_ref().unwrap().state_keys.contains(&"main::hits".to_string()), "{}", json(&r));
    assert!(r.summary.contains("State shape changed (1 added)"), "{}", r.summary);

    // Removing it again, from the session's point of view: lost on transfer.
    let p2 = Project::new("state-rm", &[("main.ptl", &edited)]);
    let s = p2.session(&[("main.ptl", HUD)]);
    let r = p2.impact(&s, Level::State);
    let st = r.state.as_ref().unwrap();
    assert_eq!(st.removed, vec!["main::hits".to_string()]);
    assert!(!st.transfer.keeps_all);
}

#[test]
fn a_dynamic_run_confirms_the_static_reach() {
    let p = Project::new("dynamic", &[("main.ptl", HUD)]);
    let s = p.session(&[("main.ptl", &HUD.replace("let SPEED = 4", "let SPEED = 6"))]);
    let r = impact(
        p.disk(),
        s.fs.clone(),
        &s.changed,
        ImpactOpts {
            project_root: Some(p.root.clone()),
            dynamic: Some(DynamicOpts {
                label: Some("one frame".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    let d = r.dynamic.as_ref().expect("dynamic ran");
    assert!(d.errors.is_empty(), "{:?}", d.errors);
    assert_eq!(d.emit_sites_changed, vec!["main.ptl:8 push_output".to_string()], "{}", json(&r));
    assert_eq!(d.emit_sites_same, 2);
    assert!(d.changed_unreached.is_empty());
}

#[test]
fn opaque_files_are_listed_and_flagged() {
    let p = Project::new("opaque", &[("main.ptl", HUD), ("data.json", "{\"a\": 1}\n")]);
    let s = p.session(&[("data.json", "{\"a\": 2}\n")]);
    let r = p.impact(&s, Level::Effects);
    assert!(r.files[0].opaque);
    assert_eq!(r.files[0].hunks.len(), 1);
    assert!(r.caveats.iter().any(|c| c.kind == "opaque_file"), "{:?}", r.caveats);
    assert!(r.programs.is_empty());
}

#[test]
fn the_report_serializes_in_the_documented_shape() {
    let p = Project::new("shape", &[("main.ptl", HUD)]);
    let s = p.session(&[("main.ptl", &HUD.replace("let SPEED = 4", "let SPEED = 6"))]);
    let r = p.impact(&s, Level::Effects);
    let v = serde_json::to_value(&r).unwrap();
    for key in [
        "level", "project_root", "summary", "files", "programs", "ir_equal", "changed_decls", "footprint",
        "reach", "unchanged_guaranteed", "caveats", "state", "visible", "effects",
    ] {
        assert!(v.get(key).is_some(), "missing {key}: {v:#}");
    }
    assert_eq!(v["level"], "effects");
    assert_eq!(v["files"][0]["values"][0]["new"], 6);
}

// ── Interference ────────────────────────────────────────────────────────

const LIB_A: &str = "pub fn f(x)\n  x + 1\nend\n";
const LIB_B: &str = "pub fn g(x)\n  x * 2\nend\n";
const MAIN_AB: &str = "import ./a\nimport ./b\n\nprint(a.f(1))\nprint(b.g(2))\n";

#[test]
fn sessions_touching_disjoint_functions_are_independent() {
    let p = Project::new("disjoint", &[("a.ptl", LIB_A), ("b.ptl", LIB_B), ("main.ptl", MAIN_AB)]);
    let sa = p.session(&[("a.ptl", &LIB_A.replace("x + 1", "x + 10"))]);
    let sb = p.session(&[("b.ptl", &LIB_B.replace("x * 2", "x * 3"))]);
    let (ra, rb) = (p.impact(&sa, Level::Flow), p.impact(&sb, Level::Flow));
    let i = interfere(&ra, &rb, &sa.files, &sb.files);
    assert_eq!(i.verdict, Verdict::Independent, "{i:#?}\nA: {}\nB: {}", json(&ra), json(&rb));
    assert!(i.auto_merge_safe, "{i:#?}");
    assert!(i.advice.contains("not a gate"));
}

const CONFIG: &str = "pub let SPEED = 4\npub let SIZE = 10\n";
const HUD_MOD: &str = "\
import io
import ./config

pub fn draw_hud(out)
  push_output(out, config.SPEED)
end
";
const GAME: &str = "\
import io
import ./config
import ./hud

let out = symbol(\"draw\")
hud.draw_hud(out)
push_output(out, config.SIZE)
";

#[test]
fn changing_a_value_the_other_sessions_hud_reads_is_interacting() {
    let p = Project::new("interact", &[("config.ptl", CONFIG), ("hud.ptl", HUD_MOD), ("game.ptl", GAME)]);
    let sa = p.session(&[("config.ptl", &CONFIG.replace("SPEED = 4", "SPEED = 8"))]);
    let sb = p.session(&[("hud.ptl", &HUD_MOD.replace("config.SPEED)", "config.SPEED * 2)"))]);
    let (ra, rb) = (p.impact(&sa, Level::Flow), p.impact(&sb, Level::Flow));
    assert!(
        ra.reach.as_ref().unwrap().decls.contains(&"hud::draw_hud".to_string()),
        "A's reach: {}",
        json(&ra)
    );
    let i = interfere(&ra, &rb, &sa.files, &sb.files);
    assert_eq!(i.verdict, Verdict::Interacting, "{i:#?}");
    assert!(
        i.evidence.iter().any(|e| e.kind == "b_reaches_a" || e.kind == "a_reaches_b"),
        "{i:#?}"
    );
    assert!(!i.auto_merge_safe);

    // Retuning SIZE, which the HUD does not read, is independent of B.
    let sc = p.session(&[("config.ptl", &CONFIG.replace("SIZE = 10", "SIZE = 12"))]);
    let rc = p.impact(&sc, Level::Flow);
    let i = interfere(&rc, &rb, &sc.files, &sb.files);
    assert_eq!(i.verdict, Verdict::Independent, "{i:#?}\nC: {}", json(&rc));
}

#[test]
fn both_changing_the_same_literal_is_conflicting() {
    let p = Project::new("conflict", &[("config.ptl", CONFIG), ("hud.ptl", HUD_MOD), ("game.ptl", GAME)]);
    let sa = p.session(&[("config.ptl", &CONFIG.replace("SPEED = 4", "SPEED = 8"))]);
    let sb = p.session(&[("config.ptl", &CONFIG.replace("SPEED = 4", "SPEED = 2"))]);
    let (ra, rb) = (p.impact(&sa, Level::Flow), p.impact(&sb, Level::Flow));
    let i = interfere(&ra, &rb, &sa.files, &sb.files);
    assert_eq!(i.verdict, Verdict::Conflicting, "{i:#?}");
    let e = i.evidence.iter().find(|e| e.kind == "same_literal").expect("same_literal evidence");
    assert!(e.item.contains("config::SPEED"), "{e:?}");
    assert!(e.note.contains('8') && e.note.contains('2'), "{e:?}");

    // The same value on both sides is not a conflict.
    let sc = p.session(&[("config.ptl", &CONFIG.replace("SPEED = 4", "SPEED = 8"))]);
    let rc = p.impact(&sc, Level::Flow);
    let i = interfere(&ra, &rc, &sa.files, &sc.files);
    assert_ne!(i.verdict, Verdict::Conflicting, "{i:#?}");
}

// ── Three-way merge ─────────────────────────────────────────────────────

const MERGE_BASE: &str = "\
let SPEED = 4

fn f(x)
  x + 1
end
";

#[test]
fn merge3_combines_declarations_added_on_both_sides() {
    let ours = format!("{MERGE_BASE}\nfn g()\n  1\nend\n");
    let theirs = format!("{MERGE_BASE}\nfn h()\n  2\nend\n");
    let merged = merge3(MERGE_BASE, &ours, &theirs).expect("merges");
    assert!(merged.contains("fn g()") && merged.contains("fn h()"), "{merged}");
    assert!(merged.find("fn g").unwrap() < merged.find("fn h").unwrap());
    assert!(merged.starts_with("let SPEED = 4"), "{merged}");
}

#[test]
fn merge3_takes_each_sides_change_to_different_declarations() {
    let ours = MERGE_BASE.replace("SPEED = 4", "SPEED = 5");
    let theirs = MERGE_BASE.replace("x + 1", "x + 2");
    let merged = merge3(MERGE_BASE, &ours, &theirs).expect("merges");
    assert_eq!(merged, MERGE_BASE.replace("SPEED = 4", "SPEED = 5").replace("x + 1", "x + 2"));
}

#[test]
fn merge3_refuses_two_different_changes_to_one_declaration() {
    let ours = MERGE_BASE.replace("x + 1", "x + 2");
    let theirs = MERGE_BASE.replace("x + 1", "x * 3");
    let err = merge3(MERGE_BASE, &ours, &theirs).unwrap_err();
    assert_eq!(err.conflicts.len(), 1, "{err:?}");
    assert_eq!(err.conflicts[0].decl, "fn f");
    // A side that does not parse is a reason, not a conflict: the caller
    // falls back to a line merge.
    let err = merge3(MERGE_BASE, "fn (", &theirs).unwrap_err();
    assert!(err.reason.is_some() && err.conflicts.is_empty());
}

#[test]
fn merge3_leaves_two_rewrites_of_one_statement_to_the_line_merge() {
    // An unnamed statement is paired by its text: rewritten on both sides,
    // pairing alone would keep both new versions.
    let base = "import ./helper\nprint(helper.greet())\n";
    let ours = "import ./helper\nprint(helper.greet() + 3)\n";
    let theirs = "import ./helper\nprint(helper.greet() + 4)\n";
    let err = merge3(base, ours, theirs).unwrap_err();
    assert!(err.reason.is_some(), "{err:?}");
    // One side rewriting a statement and the other adding one still merges.
    let base = "let a = 1\nprint(a)\n";
    let ours = "let a = 1\nprint(a + 1)\n";
    let theirs = "let a = 1\nprint(a)\n\nfn g()\n  2\nend\n";
    let merged = merge3(base, ours, theirs).expect("merges");
    assert!(merged.contains("print(a + 1)") && merged.contains("fn g()"), "{merged}");
    assert!(!merged.contains("print(a)\n"), "{merged}");
}

/// A caveat with no declaration (here a changed non-Petal file a program may
/// read) cannot be intersected with the other session's territory, so it
/// must not be dropped: the verdict may stand, but a merge is not "safe".
#[test]
fn a_caveat_without_a_declaration_is_not_auto_merge_safe() {
    let p = Project::new("unscoped", &[("a.ptl", LIB_A), ("b.ptl", LIB_B), ("main.ptl", MAIN_AB), ("level.json", "{\"speed\": 1}\n")]);
    let sa = p.session(&[("level.json", "{\"speed\": 2}\n")]);
    let sb = p.session(&[("b.ptl", &LIB_B.replace("x * 2", "x * 3"))]);
    let (ra, rb) = (p.impact(&sa, Level::Flow), p.impact(&sb, Level::Flow));
    assert!(ra.caveats.iter().any(|c| c.kind == "opaque_file"), "{}", json(&ra));
    let i = interfere(&ra, &rb, &sa.files, &sb.files);
    assert!(!i.auto_merge_safe, "{i:#?}");
    assert!(i.evidence.iter().any(|e| e.kind == "caveat" && e.item.contains("level.json")), "{i:#?}");
}

//! Edits that land in an imported module on disk
//! (`ResolveOptions::allow_other_files`): the module's new text comes back
//! in `ResolvedEdit::files`, verified by running the document with it, and
//! a session holds it, undoes it and saves it with the document.

mod common;

use std::path::{Path, PathBuf};

use common::{key_of, setup, tagged};
use petal::static_expr::StaticExpr;
use petal::static_value::StaticValue;
use programs_as_documents::{
    Document, DocumentRun, DocumentSession, Intent, Resolution, ResolveOptions, ResolvedEdit, Runner, Scope, Step,
    resolve,
};

const KIT: &str = "pub let C = {ink: :112233, sky: :3388FF}

pub fn title(s, size = 34)
  <text size={size} weight={800} color={C.ink}>{s}</text>
end

pub fn label()
  <text weight={400}>Fixed</text>
end

pub fn rows()
  [<row h={10} />, <row h={20} />]
end
";

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dir(name: &str) -> Dir {
    let d = std::env::temp_dir().join(format!("pad-other-files-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("lib")).unwrap();
    std::fs::create_dir_all(d.join("doc")).unwrap();
    std::fs::write(d.join("lib/kit.ptl"), KIT).unwrap();
    Dir(std::fs::canonicalize(&d).unwrap())
}

fn runner(d: &Path) -> Runner {
    Runner::new(d.join("doc/doc.ptl"), setup)
}

fn allow() -> ResolveOptions {
    ResolveOptions { allow_other_files: true, ..ResolveOptions::default() }
}

fn edit(res: Resolution) -> ResolvedEdit {
    match res {
        Resolution::Edit(e) => e,
        other => panic!("expected an edit, got {other:?}"),
    }
}

fn kit_text(e: &ResolvedEdit) -> &str {
    assert_eq!(e.files.len(), 1, "{:?}", e.files);
    assert!(e.files[0].0.ends_with("lib/kit.ptl"), "{:?}", e.files[0].0);
    &e.files[0].1
}

fn set(key: programs_as_documents::OutputKey, field: &str, value: StaticValue) -> Intent {
    Intent::SetField { target: key, field: field.into(), value }
}

fn field_after(r: &Runner, e: &ResolvedEdit, tag: &str, i: usize, field: &str) -> Option<StaticValue> {
    let after: DocumentRun = r.run_edit(e).unwrap();
    let n = tagged(&after, tag)[i];
    match after.observed_node(n) {
        StaticValue::Element { props, .. } => props.into_iter().rev().find(|(k, _)| k == field).map(|(_, v)| v),
        _ => None,
    }
}

const DOC: &str = "import ../lib/kit\n[title(\"Home\")]\n";

#[test]
fn a_literal_in_a_module_is_refused_unless_other_files_are_allowed() {
    let d = dir("refused");
    let r = runner(&d.0);
    let run = r.run(DOC).unwrap();
    let k = key_of(&run, "text", 0);
    match resolve(&r, &run, &set(k.clone(), "weight", StaticValue::Int(700)), &ResolveOptions::default()) {
        Resolution::Refused { reason } => assert!(reason.contains("kit.ptl"), "{reason}"),
        other => panic!("{other:?}"),
    }
    // Allowed: the module's literal is edited, the document is not.
    let e = edit(resolve(&r, &run, &set(k, "weight", StaticValue::Int(700)), &allow()));
    assert_eq!(e.step, Step::DirectLiteral);
    assert_eq!(e.source, DOC);
    assert_eq!(kit_text(&e), KIT.replace("weight={800}", "weight={700}"));
    assert!(e.description.contains("kit.ptl"), "{}", e.description);
    assert_eq!(field_after(&r, &e, "text", 0, "weight"), Some(StaticValue::Int(700)));
    // Nothing is written to disk by resolving.
    assert_eq!(std::fs::read_to_string(d.0.join("lib/kit.ptl")).unwrap(), KIT);
}

#[test]
fn a_field_the_module_does_not_write_is_added_to_its_element_literal() {
    let d = dir("single");
    let r = runner(&d.0);
    let run = r.run(DOC).unwrap();
    let e = edit(resolve(&r, &run, &set(key_of(&run, "text", 0), "italic", StaticValue::Bool(true)), &allow()));
    assert_eq!(e.step, Step::SingleSite);
    assert!(kit_text(&e).contains("color={C.ink} italic>"), "{}", kit_text(&e));
    assert_eq!(field_after(&r, &e, "text", 0, "italic"), Some(StaticValue::Bool(true)));
}

#[test]
fn text_written_between_a_modules_tags_is_edited_there() {
    let d = dir("text");
    let r = runner(&d.0);
    let src = "import ../lib/kit\n[label()]\n";
    let run = r.run(src).unwrap();
    let intent = Intent::SetText { target: key_of(&run, "text", 0), text: "Changed".into() };
    let e = edit(resolve(&r, &run, &intent, &allow()));
    assert_eq!(kit_text(&e), KIT.replace(">Fixed<", ">Changed<"));
    // The text a hole reads from the document stays the document's.
    let run = r.run(DOC).unwrap();
    let intent = Intent::SetText { target: key_of(&run, "text", 0), text: "Today".into() };
    let e = edit(resolve(&r, &run, &intent, &allow()));
    assert_eq!(e.source, DOC.replace("Home", "Today"));
    assert!(e.files.is_empty());
}

#[test]
fn a_reference_is_written_in_the_module_where_its_names_are_in_scope() {
    let d = dir("expr");
    let r = runner(&d.0);
    let run = r.run(DOC).unwrap();
    let intent = Intent::SetFieldExpr {
        target: key_of(&run, "text", 0),
        field: "color".into(),
        expr: StaticExpr::parse("C.sky").unwrap(),
    };
    let e = edit(resolve(&r, &run, &intent, &allow()));
    assert!(kit_text(&e).contains("color={C.sky}"), "{}", kit_text(&e));
    assert_eq!(e.source, DOC);
}

#[test]
fn a_module_literal_shared_by_several_outputs_asks_before_changing_them_all() {
    let d = dir("shared");
    let r = runner(&d.0);
    let src = "import ../lib/kit\n[title(\"A\"), title(\"B\")]\n";
    let run = r.run(src).unwrap();
    match resolve(&r, &run, &set(key_of(&run, "text", 1), "weight", StaticValue::Int(600)), &allow()) {
        Resolution::NeedsChoice { options, .. } => {
            let all = options.iter().find(|c| c.scope == Scope::EditShared).expect("a change-all choice");
            let e = all.edit.as_ref().unwrap();
            assert_eq!(kit_text(e), KIT.replace("weight={800}", "weight={600}"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_edit_resolved_against_a_run_of_edited_modules_keeps_them() {
    let d = dir("chain");
    let r = runner(&d.0);
    let run = r.run(DOC).unwrap();
    let first = edit(resolve(&r, &run, &set(key_of(&run, "text", 0), "weight", StaticValue::Int(700)), &allow()));
    // The second edit is resolved against the first one's run, with the
    // plain runner: the run's files carry the first edit.
    let after = r.run_edit(&first).unwrap();
    assert_eq!(after.files, first.files);
    let second = edit(resolve(&r, &after, &set(key_of(&after, "text", 0), "italic", StaticValue::Bool(true)), &allow()));
    let kit = kit_text(&second);
    assert!(kit.contains("weight={700}") && kit.contains(" italic>"), "{kit}");
}

#[test]
fn a_package_held_in_memory_is_never_written() {
    let r = common::value_runner();
    let src = "import shapes\n[badge(\"b\", 3)]\n";
    let run = r.run(src).unwrap();
    match resolve(&r, &run, &set(key_of(&run, "badge", 0), "size", StaticValue::Int(14)), &allow()) {
        Resolution::Refused { reason } => assert!(reason.contains("can't write"), "{reason}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_session_undoes_redoes_and_saves_a_modules_edit_with_the_document() {
    let d = dir("session");
    let r = runner(&d.0);
    let path = d.0.join("doc/doc.ptl");
    std::fs::write(&path, DOC).unwrap();
    let mut doc = Document::new(DocumentSession::read(&path).unwrap(), r.clone());
    doc.options = allow();
    let k = key_of(doc.run().unwrap(), "text", 0);
    edit(doc.apply(&set(k.clone(), "weight", StaticValue::Int(700)), None));
    assert!(doc.session.dirty());
    assert_eq!(doc.session.dirty_files().len(), 1);
    // The document runs with the module's edit.
    let weight = |doc: &mut Document| {
        let run = doc.run().unwrap();
        match run.observed_node(tagged(run, "text")[0]) {
            StaticValue::Element { props, .. } => props.into_iter().find(|(k, _)| k == "weight").map(|(_, v)| v),
            _ => None,
        }
    };
    assert_eq!(weight(&mut doc), Some(StaticValue::Int(700)));
    // Undo puts the module back; redo brings the edit back.
    assert!(doc.session.undo());
    assert_eq!(weight(&mut doc), Some(StaticValue::Int(800)));
    assert!(!doc.session.dirty());
    assert!(doc.session.redo());
    assert_eq!(weight(&mut doc), Some(StaticValue::Int(700)));
    // Saving writes the module (the document is unchanged).
    doc.session.save().unwrap();
    assert!(!doc.session.dirty());
    assert_eq!(std::fs::read_to_string(d.0.join("lib/kit.ptl")).unwrap(), KIT.replace("weight={800}", "weight={700}"));
    assert!(doc.session.notice.as_deref().unwrap_or("").contains("kit.ptl"));
    // Undo after the save still puts the module's original text back.
    assert!(doc.session.undo());
    assert_eq!(weight(&mut doc), Some(StaticValue::Int(800)));
    assert!(doc.session.dirty());
    // A change made to the module elsewhere is picked up when there are no
    // unsaved edits to it here.
    doc.session.redo();
    doc.session.save().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(d.0.join("lib/kit.ptl"), KIT.replace("weight={800}", "weight={300}")).unwrap();
    filetime_bump(&d.0.join("lib/kit.ptl"));
    assert!(doc.session.poll_disk());
    assert_eq!(weight(&mut doc), Some(StaticValue::Int(300)));
}

/// Make sure the file's modification time moved (some file systems keep
/// whole seconds).
fn filetime_bump(p: &Path) {
    let t = std::time::SystemTime::now() + std::time::Duration::from_secs(2);
    let f = std::fs::File::options().write(true).open(p).unwrap();
    f.set_modified(t).unwrap();
}

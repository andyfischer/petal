//! The file layer (`petal::source_fs`): an overlay's own semantics, and an
//! `Env` reading a project through one — modules, manifests, a running
//! program's file reads and change detection all see what the overlay
//! holds, and `override_file_source` still stacks on top.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use petal::env::Env;
use petal::native_fn::{NativeEffects, NativeResult, PetalCxt};
use petal::source_fs::{self, DiskFs, EditReason, OverlayFs, SourceFs};

/// A throwaway directory, canonical, removed on drop.
struct Tree {
    root: PathBuf,
}

impl Tree {
    fn new(tag: &str) -> Tree {
        let root = std::env::temp_dir().join(format!("petal-source-fs-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Tree {
            root: std::fs::canonicalize(&root).unwrap(),
        }
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let path = self.root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        path
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn disk() -> Arc<dyn SourceFs> {
    Arc::new(DiskFs)
}

fn why() -> EditReason {
    EditReason::new("test", "edit")
}

fn names(fs: &dyn SourceFs, dir: &Path) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = fs
        .list_dir(dir)
        .unwrap()
        .into_iter()
        .map(|e| (e.name, e.is_dir))
        .collect();
    out.sort();
    out
}

// ── OverlayFs ────────────────────────────────────────────────────────────

#[test]
fn an_overlay_reads_through_until_it_holds_the_file() {
    let t = Tree::new("read-through");
    let a = t.write("a.ptl", "disk");
    let overlay = OverlayFs::new(disk());
    assert_eq!(overlay.read_text(&a).unwrap(), "disk");
    let disk_version = overlay.version(&a);
    assert!(disk_version.is_some());

    overlay.write(&a, b"overlay", &why()).unwrap();
    assert_eq!(overlay.read_text(&a).unwrap(), "overlay");
    assert_ne!(overlay.version(&a), disk_version, "an overlay write is a new version");
    // The disk is untouched.
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "disk");

    // Another spelling of the same file meets the same entry.
    let respelled = t.root.join(".").join("a.ptl");
    assert_eq!(overlay.read_text(&respelled).unwrap(), "overlay");

    overlay.forget(&a);
    assert_eq!(overlay.read_text(&a).unwrap(), "disk");
}

#[test]
fn an_overlay_delete_hides_the_disk_file() {
    let t = Tree::new("delete");
    let a = t.write("a.ptl", "disk");
    t.write("b.ptl", "b");
    let overlay = OverlayFs::new(disk());
    overlay.remove(&a, &why()).unwrap();
    assert!(!overlay.is_file(&a));
    assert!(!overlay.exists(&a));
    assert!(overlay.read_text(&a).is_err());
    assert_eq!(overlay.version(&a), None);
    assert_eq!(names(&overlay, &t.root), vec![("b.ptl".to_string(), false)]);
    assert!(std::fs::metadata(&a).is_ok(), "the disk still has it");
    // Removing what is not there is an error.
    assert!(overlay.remove(&a, &why()).is_err());
    // Writing it again brings it back.
    overlay.write(&a, b"again", &why()).unwrap();
    assert_eq!(overlay.read_text(&a).unwrap(), "again");
}

#[test]
fn an_overlay_lists_and_implies_the_directories_of_its_new_files() {
    let t = Tree::new("list");
    t.write("old.ptl", "");
    let overlay = OverlayFs::new(disk());
    let deep = t.root.join("new/dir/x.ptl");
    overlay.write(&deep, b"x", &why()).unwrap();
    overlay.write(&t.root.join("top.ptl"), b"", &why()).unwrap();

    assert!(overlay.is_dir(&t.root.join("new")));
    assert!(overlay.is_dir(&t.root.join("new/dir")));
    assert!(overlay.is_file(&deep));
    assert!(!overlay.is_dir(&deep));
    assert!(!DiskFs.exists(&t.root.join("new")), "nothing on disk");
    assert_eq!(
        names(&overlay, &t.root),
        vec![
            ("new".to_string(), true),
            ("old.ptl".to_string(), false),
            ("top.ptl".to_string(), false),
        ]
    );
    assert_eq!(names(&overlay, &t.root.join("new")), vec![("dir".to_string(), true)]);
    assert_eq!(names(&overlay, &t.root.join("new/dir")), vec![("x.ptl".to_string(), false)]);
    // A directory nothing has is still an error.
    assert!(overlay.list_dir(&t.root.join("nowhere")).is_err());
}

#[test]
fn an_overlay_stacks_on_another_overlay_and_describes_itself() {
    let t = Tree::new("stack");
    let a = t.write("a.ptl", "disk");
    let lower = Arc::new(OverlayFs::labeled(disk(), "session: test @ rev 1"));
    lower.set_text(&a, "session");
    let upper = OverlayFs::new(lower.clone());
    assert_eq!(upper.read_text(&a).unwrap(), "session");
    upper.set_text(&a, "buffer");
    assert_eq!(upper.read_text(&a).unwrap(), "buffer");
    assert_eq!(lower.read_text(&a).unwrap(), "session");
    assert_eq!(lower.describe().as_deref(), Some("session: test @ rev 1, 1 file overlaid"));
    assert_eq!(upper.describe(), None);
    assert_eq!(DiskFs.describe(), None);
}

#[test]
fn a_scope_makes_a_layer_current_on_this_thread() {
    let overlay: Arc<dyn SourceFs> = Arc::new(OverlayFs::new(disk()));
    let before = source_fs::current();
    {
        let _guard = source_fs::enter(overlay.clone());
        assert!(source_fs::same_layer(&source_fs::current(), &overlay));
    }
    assert!(source_fs::same_layer(&source_fs::current(), &before));
}

// ── An Env reading through a layer ───────────────────────────────────────

/// An `Env` whose project — manifest, entry and every module — exists only
/// in an overlay. The directory on disk is empty.
#[test]
fn an_env_compiles_a_project_that_exists_only_in_an_overlay() {
    let t = Tree::new("project");
    let overlay = Arc::new(OverlayFs::new(disk()));
    overlay.set_text(
        &t.root.join("app/petal.toml"),
        "[package]\nname = \"app\"\n\n[dependencies]\ntw = { path = \"../libs/tween\" }\n",
    );
    overlay.set_text(&t.root.join("libs/tween/petal.toml"), "[package]\nname = \"tween\"\n");
    overlay.set_text(
        &t.root.join("libs/tween/src/tween.ptl"),
        "import ./ease\npub fn go()\n  ease.one() + 2\nend\n",
    );
    overlay.set_text(&t.root.join("libs/tween/src/ease.ptl"), "pub fn one()\n  1\nend\n");
    overlay.set_text(&t.root.join("app/helper.ptl"), "pub fn h()\n  10\nend\n");
    let main = t.root.join("app/main.ptl");
    let src = "import tw\nimport ./helper\nprint(tw.go() + helper.h())\n";
    overlay.set_text(&main, src);

    // Without the overlay, nothing resolves.
    let mut plain = Env::new();
    assert!(plain.load_program_at(src, &main).is_err());

    let mut env = Env::new();
    env.set_source_fs(overlay.clone());
    let pid = env.load_program_at(src, &main).unwrap();
    let sid = env.create_stack(pid).unwrap();
    env.run(sid).unwrap();
    assert_eq!(env.take_output(), ["13"]);
    assert_eq!(env.resolve_import("tw", &main).unwrap(), "tween");

    // The manifest really is read from the overlay: break it there.
    overlay.set_text(&t.root.join("app/petal.toml"), "[package]\nname = \n");
    let err = env.load_program_at(src, &main).unwrap_err();
    assert!(err.contains("petal.toml"), "{err}");
}

/// A new `Env` starts on the process default; `set_source_fs` replaces it.
#[test]
fn a_new_env_starts_on_the_process_default() {
    let t = Tree::new("default");
    let overlay = Arc::new(OverlayFs::new(disk()));
    overlay.set_text(&t.root.join("lib.ptl"), "pub fn v()\n  7\nend\n");
    let main = t.root.join("main.ptl");
    let src = "import ./lib\nprint(lib.v())\n";
    // `set_process_default` would leak into tests running alongside (it has
    // its own test binary, process_default_layer.rs); here, a set layer.
    let mut env = Env::new();
    assert_eq!(env.source_fs().describe(), source_fs::process_default().describe());
    env.set_source_fs(overlay.clone());
    assert!(source_fs::same_layer(&env.base_source_fs(), &(overlay.clone() as Arc<dyn SourceFs>)));
    let pid = env.load_program_at(src, &main).unwrap();
    let sid = env.create_stack(pid).unwrap();
    env.run(sid).unwrap();
    assert_eq!(env.take_output(), ["7"]);
}

fn read_text_native(state: &mut PetalCxt) -> NativeResult {
    let path = state.get_string(1)?;
    let text = source_fs::current()
        .read_text(Path::new(&path))
        .map_err(|e| e.to_string())?;
    state.push_string(text);
    Ok(1)
}

/// A host native that reads a file while the program runs sees the `Env`'s
/// layer through `source_fs::current()`.
#[test]
fn a_runtime_file_read_sees_the_overlay() {
    let t = Tree::new("runtime");
    let data = t.write("level.txt", "disk level");
    let overlay = Arc::new(OverlayFs::new(disk()));
    overlay.set_text(&data, "overlay level");
    let mut env = Env::new();
    env.register_native("read_text", read_text_native, NativeEffects::EFFECT);
    env.set_source_fs(overlay);
    let src = format!("native fn read_text(path)\nprint(read_text({:?}))\n", data.display().to_string());
    env.run_source(&src).unwrap();
    assert_eq!(env.take_output(), ["overlay level"]);
    // Outside the run, the thread is back on its own layer.
    assert_eq!(source_fs::read_to_string(&data).unwrap(), "disk level");
}

/// `override_file_source` is an overlay stacked on the `Env`'s layer: it
/// wins over both the session-like layer below and the disk, and it stays
/// when the layer below is swapped.
#[test]
fn override_file_source_stacks_on_the_env_layer() {
    let t = Tree::new("override");
    let lib = t.write("lib.ptl", "pub fn v()\n  1\nend\n");
    let main = t.write("main.ptl", "import ./lib\nprint(lib.v())\n");
    let src = "import ./lib\nprint(lib.v())\n";
    let run = |env: &mut Env| {
        let pid = env.load_program_at(src, &main).unwrap();
        let sid = env.create_stack(pid).unwrap();
        env.run(sid).unwrap();
        env.take_output()
    };

    let mut env = Env::new();
    assert_eq!(run(&mut env), ["1"]);
    let session = Arc::new(OverlayFs::new(disk()));
    session.set_text(&lib, "pub fn v()\n  2\nend\n");
    env.set_source_fs(session.clone());
    assert_eq!(run(&mut env), ["2"]);
    env.override_file_source(&lib, "pub fn v()\n  3\nend\n");
    assert_eq!(run(&mut env), ["3"]);
    // The buffer stays when the layer under it changes.
    env.set_source_fs(disk());
    assert_eq!(run(&mut env), ["3"]);
    // Neither touched the disk.
    assert_eq!(std::fs::read_to_string(&lib).unwrap(), "pub fn v()\n  1\nend\n");
}

/// Change detection asks the layer for versions, so a host can watch an
/// overlay the way it watches files.
#[test]
fn a_source_watch_sees_an_overlay_write() {
    let t = Tree::new("watch");
    let lib = t.write("lib.ptl", "pub fn v()\n  1\nend\n");
    let main = t.write("main.ptl", "import ./lib\nlib.v()\n");
    let overlay = Arc::new(OverlayFs::new(disk()));
    let mut env = Env::new();
    env.set_source_fs(overlay.clone());
    let pid = env.load_program_at("import ./lib\nlib.v()\n", &main).unwrap();
    let watch = env.watch_program_sources(pid, Some(&main));
    assert!(!watch.changed());
    overlay.set_text(&lib, "pub fn v()\n  2\nend\n");
    assert!(watch.changed());
    assert_eq!(watch.changed_paths().len(), 1);
    assert!(watch.changed_paths()[0].ends_with("lib.ptl"));
}

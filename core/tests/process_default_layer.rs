//! A layer installed as the process default after an `Env` was made is the
//! one that `Env` reads and watches (a host that opens a session once its
//! options are read). Its own binary: the process default is global.

use std::sync::Arc;

use petal::env::Env;
use petal::source_fs::{self, DiskFs, OverlayFs};

#[test]
fn an_env_follows_a_process_default_installed_after_it() {
    let root = std::env::temp_dir().join(format!("petal-process-default-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let root = std::fs::canonicalize(&root).unwrap();
    let lib = root.join("lib.ptl");
    std::fs::write(&lib, "pub fn v()\n  1\nend\n").unwrap();
    let main = root.join("main.ptl");

    let mut env = Env::new();
    let overlay = Arc::new(OverlayFs::new(Arc::new(DiskFs)));
    overlay.set_text(&lib, "pub fn v()\n  2\nend\n");
    source_fs::set_process_default(overlay.clone());

    let pid = env.load_program_at("import ./lib\nprint(lib.v())\n", &main).unwrap();
    let watch = env.watch_program_sources(pid, Some(&main));
    let sid = env.create_stack(pid).unwrap();
    env.run(sid).unwrap();
    assert_eq!(env.take_output(), ["2"], "the overlay installed after Env::new is read");

    assert!(!watch.changed());
    overlay.set_text(&lib, "pub fn v()\n  3\nend\n");
    assert!(watch.changed(), "an edit in the installed layer is seen by the watch");

    source_fs::reset_process_default();
    let _ = std::fs::remove_dir_all(&root);
}

//! A script loaded with `load_file` comes through the process's file layer
//! (a session, here an overlay), installed after the VM was made: its first
//! load, its watch and its reloads. Its own binary: the layer is global.

use std::sync::Arc;

use petal::source_fs::{self, DiskFs, OverlayFs};
use petal_bridge::vm::Vm;

#[test]
fn a_script_loads_watches_and_reloads_through_the_installed_layer() {
    let dir = std::env::temp_dir().join(format!("petal-bridge-layer-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let main = std::fs::canonicalize(&dir).unwrap().join("main.ptl");
    // On disk it does not compile: a load that reads the disk fails.
    std::fs::write(&main, "this is not ( petal\n").unwrap();

    let mut vm = Vm::new();
    let overlay = Arc::new(OverlayFs::new(Arc::new(DiskFs)));
    overlay.set_text(&main, "let a = 1\n");
    source_fs::set_process_default(overlay.clone());

    vm.load_file(&main).expect("the layer's text loads");
    assert!(vm.changed_sources().is_empty());

    overlay.set_text(&main, "let a = 2\n");
    assert_eq!(vm.changed_sources(), vec![main.clone()], "an edit in the layer is seen");
    vm.reload().expect("the reload reads the layer");
    assert!(vm.changed_sources().is_empty());

    overlay.set_text(&main, "let a = (\n");
    assert!(vm.reload().is_err(), "a broken edit in the layer is what the reload reads");

    source_fs::reset_process_default();
    std::fs::remove_dir_all(&dir).ok();
}

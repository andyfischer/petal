//! Helpers shared by the test modules: running a snippet on a fresh
//! `Env::new()` and reading back its output, errors or warnings, and walking a
//! tree for `.ptl` files. A module whose helper differs (its own Env setup,
//! policy, or output shape) keeps its own.

use std::path::{Path, PathBuf};

use petal::env::Env;
use petal::source_map::ENTRY_FILE;

/// Run `src` and return its printed lines. Panics if it does not compile or
/// run.
pub fn run(src: &str) -> Vec<String> {
    let mut env = Env::new();
    env.run_source(src)
        .unwrap_or_else(|e| panic!("run failed: {e}\n{src}"));
    env.take_output()
}

/// [`run`], after checking that the lossless syntax tree reproduces `src`.
pub fn run_lossless(src: &str) -> Vec<String> {
    let (tree, _) = petal::cst::parse_source(src, ENTRY_FILE)
        .unwrap_or_else(|e| panic!("parse failed: {e}\n--- source ---\n{src}"));
    assert_eq!(tree.text(), src, "the syntax tree lost text");
    let mut env = Env::new();
    env.run_source(src)
        .unwrap_or_else(|e| panic!("run failed: {e}\n--- source ---\n{src}"));
    env.take_output()
}

/// Run `src` and return its output as one string, lines joined and trimmed.
/// Panics if it does not compile or run.
pub fn run_trimmed(src: &str) -> String {
    let mut env = Env::new();
    let pid = env
        .load_program(src)
        .unwrap_or_else(|e| panic!("load failed for {src:?}: {e}"));
    let sid = env.create_stack(pid).expect("create_stack");
    env.run(sid)
        .unwrap_or_else(|e| panic!("run failed for {src:?}: {e}"));
    env.take_output().join("\n").trim().to_string()
}

/// [`run_trimmed`], with a compile or runtime error returned rather than
/// panicking.
pub fn try_run(src: &str) -> Result<String, String> {
    let mut env = Env::new();
    let pid = env.load_program(src)?;
    let sid = env.create_stack(pid)?;
    env.run(sid)?;
    Ok(env.take_output().join("\n").trim().to_string())
}

/// The error `src` fails with, at compile time or at run time. Panics if it
/// succeeds.
pub fn run_err(src: &str) -> String {
    Env::new()
        .run_source(src)
        .expect_err("expected a runtime error")
}

/// The runtime error `src` fails with. Panics if it does not compile, or if
/// it runs.
pub fn runtime_err(src: &str) -> String {
    let mut env = Env::new();
    let pid = env.load_program(src).unwrap();
    let sid = env.create_stack(pid).unwrap();
    env.run(sid).unwrap_err()
}

/// The messages of the compile-time warnings for `src`. Panics if it does not
/// compile.
pub fn warnings(src: &str) -> Vec<String> {
    let mut env = Env::new();
    let pid = env
        .load_program(src)
        .unwrap_or_else(|e| panic!("load failed for {src:?}: {e}"));
    env.get_program(pid)
        .expect("program")
        .warnings
        .iter()
        .map(|d| d.message.clone())
        .collect()
}

/// Append every `.ptl` file under `dir` to `out`, descending into each
/// subdirectory whose name `skip_dir` does not reject. An unreadable
/// directory is skipped. Unsorted: callers that gather several roots sort
/// once at the end.
pub fn ptl_files(dir: &Path, out: &mut Vec<PathBuf>, skip_dir: &dyn Fn(&str) -> bool) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            if !skip_dir(p.file_name().and_then(|n| n.to_str()).unwrap_or("")) {
                ptl_files(&p, out, skip_dir);
            }
        } else if p.extension().is_some_and(|x| x == "ptl") {
            out.push(p);
        }
    }
}

/// Every `.md` file under `docs/standard-docs` (the pages `petal help`
/// prints), at any depth, as paths relative to `root`, sorted.
pub fn standard_doc_files(root: &Path) -> Vec<String> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "md") {
                out.push(p);
            }
        }
    }
    let mut paths = Vec::new();
    walk(&root.join("docs/standard-docs"), &mut paths);
    let mut out: Vec<String> = paths
        .iter()
        .map(|p| p.strip_prefix(root).unwrap_or(p).display().to_string())
        .collect();
    out.sort();
    out
}

/// The directories a walk over the repository skips: build output and
/// installed packages.
pub fn skip_build_dirs(name: &str) -> bool {
    matches!(name, "target" | "node_modules")
}

//! Walking the project's files, for `--freeze` snapshots and `materialize`.
//!
//! Build output and dependency trees are skipped by name (`.git`, `.petal`,
//! `target`, `node_modules`) whether or not a `.gitignore` says so, and
//! gitignored paths are skipped too: a snapshot of `target/` would be large
//! and nothing Petal reads. Hidden files are kept (`.gitignore` itself, a
//! `.env.example` fixture). Symlinks are not followed.

use std::path::Path;

pub const SKIPPED_DIRS: &[&str] = &[".git", ".petal", "target", "node_modules"];

/// Every file under `root`, project-relative with `/` separators, sorted.
pub fn project_files(root: &Path) -> Vec<String> {
    let walker = ignore::WalkBuilder::new(root)
        .hidden(false)
        .parents(false)
        .git_global(false)
        .require_git(false)
        .follow_links(false)
        .filter_entry(|e| {
            let is_dir = e.file_type().is_some_and(|t| t.is_dir());
            !(is_dir
                && e.depth() > 0
                && e.file_name()
                    .to_str()
                    .is_some_and(|n| SKIPPED_DIRS.contains(&n)))
        })
        .build();
    let mut out = Vec::new();
    for entry in walker.flatten() {
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(root) else {
            continue;
        };
        let parts: Vec<_> = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect();
        out.push(parts.join("/"));
    }
    out.sort();
    out
}

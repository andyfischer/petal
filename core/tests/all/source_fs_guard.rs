//! Guard: project files are read and written through `petal::source_fs`.
//!
//! Sessions (docs/standard-docs/sessions.md) overlay a project's files, and
//! every tool has to see the overlay. A tool that calls `std::fs` directly
//! quietly reads the disk instead, which under a session is stale — the bug
//! most likely to hurt the feature, and one no other test would notice. So
//! this scans `core/src` for raw filesystem access outside `source_fs.rs`
//! and fails with a pointer to the layer.
//!
//! `#[cfg(test)] mod … { … }` blocks and `tests.rs` files are skipped
//! (tests set up fixtures on the real disk). Anything else that legitimately
//! touches the disk — temp files, a tool's own output artifacts — is listed
//! in [`ALLOWED`] with the reason.

use std::path::{Path, PathBuf};

/// Calls that reach the filesystem directly.
const PATTERNS: &[&str] = &[
    "std::fs::",
    "fs::read",
    "fs::write",
    "fs::metadata",
    "fs::remove",
    "fs::create",
    "fs::rename",
    "fs::copy",
    "fs::canonicalize",
    "File::open",
    "File::create",
    "OpenOptions",
    ".is_file()",
    ".is_dir()",
    ".exists()",
    ".canonicalize()",
    ".metadata()",
    "read_dir(",
    "use std::fs",
];

/// `(file under core/src, substring of the line)`: raw access that is not
/// project source, and why.
const ALLOWED: &[(&str, &str)] = &[
    // The layer itself.
    ("source_fs.rs", ""),
    // A trace is the tool's own output artifact, written where the user can
    // open it, session or not.
    ("cli/handlers/run.rs", "std::fs::write(path, s)"),
    // The MCP server's snippet tools run `petal` on a temp file in a temp
    // directory of their own.
    ("cli/mcp/tools.rs", "std::fs::write(&file, code)"),
    ("cli/mcp/tools.rs", "std::fs::read_to_string(f)"),
    ("cli/mcp/tools.rs", "std::fs::create_dir(&path)"),
    ("cli/mcp/tools.rs", "std::fs::remove_dir_all(&self.path)"),
    // Test-only helpers (the module is `#[cfg(test)]` in lib.rs).
    ("test_corpus.rs", ""),
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The lines of `text` outside `#[cfg(test)]` modules and comments, with
/// their 1-based line numbers.
fn production_lines(text: &str) -> Vec<(usize, &str)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim_start();
        if trimmed == "#[cfg(test)]" {
            // Skip the item it annotates when that is a module with a body:
            // find its opening line, then its matching closing brace.
            let mut j = i + 1;
            while j < lines.len() && lines[j].trim_start().starts_with("#[") {
                j += 1;
            }
            if j < lines.len() {
                let item = lines[j].trim_start();
                if (item.starts_with("mod ") || item.starts_with("pub mod ")) && item.ends_with('{') {
                    let mut depth = 0i64;
                    let mut k = j;
                    while k < lines.len() {
                        depth += lines[k].matches('{').count() as i64;
                        depth -= lines[k].matches('}').count() as i64;
                        if depth <= 0 && k > j {
                            break;
                        }
                        k += 1;
                    }
                    i = k + 1;
                    continue;
                }
            }
        }
        if !trimmed.starts_with("//") {
            out.push((i + 1, line));
        }
        i += 1;
    }
    out
}

#[test]
fn project_files_go_through_source_fs() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    files.sort();
    let mut offenders = Vec::new();
    for file in files {
        let rel = file.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
        // A `tests.rs` (or `tests/`) beside a module is its `#[cfg(test)] mod
        // tests;`.
        if rel.ends_with("/tests.rs") || rel.contains("/tests/") {
            continue;
        }
        let text = std::fs::read_to_string(&file).unwrap();
        for (n, line) in production_lines(&text) {
            if !PATTERNS.iter().any(|p| line.contains(p)) {
                continue;
            }
            // `source_fs::` helpers share names with `std::fs` ones.
            let stripped = line.replace("source_fs::", "");
            if !PATTERNS.iter().any(|p| stripped.contains(p)) {
                continue;
            }
            if ALLOWED
                .iter()
                .any(|(f, needle)| rel == *f && line.contains(needle))
            {
                continue;
            }
            offenders.push(format!("  core/src/{rel}:{n}: {}", line.trim()));
        }
    }
    assert!(
        offenders.is_empty(),
        "raw filesystem access outside petal::source_fs:\n{}\n\n\
         Read and write project files through the SourceFs layer instead \
         (`env.source_fs()`, or `petal::source_fs::current()` / \
         `source_fs::read_to_string` / `is_file` / `list_dir` / `write` with an \
         `EditReason`), so sessions see it. If the access really is not project \
         source (a temp file, the package cache, a tool's output), add it to \
         ALLOWED in core/tests/all/source_fs_guard.rs with the reason.",
        offenders.join("\n")
    );
}

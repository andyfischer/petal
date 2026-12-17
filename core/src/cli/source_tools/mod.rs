//! The commands that rewrite source files: `petal fmt`, `petal lint`,
//! `petal migrate` and `petal refactor`.
//!
//! `fmt`, `lint` and `migrate` take paths the way `gofmt` and `deno fmt` do:
//! files, or directories searched recursively for `.ptl`, `.` when none is
//! given, `-` for stdin, or inline code with `-e`. A file that fails is
//! reported and skipped; the others still run.

use std::io::Read;
use std::path::{Path, PathBuf};

use crate::source_fs::{self, EditReason};

mod diff;
mod fmt;
mod lint;
mod migrate;
mod refactor;

pub(super) use fmt::handle_fmt;
pub(super) use lint::handle_lint;
pub(super) use migrate::handle_migrate;
pub(super) use refactor::handle_refactor;

/// One input: a path on disk, or stdin / `-e` text (named for messages).
struct Input {
    name: String,
    path: Option<PathBuf>,
    source: String,
}

impl Input {
    /// Write `text` to `path`, this input's file. A failure is reported and
    /// counted in `errors`; returns whether the write succeeded.
    fn write(&self, path: &Path, text: &str, why: &EditReason, errors: &mut usize) -> bool {
        let result = source_fs::write(path, text, why);
        if let Err(e) = &result {
            eprintln!("error: writing {}: {e}", self.name);
            *errors += 1;
        }
        result.is_ok()
    }

    /// Print a unified diff from this input to `text`; `label` says what
    /// `text` is (`formatted`).
    fn print_diff(&self, text: &str, label: &str) {
        print!("{}", diff::unified_diff(&self.name, &self.source, text, label));
    }
}

/// Expand the command-line paths into inputs, listing each directory's files
/// with `walk`. Unreadable paths are reported and counted in `errors`.
fn collect_inputs(
    paths: &[String],
    inline: Option<&str>,
    walk: impl Fn(&Path) -> Vec<PathBuf>,
    errors: &mut usize,
) -> Vec<Input> {
    if let Some(code) = inline {
        return vec![Input {
            name: "<inline>".to_string(),
            path: None,
            source: code.to_string(),
        }];
    }
    let default = [".".to_string()];
    let paths = if paths.is_empty() {
        &default[..]
    } else {
        paths
    };
    let mut files: Vec<PathBuf> = Vec::new();
    let mut inputs = Vec::new();
    for p in paths {
        if p == "-" {
            let mut source = String::new();
            if let Err(e) = std::io::stdin().read_to_string(&mut source) {
                eprintln!("error: reading stdin: {e}");
                *errors += 1;
            }
            inputs.push(Input {
                name: "<stdin>".to_string(),
                path: None,
                source,
            });
            continue;
        }
        let path = Path::new(p);
        if source_fs::is_dir(path) {
            files.extend(walk(path));
        } else if source_fs::exists(path) {
            files.push(path.to_path_buf());
        } else {
            eprintln!("error: {p}: no such file or directory");
            *errors += 1;
        }
    }
    for file in files {
        match source_fs::read_to_string(&file) {
            Ok(source) => inputs.push(Input {
                name: file.display().to_string(),
                path: Some(file),
                source,
            }),
            Err(e) => {
                eprintln!("error: {}: {e}", file.display());
                *errors += 1;
            }
        }
    }
    inputs
}

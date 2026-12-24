//! `petal help` looking things up in the built-in guides and the bundled
//! packages, the commands that moved under `petal package`, and output to a reader that stops early.
//!
//! These run against the real docs/standard-docs/, so they ask only for
//! what any layout of it has: the `split` builtin's heading, and the
//! language guide.

mod common;

use std::io::{BufRead, BufReader};
use std::process::Stdio;

use common::{fresh_dir, output, petal, petal_in};

/// `petal run x.ptl | head -1`: the reader closes the pipe after one line,
/// and petal stops without a panic and without an error.
#[test]
fn a_closed_stdout_ends_a_run_quietly() {
    let dir = fresh_dir("broken-pipe");
    let file = dir.join("many.ptl");
    std::fs::write(&file, "for i in range(0, 200000) do\n  print(i)\nend\n").unwrap();
    let mut child = petal()
        .args(["run", file.to_str().unwrap()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut first).unwrap();
    assert_eq!(first, "0\n");
    // The reader is gone: what petal prints next has nowhere to go.
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!err.contains("panicked"), "{err}");
    assert!(!err.contains("Broken pipe"), "{err}");
    assert_eq!(out.status.code(), Some(0), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A builtin's name finds its heading in the guides, and prints only that
/// section.
#[test]
fn help_finds_a_heading_by_name() {
    let (out, err, code) = output(petal().args(["help", "split"]));
    assert_eq!(code, 0, "{err}");
    assert!(out.starts_with("(from "), "{out}");
    assert!(out.contains("split(string: string, separator: string)"), "{out}");
    assert!(out.lines().count() < 80, "only the section: {out}");
}

/// Something that is nothing gets a pointer, not a page.
#[test]
fn help_for_nothing_suggests_and_fails() {
    let (_, err, code) = output(petal().args(["help", "zzqqxx"]));
    assert_eq!(code, 1);
    assert!(err.contains("not a command, guide or heading"), "{err}");
    let (_, err, code) = output(petal().args(["help", "splt"]));
    assert_eq!(code, 1);
    assert!(err.contains("`petal help split`"), "{err}");
}

/// A word that no title or heading has, only page text, lists those pages,
/// best first, with the lines that use it.
#[test]
fn help_for_a_word_in_page_text_lists_the_pages() {
    let (out, err, code) = output(petal().args(["help", "headless"]));
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("The pages that use it, best first"), "{out}");
    assert!(out.contains("petal help start-here/ui-apps"), "{out}");
    assert!(out.contains("\"has a headless ui host"), "a snippet: {out}");
}

/// `remove` was a command and is a builtin: the builtin has the word now,
/// and the command is named after it. A `package` command has its own page.
#[test]
fn help_for_a_moved_command() {
    let (out, err, code) = output(petal().args(["help", "remove"]));
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("remove(record, key)") || out.contains("### remove"), "{out}");
    assert!(out.contains("Also: the command `petal package remove`"), "{out}");
    let (_, err, code) = output(petal().args(["help", "vendor"]));
    assert_eq!(code, 1);
    assert!(err.contains("`petal vendor` is now `petal package vendor`"), "{err}");
    let (page, err, code) = output(petal().args(["help", "package", "add"]));
    assert_eq!(code, 0, "{err}");
    assert!(page.starts_with("NAME\n       petal-package-add"), "{page}");
    let (flag, _, _) = output(petal().args(["package", "add", "--help"]));
    assert_eq!(flag, page);
    let (group, _, code) = output(petal().args(["package", "--help"]));
    assert_eq!(code, 0);
    assert!(group.starts_with("NAME\n       petal-package -"), "{group}");
}

/// Every former top-level package command names its new place and fails.
#[test]
fn the_old_package_commands_name_the_new_ones() {
    for old in ["packages", "doc", "add", "remove", "install", "update", "vendor", "bundle"] {
        let new = if old == "packages" { "list" } else { old };
        let (out, err, code) = output(petal().args([old, "x"]));
        assert_eq!((code, out.as_str()), (1, ""), "{old}");
        assert!(err.contains(&format!("`petal {old}` is now `petal package {new}`.")), "{err}");
    }
}

#[test]
fn an_unknown_package_command_is_refused() {
    let (_, err, code) = output(petal().args(["package", "instal"]));
    assert_eq!(code, 1);
    assert!(err.contains("Did you mean `petal package install`?"), "{err}");
    let (_, err, code) = output(petal().args(["package", "init"]));
    assert_eq!(code, 1);
    assert!(err.contains("`petal init`"), "{err}");
    let (_, err, code) = output(petal().arg("package"));
    assert_eq!(code, 1);
    assert!(err.contains("Usage: petal package <command>"), "{err}");
}

/// Options stand anywhere; an unknown one is refused, naming the others.
#[test]
fn help_options_stand_anywhere() {
    let (out, err, code) = output(petal().args(["help", "builtins", "--brief"]));
    assert_eq!(code, 0, "{err}");
    assert!(out.starts_with("builtins — pages:"), "{out}");
    assert!(out.contains("petal help builtins/collections"), "{out}");
    let (_, err, code) = output(petal().args(["help", "builtins", "--short"]));
    assert_eq!(code, 1);
    assert!(err.contains("unknown option '--short'") && err.contains("--toc, --brief"), "{err}");
}

/// A word several headings answer to prints the best and names the rest.
#[test]
fn help_ranks_several_headings() {
    let (out, err, code) = output(petal().args(["help", "keys"]));
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("### keys"), "the builtin: {out}");
    assert!(out.contains("Also: 'Keys'"), "{out}");
}

/// The index lists the guides; `--toc` lists a guide's sections.
#[test]
fn help_lists_guides_and_their_sections() {
    let (out, _, code) = output(petal().args(["help"]));
    assert_eq!(code, 0);
    assert!(out.contains("Guides."), "{out}");
    assert!(out.contains("language-guide"), "{out}");
    let (out, err, code) = output(petal().args(["help", "language-guide", "--toc"]));
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("petal help language-guide"), "{out}");
}

/// `petal help <name>` documents any name a bundled package exports;
/// `petal package doc` takes packages, modules and files only, and points
/// there.
#[test]
fn help_of_a_package_export() {
    let (out, err, code) = output(petal().args(["help", "draw_rect"]));
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("fn draw_rect("), "{out}");
    assert!(!out.contains("fn draw_circle("), "only draw_rect: {out}");
    let (out, _, code) = output(petal().args(["help", "--brief", "draw_rect"]));
    assert_eq!(code, 0);
    assert_eq!(out.lines().filter(|l| l.contains("fn draw_rect(")).count(), 1, "{out}");
    let dir = fresh_dir("doc-builtin");
    for name in ["split", "no_such_name_at_all"] {
        let (_, err, code) = petal_in(&dir, &["package", "doc", name]);
        assert_eq!(code, 1);
        assert!(err.contains("no file, package or module named"), "{err}");
        assert!(err.contains(&format!("`petal help {name}`")), "{err}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `petal help` says what each bundled package is for, not only its name.
#[test]
fn help_describes_every_bundled_package() {
    let (out, err, code) = output(petal().args(["help"]));
    assert_eq!(code, 0, "{err}");
    for p in petal::env::Env::bundled_packages() {
        let what = p.description.expect("a bundled package has a description");
        let found = out.lines().any(|l| {
            let l = l.trim_start();
            l.split_whitespace().next() == Some(p.name.as_str()) && l.ends_with(&what)
        });
        assert!(found, "no line for {}: {out}", p.name);
    }
}

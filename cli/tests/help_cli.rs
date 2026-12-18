//! `petal help` looking things up in the built-in guides, `petal doc <name>`
//! for a builtin, and output to a reader that stops early.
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
    assert!(err.contains("'petal help split'"), "{err}");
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

/// A command whose name is a builtin too names the builtin at the end.
#[test]
fn help_for_a_command_named_like_a_builtin_names_both() {
    let (out, err, code) = output(petal().args(["help", "remove"]));
    assert_eq!(code, 0, "{err}");
    assert!(out.starts_with("NAME\n       petal-remove"), "{out}");
    assert!(out.contains("Also: the builtin remove(record, key)"), "{out}");
    assert!(out.contains("petal doc remove"), "{out}");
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

/// `petal doc <builtin>` documents the builtin; a name that is nothing
/// still fails, and points at `petal help`.
#[test]
fn doc_of_a_builtin_name() {
    let dir = fresh_dir("doc-builtin");
    let (out, err, code) = petal_in(&dir, &["doc", "split"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("split(string: string, separator: string)"), "{out}");
    assert!(!out.contains("fn join"), "only split: {out}");
    let (out, _, code) = petal_in(&dir, &["doc", "--brief", "split"]);
    assert_eq!(code, 0);
    assert_eq!(out.lines().filter(|l| l.contains("fn split")).count(), 1, "{out}");
    let (_, err, code) = petal_in(&dir, &["doc", "no_such_name_at_all"]);
    assert_eq!(code, 1);
    assert!(err.contains("no file, package or module named"), "{err}");
    assert!(err.contains("'petal help no_such_name_at_all'"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

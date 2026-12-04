//! `petal migrate-old-code` on files on disk: rewriting in place, `--check`
//! (a diff and exit 1, writing nothing), idempotency, `--only` and `--list`,
//! the directory walk (which skips `target/` and `node_modules/`), `-e`,
//! `old-imports` running over the batch after the text migrations, and the
//! pointers from `petal lint` to it. The library half is
//! core/tests/all/migrate_old_code.rs.

use std::path::{Path, PathBuf};
use std::process::Command;

const PETAL: &str = env!("CARGO_BIN_EXE_petal");

/// A throwaway directory, removed on drop.
struct Tree {
    root: PathBuf,
}

impl Tree {
    fn new(tag: &str) -> Tree {
        let root = std::env::temp_dir().join(format!("petal-migrate-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Tree {
            root: std::fs::canonicalize(&root).unwrap(),
        }
    }

    fn write(&self, rel: &str, content: &str) {
        let path = self.root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.root.join(rel)).unwrap()
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Run `petal <args>` in `dir`; returns (stdout, stderr, exit code).
fn petal_in(dir: &Path, args: &[&str]) -> (String, String, i32) {
    let out = Command::new(PETAL)
        .args(args)
        .current_dir(dir)
        .env_remove("PETAL_PATH")
        .env("PETAL_OFFLINE", "1")
        .output()
        .expect("failed to run petal");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

const OLD: &str = "\
export fn double(x)
  x * 2
end
const N = 4            # four
config let SPEED = 2.5
fn width(t)
  state(t) w = t * 8
  w
end
print(double(N) + SPEED + width(1))
";

/// `OLD` in the current syntax: its old forms rewritten, and its `end`
/// lines gone (`end-lines`).
const NEW: &str = "\
pub fn double(x)
  x * 2
let N = const(4)       # four
let SPEED = tunable(2.5)
fn width(t)
  memo(t) w = t * 8
  w
print(double(N) + SPEED + width(1))
";

#[test]
fn check_prints_a_diff_exits_one_and_writes_nothing() {
    let t = Tree::new("check");
    t.write("a.ptl", OLD);
    t.write("current.ptl", NEW);
    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "--check", "."]);
    assert_eq!(code, 1, "{out}\n{err}");
    assert!(out.contains("-const N = 4            # four"), "{out}");
    assert!(out.contains("+let N = const(4)       # four"), "{out}");
    assert!(out.contains("-export fn double(x)"), "{out}");
    assert!(out.contains("+pub fn double(x)"), "{out}");
    assert!(!out.contains("current.ptl"), "{out}");
    assert!(err.contains("1 of 2 file(s) need migrating"), "{err}");
    assert_eq!(t.read("a.ptl"), OLD);
    // `--dry-run` is the same flag.
    assert_eq!(petal_in(&t.root, &["migrate-old-code", "--dry-run", "."]).2, 1);
    assert_eq!(t.read("a.ptl"), OLD);
}

#[test]
fn it_rewrites_in_place_and_a_second_run_changes_nothing() {
    let t = Tree::new("write");
    // `config let` and `state(key)` were removed, so `OLD` no longer runs
    // as written; with those sites spelled as the `let` and the `memo` they
    // were, it does.
    t.write("a.ptl", OLD);
    let (_, err, code) = petal_in(&t.root, &["run", "a.ptl"]);
    assert_eq!(code, 1);
    assert!(err.contains("`config let` was removed"), "{err}");
    assert!(err.contains("`petal migrate-old-code` rewrites it"), "{err}");
    t.write("a.ptl", &OLD.replace("config let", "let").replace("state(t)", "memo(t)"));
    let (_, err, code) = petal_in(&t.root, &["run", "a.ptl"]);
    assert_eq!(code, 0, "{err}");
    t.write("a.ptl", &OLD.replace("config let", "let"));
    let (_, err, code) = petal_in(&t.root, &["run", "a.ptl"]);
    assert_eq!(code, 1);
    assert!(err.contains("`state(key)` was removed"), "{err}");
    assert!(err.contains("run `petal migrate-old-code`"), "{err}");
    t.write("a.ptl", &OLD.replace("config let", "let").replace("state(t)", "memo(t)"));
    let (before, _, code) = petal_in(&t.root, &["run", "a.ptl"]);
    assert_eq!(code, 0);
    t.write("a.ptl", OLD);

    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "a.ptl"]);
    assert_eq!(code, 0, "{out}\n{err}");
    assert_eq!(t.read("a.ptl"), NEW);
    // It says what it did, file by file.
    assert!(out.starts_with("a.ptl\n"), "{out}");
    for rule in ["export-to-pub", "const-decl-deprecated", "config-let-deprecated", "state-key-deprecated", "end-lines"]
    {
        assert!(out.contains(rule), "{rule} missing from:\n{out}");
        // The summary: per migration, how many sites in how many files.
        let line = err.lines().find(|l| l.trim_start().starts_with(rule)).unwrap_or_else(|| panic!("{rule}: {err}"));
        assert!(line.contains("in 1 file(s)"), "{line}");
    }
    assert!(err.contains("end-lines              2 `end`(s) in 1 file(s)"), "{err}");
    assert!(err.contains("migrated 1 of 1 file(s)"), "{err}");

    let (after, warn, code) = petal_in(&t.root, &["run", "a.ptl"]);
    assert_eq!(code, 0, "{warn}");
    assert_eq!(after, before);
    assert!(!warn.contains("migrate-old-code"), "{warn}");

    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "a.ptl"]);
    assert_eq!((out.as_str(), code), ("", 0), "{err}");
    assert_eq!(t.read("a.ptl"), NEW);
    assert_eq!(petal_in(&t.root, &["migrate-old-code", "--check", "a.ptl"]).2, 0);
}

#[test]
fn the_walk_skips_dependencies_build_output_and_dot_directories() {
    let t = Tree::new("walk");
    t.write("src/a.ptl", OLD);
    t.write("src/deep/b.ptl", OLD);
    t.write("target/debug/c.ptl", OLD);
    t.write("node_modules/pkg/d.ptl", OLD);
    t.write(".hidden/e.ptl", OLD);
    for skipped in ["temp", ".temp", "out", "dist", ".git", "src/deep/dist"] {
        t.write(&format!("{skipped}/x.ptl"), OLD);
    }
    let (out, err, code) = petal_in(&t.root, &["migrate-old-code"]);
    assert_eq!(code, 0, "{out}\n{err}");
    assert_eq!(t.read("src/a.ptl"), NEW);
    assert_eq!(t.read("src/deep/b.ptl"), NEW);
    assert_eq!(t.read("target/debug/c.ptl"), OLD);
    assert_eq!(t.read("node_modules/pkg/d.ptl"), OLD);
    assert_eq!(t.read(".hidden/e.ptl"), OLD);
    for skipped in ["temp", ".temp", "out", "dist", ".git", "src/deep/dist"] {
        assert_eq!(t.read(&format!("{skipped}/x.ptl")), OLD, "{skipped}");
    }
    assert!(err.contains("migrated 2 of 2 file(s)"), "{err}");
    // A skipped directory named on the command line is walked.
    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "dist"]);
    assert_eq!(code, 0, "{out}\n{err}");
    assert_eq!(t.read("dist/x.ptl"), NEW);
}

#[test]
fn only_selects_migrations_and_list_shows_them() {
    let t = Tree::new("only");
    t.write("a.ptl", OLD);
    let (out, err, code) = petal_in(
        &t.root,
        &["migrate-old-code", "--only", "export-to-pub", "--only=config-let-deprecated", "a.ptl"],
    );
    assert_eq!(code, 0, "{out}\n{err}");
    let a = t.read("a.ptl");
    assert!(a.starts_with("pub fn double(x)\n"), "{a}");
    assert!(a.contains("let SPEED = tunable(2.5)\n"), "{a}");
    assert!(a.contains("const N = 4"), "{a}");
    assert!(a.contains("state(t) w"), "{a}");

    let (_, err, code) = petal_in(&t.root, &["migrate-old-code", "--only", "prefer-pub", "a.ptl"]);
    assert_eq!(code, 1);
    assert!(err.contains("Unknown migration 'prefer-pub'"), "{err}");

    let (out, _, code) = petal_in(&t.root, &["migrate-old-code", "--list"]);
    assert_eq!(code, 0);
    for name in [
        "export-to-pub",
        "const-decl-deprecated",
        "config-let-deprecated",
        "state-key-deprecated",
        "old-imports",
    ] {
        let line = out.lines().find(|l| l.starts_with(name)).unwrap_or_else(|| panic!("{name}: {out}"));
        assert!(line.contains("2026-"), "{line}");
    }
}

#[test]
fn inline_code_prints_the_migration() {
    let t = Tree::new("inline");
    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "-e", "const N = 4\nprint(N)\n"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, "let N = const(4)\nprint(N)\n");
    let (out, _, code) = petal_in(&t.root, &["migrate-old-code", "--check", "-e", "const N = 4\n"]);
    assert_eq!(code, 1);
    assert!(out.contains("+let N = const(4)"), "{out}");
    let (_, _, code) = petal_in(&t.root, &["migrate-old-code", "--check", "-e", "let N = 4\n"]);
    assert_eq!(code, 0);
}

#[test]
fn a_site_left_for_a_hand_edit_is_reported_and_does_not_fail() {
    let t = Tree::new("hand");
    let src = "fn hp(id, d)\n  state(id) h = 100\n  h -= d\n  h\nprint(hp(1, 2))\n";
    t.write("a.ptl", src);
    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "--check", "."]);
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(err.contains("a.ptl:2:3: state-key-deprecated: `state(…) h` was removed"), "{err}");
    assert!(err.contains("(left for a hand edit)"), "{err}");
    assert!(err.contains("1 site(s) in an old form are left for a hand edit"), "{err}");
    assert_eq!(t.read("a.ptl"), src);
}

#[test]
fn an_at_rebind_is_rewritten_and_one_it_cannot_lift_is_listed() {
    let t = Tree::new("at-rebind");
    let src = "fn double(x)\n  x * 2\nend\nlet a = 1\ndouble(@a)\nprint(a)\n";
    t.write("a.ptl", src);
    let (_, err, code) = petal_in(&t.root, &["run", "a.ptl"]);
    assert_ne!(code, 0);
    assert!(err.contains("petal migrate-old-code"), "{err}");
    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "."]);
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(out.contains("5:8: at-rebind:"), "{out}");
    assert_eq!(t.read("a.ptl"), src.replace("double(@a)", "a = double(a)").replace("end\n", ""));
    let (out, _, code) = petal_in(&t.root, &["run", "a.ptl"]);
    assert_eq!((out.trim(), code), ("2", 0));

    // Two in one call: listed, left, and the file's imports wait (no
    // second error for the parse the import pass would have needed).
    let stuck = "fn add(x, y)\n  x + y\nend\nlet a = 1\nlet b = 2\nadd(@a, @b)\n";
    t.write("b.ptl", stuck);
    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "--check", "b.ptl"]);
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(err.contains("b.ptl:6:5: at-rebind:"), "{err}");
    assert!(err.contains("2 site(s) in an old form are left for a hand edit"), "{err}");
    assert!(!err.contains("error:"), "{err}");
    assert_eq!(t.read("b.ptl"), stuck);
}

/// Every old form at once, over a module and the file importing it: `@`
/// rebinds, `export`, `const X`, both forms of the removed `config let`, a
/// module's `const`, `state(key)` and an old import. `state(key)` needs the
/// file to compile to prove its rewrite, which the old import (now an error)
/// prevents until `old-imports` has run, so one run must still finish the
/// job. That second pass compiles against the modules on disk, so the
/// removed forms sit in the importer: a module still holding one (a
/// `config let`, a `state(key)`) does not parse, and an importer's
/// `state(key)` then waits for the run after the module is migrated.
#[test]
fn every_old_form_over_a_module_and_its_importer_in_one_run() {
    let t = Tree::new("all");
    let tune = "\
export const TABLE = {
  slow: 1,
  fast: 3,
}                         # speeds
export let GRAVITY = 9.5
export fn scale(x)
  x * 2
end
";
    let main = "\
import tune: *
const N = 4               # four
config let SPEED = 2.5    # px/frame
config let JUMP = tunable(4.0, 0, 10)   # already a tunable
fn width(t)
  state(t) w = t * 8
  w
end
fn double(x)
  x * 2
end
let a = 5
double(@a)
let b = 3
let r = double(double(@b))
print(a, b, r)
print(N + SPEED + width(1))
print(TABLE.fast + GRAVITY + JUMP + scale(1))
";
    t.write("tune.ptl", tune);
    t.write("main.ptl", main);

    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "--check", "."]);
    assert_eq!(code, 1, "{out}\n{err}");
    assert!(out.contains("-double(@a)\n+a = double(a)"), "{out}");
    assert!(out.contains("+pub let TABLE = const({"), "{out}");
    assert!(out.contains("+  memo(t) w = t * 8"), "{out}");
    assert!(!err.contains("hand edit"), "{err}");
    assert!(err.contains("2 of 2 file(s) need migrating"), "{err}");
    assert_eq!((t.read("tune.ptl"), t.read("main.ptl")), (tune.to_string(), main.to_string()));

    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "."]);
    assert_eq!(code, 0, "{out}\n{err}");
    assert_eq!(
        t.read("tune.ptl"),
        "\
pub let TABLE = const({
  slow: 1,
  fast: 3,
})                        # speeds
pub let GRAVITY = 9.5
pub fn scale(x)
  x * 2
"
    );
    assert_eq!(
        t.read("main.ptl"),
        "\
import ./tune
let N = const(4)          # four
let SPEED = tunable(2.5)  # px/frame
let JUMP = tunable(4.0, 0, 10)          # already a tunable
fn width(t)
  memo(t) w = t * 8
  w
fn double(x)
  x * 2
let a = 5
a = double(a)
let b = 3
b = double(b)
let r = double(b)
print(a, b, r)
print(N + SPEED + width(1))
print(TABLE.fast + GRAVITY + JUMP + scale(1))
"
    );
    // What the old program printed (`@` rebinds included), with no warning.
    let (out, err, code) = petal_in(&t.root, &["run", "main.ptl"]);
    assert_eq!((out.as_str(), code), ("10 6 12\n14.5\n18.5\n", 0), "{err}");
    assert_eq!(err, "");

    // A second run, and `--check`, find nothing.
    let migrated = (t.read("tune.ptl"), t.read("main.ptl"));
    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "."]);
    assert_eq!((out.as_str(), code), ("", 0), "{err}");
    assert_eq!((t.read("tune.ptl"), t.read("main.ptl")), migrated);
    assert_eq!(petal_in(&t.root, &["migrate-old-code", "--check", "."]).2, 0);

    // `lint --fix` touches none of the old forms.
    t.write("tune.ptl", tune);
    t.write("main.ptl", main);
    petal_in(&t.root, &["lint", "--fix", "."]);
    assert_eq!((t.read("tune.ptl"), t.read("main.ptl")), (tune.to_string(), main.to_string()));
}

#[test]
fn a_file_that_does_not_parse_is_reported_and_the_rest_are_migrated() {
    let t = Tree::new("broken");
    t.write("a.ptl", OLD);
    t.write("broken.ptl", "const = \n");
    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "."]);
    assert_eq!(code, 1, "{out}\n{err}");
    assert!(err.contains("broken.ptl"), "{err}");
    assert_eq!(t.read("a.ptl"), NEW);
}

#[test]
fn old_imports_run_after_the_text_migrations_over_the_batch() {
    let t = Tree::new("imports");
    t.write("level.ptl", "export const NAME = \"one\"\n");
    t.write("main.ptl", "import level: *\nprint(NAME)\n");
    let (_, err, code) = petal_in(&t.root, &["run", "main.ptl"]);
    assert_ne!(code, 0);
    assert!(err.contains("petal migrate-old-code"), "{err}");

    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "."]);
    assert_eq!(code, 0, "{out}\n{err}");
    assert_eq!(t.read("level.ptl"), "pub let NAME = const(\"one\")\n");
    assert_eq!(t.read("main.ptl"), "import ./level\nprint(NAME)\n");
    assert!(out.contains("old-imports: line 1: `import level` -> `import ./level`"), "{out}");
    assert!(out.contains("old-imports: line 1: `import level: *` -> `import level`"), "{out}");
    let (out, err, code) = petal_in(&t.root, &["run", "main.ptl"]);
    assert_eq!((out.as_str(), code), ("one\n", 0), "{err}");
    assert!(!err.contains("deprecated"), "{err}");

    // `--only` without it leaves the imports alone.
    t.write("main.ptl", "import level: *\nprint(NAME)\n");
    let (_, _, code) = petal_in(&t.root, &["migrate-old-code", "--only", "export-to-pub", "--check", "."]);
    assert_eq!(code, 0);
}

#[test]
fn lint_fix_leaves_old_syntax_and_points_here() {
    let t = Tree::new("lint");
    // A removed form is not lint's to read: the parse error points here.
    t.write("a.ptl", OLD);
    let (out, err, code) = petal_in(&t.root, &["lint", "--fix", "a.ptl"]);
    assert_eq!(code, 1, "{out}\n{err}");
    assert_eq!(t.read("a.ptl"), OLD, "{out}\n{err}");
    assert!(err.contains("`config let` was removed"), "{err}");
    assert!(err.contains("`petal migrate-old-code` rewrites it"), "{err}");

    // The deprecated forms the compiler still accepts.
    let old = OLD.replace("state(t)", "memo(t)").replace("config let", "let");
    t.write("a.ptl", &old);
    let (out, err, _) = petal_in(&t.root, &["lint", "--fix", "a.ptl"]);
    assert_eq!(t.read("a.ptl"), old, "{out}\n{err}");
    // The compile check warns about the ones the compiler sees …
    assert!(err.contains("run `petal migrate-old-code` [const-decl-deprecated]"), "{err}");
    // … and `old-syntax` reports the spelling it does not.
    assert!(out.contains("a.ptl:1:1: old-syntax:"), "{out}");

    // A rule that moved says where it went.
    for rule in ["prefer-pub", "const-decl-deprecated", "state-key-deprecated"] {
        let flag = format!("--rules-include={rule}");
        let (_, err, code) = petal_in(&t.root, &["lint", &flag, "a.ptl"]);
        assert_eq!(code, 1, "{rule}");
        assert!(err.contains("'petal migrate-old-code'"), "{rule}: {err}");
    }
}

#[test]
fn help_lists_the_command() {
    let t = Tree::new("help");
    let (out, _, code) = petal_in(&t.root, &["help"]);
    assert_eq!(code, 0);
    assert!(out.contains("migrate-old-code"), "{out}");
    let (out, _, code) = petal_in(&t.root, &["help", "migrate-old-code"]);
    assert_eq!(code, 0);
    assert!(out.starts_with("NAME\n       petal-migrate-old-code"), "{out}");
}

/// A project that has run no migration of the indentation change: `#f80`
/// colors, `//` comments, `elsif`, an `else if … end end` nesting, `end`
/// lines, and a file whose indentation disagrees with its `end`s. One run
/// over the directory migrates all of it; the second finds nothing.
#[test]
fn a_fully_legacy_tree_migrates_in_one_run() {
    let t = Tree::new("legacy");
    let theme = "\
// theme
export fn ink(dark)
  if dark then
    #f0f0f0 // light on dark
  elsif dark == nil then
    #808080
  else
    #101010
  end
end
";
    let main = "\
import ./theme
fn grade(n)
  if n > 8 then
    \"a\"
  else if n > 5 then
    \"b\"
  else
  // flush under the else: indentation was cosmetic
  \"c\"
  end
  end
end
let glsl = \"\"\"
#define K 1 // GLSL, not Petal
if (a) {} else if (b) {}
\"\"\"
print(ink(true).r, grade(6), glsl.length) // 240 b
";
    t.write("theme.ptl", theme);
    t.write("main.ptl", main);
    t.write("node_modules/dep/x.ptl", theme);
    let (_, err, code) = petal_in(&t.root, &["run", "main.ptl"]);
    assert_ne!(code, 0, "{err}");

    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "."]);
    assert_eq!(code, 0, "{out}\n{err}");
    assert_eq!(
        t.read("theme.ptl"),
        "\
# theme
pub fn ink(dark)
  if dark then
    :f0f0f0 # light on dark
  else if dark == nil then
    :808080
  else
    :101010
"
    );
    assert_eq!(
        t.read("main.ptl"),
        "\
import ./theme
fn grade(n)
  if n > 8 then
    \"a\"
  else if n > 5 then
    \"b\"
  else
    # flush under the else: indentation was cosmetic
    \"c\"
let glsl = \"\"\"
#define K 1 // GLSL, not Petal
if (a) {} else if (b) {}
\"\"\"
print(ink(true).r, grade(6), glsl.length) # 240 b
"
    );
    assert_eq!(t.read("node_modules/dep/x.ptl"), theme);
    assert!(err.contains("migrated 2 of 2 file(s)"), "{err}");
    for line in [
        "colour-literals        3 site(s) in 1 file(s)",
        "else-if-nesting        1 site(s) in 1 file(s)",
        "elsif-to-else-if       1 site(s) in 1 file(s)",
        "export-to-pub          1 site(s) in 1 file(s)",
        "end-lines              4 `end`(s) in 2 file(s)",
    ] {
        assert!(err.contains(line), "{line}: {err}");
    }
    assert!(err.lines().any(|l| l.trim_start().starts_with("hash-comments") && l.contains("in 2 file(s)")), "{err}");
    let (out, err, code) = petal_in(&t.root, &["run", "main.ptl"]);
    assert_eq!((out.trim(), code), ("240 b 57", 0), "{err}");
    assert_eq!(err, "");

    let migrated = (t.read("theme.ptl"), t.read("main.ptl"));
    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "."]);
    assert_eq!((out.as_str(), code), ("", 0), "{err}");
    assert_eq!((t.read("theme.ptl"), t.read("main.ptl")), migrated);
    assert_eq!(petal_in(&t.root, &["migrate-old-code", "--check", "."]).2, 0);
}

#[test]
fn except_runs_every_migration_but_the_ones_named() {
    let t = Tree::new("except");
    t.write("a.ptl", OLD);
    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "--except", "end-lines,export-to-pub", "a.ptl"]);
    assert_eq!(code, 0, "{out}\n{err}");
    let a = t.read("a.ptl");
    assert!(a.starts_with("export fn double(x)\n  x * 2\nend\nlet N = const(4)"), "{a}");
    assert!(!err.contains("end-lines"), "{err}");
    let (_, err, code) = petal_in(&t.root, &["migrate-old-code", "--except", "no-such", "a.ptl"]);
    assert_eq!(code, 1);
    assert!(err.contains("Unknown migration 'no-such'"), "{err}");
}

/// A file a gate keeps a migration from is listed at the end and fails the
/// run; the migrations before it are written, and the other files are done.
#[test]
fn a_file_skipped_by_a_gate_is_listed_and_fails_the_run() {
    let t = Tree::new("gate");
    t.write("a.ptl", OLD);
    // The formatter may not touch this file, and its indentation disagrees
    // with its `end`s: `end-lines` cannot convert it.
    let odd = "# petal-fmt-ignore-file\nexport fn f(c)\n  if c then\n  1\n  else\n  2\n  end\nend\nprint(f(true))\n";
    t.write("odd.ptl", odd);
    for check in [true, false] {
        let args: &[&str] = if check { &["migrate-old-code", "--check", "."] } else { &["migrate-old-code", "."] };
        let (out, err, code) = petal_in(&t.root, args);
        assert_eq!(code, 1, "{out}\n{err}");
        assert!(err.contains("1 skipped by a gate"), "{err}");
        assert!(err.lines().any(|l| l.starts_with("  ./odd.ptl: end-lines: ")), "{err}");
    }
    assert_eq!(t.read("a.ptl"), NEW);
    assert_eq!(t.read("odd.ptl"), odd.replace("export fn", "pub fn"));
}

#[test]
fn markdown_mode_migrates_the_petal_fences_of_md_files() {
    let t = Tree::new("markdown");
    let doc = "\
# Doc

```petal
let tint = #f80 // warm
fn double(x)
  x * 2
end
print(double(2)) // 4
```

```petal ignore
fn step(input)
  ... // elided
end
```

```petal no-migrate
print(1) // kept
```

```text
// not Petal
```
";
    t.write("docs/guide.md", doc);
    t.write("docs/a.ptl", OLD);
    t.write("node_modules/pkg/README.md", doc);
    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "--markdown", "--check", "."]);
    assert_eq!(code, 1, "{out}\n{err}");
    assert!(out.contains("-print(double(2)) // 4\n+print(double(2)) # 4"), "{out}");
    assert!(err.contains("1 of 1 file(s) need migrating"), "{err}");
    assert_eq!(t.read("docs/guide.md"), doc);

    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "--markdown", "."]);
    assert_eq!(code, 0, "{out}\n{err}");
    assert_eq!(
        t.read("docs/guide.md"),
        "\
# Doc

```petal
let tint = :f80 # warm
fn double(x)
  x * 2
print(double(2)) # 4
```

```petal ignore
fn step(input)
  ... # elided
end
```

```petal no-migrate
print(1) // kept
```

```text
// not Petal
```
"
    );
    assert!(out.contains("docs/guide.md\n  4:12: colour-literals:"), "{out}");
    assert!(err.contains("1 fence(s) do not parse"), "{err}");
    // Only Markdown files were walked.
    assert_eq!(t.read("docs/a.ptl"), OLD);
    assert_eq!(t.read("node_modules/pkg/README.md"), doc);
    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "--markdown", "."]);
    assert_eq!((out.as_str(), code), ("", 0), "{err}");
    // A Markdown file named without the flag is read as Markdown too.
    assert_eq!(petal_in(&t.root, &["migrate-old-code", "--check", "docs/guide.md"]).2, 0);
}

/// Run `petal <args>` in `dir` with `input` on stdin.
fn petal_stdin(dir: &Path, args: &[&str], input: &str) -> (String, String, i32) {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new(PETAL)
        .args(args)
        .current_dir(dir)
        .env_remove("PETAL_PATH")
        .env("PETAL_OFFLINE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to run petal");
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

/// A file that lexes but does not parse (here a generated list with no
/// commas, stale for months) still gets the migrations that read tokens
/// alone, as a Markdown fence does: its `#hex` colors are a hard error now,
/// whatever else is wrong with it. It is still reported and fails the run.
#[test]
fn a_file_that_only_lexes_gets_the_token_migrations() {
    let t = Tree::new("lexes");
    let old = "// generated\nlet xs = [\n  {a: 1}\n  {a: 2}\n]\nlet BG = #0d1117\nif a then 1 elsif b then 2 end\n";
    let new = "# generated\nlet xs = [\n  {a: 1}\n  {a: 2}\n]\nlet BG = :0d1117\nif a then 1 else if b then 2 end\n";
    t.write("git.ptl", old);
    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "--check", "."]);
    assert_eq!(code, 1, "{out}\n{err}");
    assert_eq!(t.read("git.ptl"), old);
    assert!(out.contains("+let BG = :0d1117"), "{out}");

    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "."]);
    assert_eq!(code, 1, "{out}\n{err}");
    assert_eq!(t.read("git.ptl"), new);
    assert!(err.contains("Expected ',' between list elements"), "{err}");
    assert!(err.contains("1 file(s) do not parse: only the migrations that read tokens ran on them"), "{err}");
    // Nothing is left for the tokens the second time: the parse error is
    // what remains to report.
    let (_, err, code) = petal_in(&t.root, &["migrate-old-code", "."]);
    assert_eq!(code, 1, "{err}");
    assert_eq!(t.read("git.ptl"), new);
    assert!(err.contains("could not be read"), "{err}");
}

/// `# petal-lint-ignore-file old-imports` keeps a file's imports as they
/// are written, as it keeps any other migration out of a file: a fixture of
/// an import that must not resolve stays one (a downstream engine's
/// fixture for an undefined name).
#[test]
fn an_ignore_file_comment_keeps_old_imports_out_of_a_file() {
    let t = Tree::new("ignore-imports");
    t.write("helper.ptl", "pub fn help()\n  1\n");
    let fixture = "# petal-lint-ignore-file old-imports -- must stay a bare import\nimport helper\nprint(help(), draw_rect)\n";
    t.write("fixture.ptl", fixture);
    t.write("main.ptl", "import helper\nprint(help())\n");
    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "."]);
    assert_eq!(code, 0, "{out}\n{err}");
    assert_eq!(t.read("fixture.ptl"), fixture);
    assert_eq!(t.read("main.ptl"), "import ./helper\nprint(help())\n");
}

/// Text on stdin is often a piece of something else (Petal in a
/// host-language string): the blank lines it starts with are kept, though
/// `end-lines` formats what follows them.
#[test]
fn stdin_keeps_its_leading_blank_lines() {
    let t = Tree::new("stdin");
    let (out, err, code) = petal_stdin(&t.root, &["migrate-old-code", "-"], "\n\nfn probe(x)\n    x // it\nend\n");
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, "\n\nfn probe(x)\n  x # it\n");
    // `--except old-imports` is how a fragment keeps the tool from guessing
    // at an import: `mix` here is its host's.
    let (out, err, code) =
        petal_stdin(&t.root, &["migrate-old-code", "--except", "old-imports", "-"], "let c = mix(a, b, 0.5) // blend\n");
    assert_eq!((out.as_str(), code), ("let c = mix(a, b, 0.5) # blend\n", 0), "{err}");
}

/// `old-imports` reads `[host]` in the project's petal.toml, as `petal lint`
/// and `petal lsp` do: a name the host's implicit imports or its prelude
/// files provide needs no import, and gets none (a downstream game UI: 31
/// imports were added to 17 files, one of them of a package whose names the
/// host shim defines itself).
#[test]
fn old_imports_adds_nothing_for_what_the_projects_host_provides() {
    let t = Tree::new("host");
    t.write(
        "petal.toml",
        "[package]\nname = \"screens\"\nversion = \"0.1.0\"\n\n[host]\nimports = [\"ui\"]\nprelude = [\"host/shim.ptl\", \"lib/theme.ptl\"]\n",
    );
    // Written in the old syntax throughout: the prelude files are read as
    // this run migrates them, not as they are on disk.
    t.write("host/shim.ptl", "// the host's own\nfn seam_query(name)\n  name\nend\n");
    t.write("lib/theme.ptl", "let INK = #102030\nfn ink()\n  seam_query(\"ink\")\n  INK\nend\n");
    t.write("screens/hud.ptl", "fn hud()\n  draw_rect(rect(0, 0, 4, 4), ink())\n  seam_query(\"hud\")\nend\n");
    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "."]);
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(!out.contains("old-imports"), "{out}");
    assert_eq!(t.read("lib/theme.ptl"), "let INK = :102030\nfn ink()\n  seam_query(\"ink\")\n  INK\n");
    assert_eq!(
        t.read("screens/hud.ptl"),
        "fn hud()\n  draw_rect(rect(0, 0, 4, 4), ink())\n  seam_query(\"hud\")\n"
    );
    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "--check", "."]);
    assert_eq!((out.as_str(), code), ("", 0), "{err}");

    // Without `[host]` the same screen gets `import ui`, when nothing else
    // in it is unknown.
    let bare = Tree::new("no-host");
    bare.write("hud.ptl", "fn hud()\n  draw_rect(rect(0, 0, 4, 4), :fff)\n");
    let (out, err, code) = petal_in(&bare.root, &["migrate-old-code", "."]);
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(bare.read("hud.ptl").starts_with("import ui\n"), "{}", bare.read("hud.ptl"));
}

/// A script written for a host this run cannot see calls names no package
/// here exports. A package that happens to export one of its other names is
/// then a guess: `row` in a Garden config script is `garden_config`'s, not
/// `ui`'s. Nothing is added, and the note says how to show the tool the host.
#[test]
fn old_imports_does_not_guess_when_other_names_are_unknown() {
    let t = Tree::new("guess");
    let src = "layout(row([editor(), editor()]))\n";
    t.write("window.ptl", src);
    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "window.ptl"]);
    assert_eq!(code, 0, "{out}\n{err}");
    assert_eq!(t.read("window.ptl"), src);
    assert!(err.contains("no import was added"), "{err}");
    assert!(err.contains("`-I`"), "{err}");

    // With the host's packages in reach, its package is the one imported.
    t.write("packages/host_config/petal.toml", "[package]\nname = \"host_config\"\nversion = \"0.1.0\"\n");
    t.write(
        "packages/host_config/host_config.ptl",
        "pub fn layout(x)\n  x\npub fn row(xs)\n  xs\npub fn editor()\n  1\n",
    );
    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "-I", "packages", "window.ptl"]);
    assert_eq!(code, 0, "{out}\n{err}");
    assert_eq!(t.read("window.ptl"), format!("import host_config\n\n{src}"));
}

/// `comment-to-doc` is opt-in: a plain run leaves the comments, `--only`
/// must name it with a path, and each file it changes is shown as a diff,
/// written or not.
#[test]
fn comment_to_doc_runs_only_when_named_and_prints_its_diff() {
    let t = Tree::new("comment-to-doc");
    let src = "# The helpers.\n\n# Adds one.\npub fn inc(x)\n  x + 1\n\n# Private.\nfn dec(x)\n  x - 1\n\nlet g = tunable(9.8)   # m/s^2\n";
    t.write("lib/a.ptl", src);
    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "."]);
    assert_eq!(code, 0, "{out}\n{err}");
    assert_eq!(t.read("lib/a.ptl"), src);

    let (_, err, code) = petal_in(&t.root, &["migrate-old-code", "--only", "comment-to-doc"]);
    assert_eq!(code, 1);
    assert!(err.contains("comment-to-doc runs on the files and directories named"), "{err}");
    let (_, err, code) = petal_in(&t.root, &["migrate-old-code", "--private", "lib"]);
    assert_eq!(code, 1);
    assert!(err.contains("--private and --settings are flags of `--only comment-to-doc`"), "{err}");

    let (out, err, code) = petal_in(&t.root, &["migrate-old-code", "--only", "comment-to-doc", "--check", "lib"]);
    assert_eq!(code, 1, "{out}\n{err}");
    assert!(out.contains("+@doc(\"Adds one.\")"), "{out}");
    assert!(err.contains("(run it again without --check)"), "{err}");
    assert_eq!(t.read("lib/a.ptl"), src);

    let (out, err, code) =
        petal_in(&t.root, &["migrate-old-code", "--only", "comment-to-doc", "--private", "--settings", "lib"]);
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(out.contains("-# Adds one.\n+@doc(\"Adds one.\")"), "{out}");
    assert!(err.contains("4 site(s) in 1 file(s)"), "{err}");
    assert_eq!(
        t.read("lib/a.ptl"),
        "@module_doc(\"The helpers.\")\n\n@doc(\"Adds one.\")\npub fn inc(x)\n  x + 1\n\n\
         @doc(\"Private.\")\nfn dec(x)\n  x - 1\n\n@doc(\"m/s^2\") let g = tunable(9.8)\n"
    );
    let (out, err, code) =
        petal_in(&t.root, &["migrate-old-code", "--only", "comment-to-doc", "--private", "--settings", "--check", "lib"]);
    assert_eq!(code, 0, "{out}\n{err}");

    let (out, _, _) = petal_in(&t.root, &["migrate-old-code", "--list"]);
    let line = out.lines().find(|l| l.starts_with("comment-to-doc")).unwrap_or_else(|| panic!("{out}"));
    assert!(line.contains("(opt-in: --only)"), "{line}");
}

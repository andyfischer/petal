//! `config let X = v` was removed on 2026-12-04
//! (docs/tasks/lifecycle-annotation-functions-refactor.md, Phase 6): a
//! setting is `let X = tunable(v)`. The parser's error names
//! `petal migrate-old-code`, which rewrites the old form
//! (`config-let-deprecated`, lifecycle_migration.rs and migrate_old_code.rs),
//! and `config` is an ordinary name everywhere.

use petal::env::Env;

fn load_err(src: &str) -> String {
    Env::new()
        .load_program(src)
        .err()
        .unwrap_or_else(|| panic!("{src:?} loaded"))
}

/// Run `src` and return what it printed.
fn run(src: &str) -> Vec<String> {
    let mut env = Env::new();
    let pid = env.load_program(src).unwrap_or_else(|e| panic!("{src}\n-- {e}"));
    let sid = env.create_stack(pid).unwrap();
    env.run(sid).unwrap_or_else(|e| panic!("{src}\n-- {e}"));
    env.take_output()
}

#[test]
fn config_let_is_a_parse_error_that_names_the_migration() {
    for (src, name) in [
        ("config let SPEED = 4.0\nprint(SPEED)\n", "SPEED"),
        ("pub config let G = tunable(9.8, 0, 20)\n", "G"),
        ("export config let N: int = 2\n", "N"),
        ("@rigid config let R = 3\n", "R"),
        ("@tunable(0, 9)\npub config let T = 4\n", "T"),
        ("let a = 1\nconfig let B = {x: 1}\n", "B"),
        ("fn f()\n  config let k = 2\n  k\nend\n", "k"),
    ] {
        let err = load_err(src);
        let want = format!(
            "`config let` was removed; write `let {name} = tunable(v)` (`petal migrate-old-code` \
             rewrites it)"
        );
        assert!(err.contains(&want), "{src:?}: {err}");
    }
}

#[test]
fn the_error_points_at_config() {
    let err = load_err("let a = 1\n  \npub config let B = 2\n");
    // Line 3, at `config` (column 5).
    assert!(err.contains("3:5") || err.contains("line 3, column 5"), "{err}");
}

#[test]
fn config_is_an_ordinary_name() {
    assert_eq!(run("let config = {w: 2}\nprint(config.w + 1)\n"), ["3"]);
    assert_eq!(run("fn config() 7 end\nprint(config())\n"), ["7"]);
    assert_eq!(run("var config = 1\nset config = 5\nprint(config)\n"), ["5"]);
    assert_eq!(run("let config = 4\nlet SIZE = tunable(config)\nprint(SIZE)\n"), ["4"]);
    // A setting named `config`.
    assert_eq!(run("let config = tunable(2.5, 0, 5)\nprint(config)\n"), ["2.5"]);
    let b = petal::static_value::static_bindings("let config = tunable(2.5, 0, 5)\n").unwrap();
    assert!(b[0].is_setting && b[0].name == "config");
}

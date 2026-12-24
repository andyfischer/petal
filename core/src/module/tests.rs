use super::module_path_error;
use crate::env::Env;

/// Run `entry` against a set of in-memory modules, returning its print
/// output.
fn run(modules: &[(&str, &str)], entry: &str) -> Vec<String> {
    let mut env = Env::new();
    for (name, source) in modules {
        env.register_module(name, source);
    }
    let pid = env.load_program(entry).unwrap();
    let sid = env.create_stack(pid).unwrap();
    env.run(sid).unwrap();
    env.take_output()
}

/// A tool's implicit prelude (`petal lsp` modelling a host, see
/// `project_host.rs`) may import a module the script imports too: that
/// module is the prelude's dependency, compiled before it and not bound
/// to it.
#[test]
fn an_implicit_prelude_may_import_a_module_the_script_imports() {
    let mut env = Env::new();
    env.register_module("dep", "pub fn d()\n  1\nend\n");
    env.register_module("pre", "import dep\npub fn p()\n  d() + 10\nend\n");
    env.add_tooling_implicit_imports(&["pre".to_string()]);
    let pid = env.load_program("import dep\nprint(p() + d())\n").unwrap();
    let sid = env.create_stack(pid).unwrap();
    env.run(sid).unwrap();
    assert_eq!(env.take_output(), ["12"]);
    // Not named, it is not loaded.
    let pid = env.load_program("import dep\nprint(d())\n").unwrap();
    let sid = env.create_stack(pid).unwrap();
    env.run(sid).unwrap();
    assert_eq!(env.take_output(), ["1"]);
}

/// A script may also import an implicit prelude by name (a `[host]`
/// import the script, or a prelude file joined to it, names as well):
/// the module is loaded once and is not bound into itself.
#[test]
fn a_script_may_import_its_implicit_prelude_explicitly() {
    let mut env = Env::new();
    env.register_module("dep", "pub fn d()\n  1\nend\n");
    env.register_module("pre", "import dep\npub fn p()\n  d() + 10\nend\n");
    env.add_tooling_implicit_imports(&["pre".to_string()]);
    let pid = env.load_program("import pre\nprint(p())\n").unwrap();
    let sid = env.create_stack(pid).unwrap();
    env.run(sid).unwrap();
    assert_eq!(env.take_output(), ["11"]);
    // Two of them, both named: neither binds the other.
    env.register_module("pre2", "pub fn q()\n  100\nend\n");
    env.add_tooling_implicit_imports(&["pre2".to_string()]);
    for entry in [
        "import pre\nimport pre2\nprint(p() + q())\n",
        "import pre2\nimport pre\nprint(p() + q())\n",
    ] {
        let pid = env.load_program(entry).unwrap();
        let sid = env.create_stack(pid).unwrap();
        env.run(sid).unwrap();
        assert_eq!(env.take_output(), ["111"], "{entry}");
    }
}

/// An implicit prelude is loaded when the script names one of its
/// exports, and what it re-exports counts (`ui` re-exports `ui/input`'s
/// `key_pressed`): a script that names only a re-exported name gets it.
#[test]
fn an_implicit_preludes_re_exports_open_its_gate() {
    let mut env = Env::new();
    env.register_module("pre/inner", "pub fn inner()\n  7\nend\n");
    env.register_module("pre/some", "pub fn a()\n  1\nend\npub fn b()\n  2\nend\n");
    env.register_module(
        "pre",
        "pub import pre/inner\npub import pre/some: b\npub fn own()\n  0\nend\n",
    );
    env.add_tooling_implicit_imports(&["pre".to_string()]);
    let pid = env.load_program("print(inner())\n").unwrap();
    let sid = env.create_stack(pid).unwrap();
    env.run(sid).unwrap();
    assert_eq!(env.take_output(), ["7"]);
    let pid = env.load_program("print(b())\n").unwrap();
    let sid = env.create_stack(pid).unwrap();
    env.run(sid).unwrap();
    assert_eq!(env.take_output(), ["2"]);
}

/// Like [`run`], but for a program expected to fail to load: returns the
/// error text.
fn load_err(modules: &[(&str, &str)], entry: &str) -> String {
    let mut env = Env::new();
    for (name, source) in modules {
        env.register_module(name, source);
    }
    env.load_program(entry)
        .expect_err("expected a load error")
        .to_string()
}

#[test]
fn a_memory_module_registers_under_its_full_path() {
    // The path is the module's identity, so two namespaces may ship the
    // same last segment; each binds under that segment locally.
    assert_eq!(
        run(
            &[
                ("bloom/menu", "pub fn open()\n  \"bloom\"\nend"),
                ("petal/menu", "pub fn open()\n  \"petal\"\nend"),
            ],
            "import bloom/menu\nimport petal/menu as pm\nprint(menu.open())\nprint(pm.open())",
        ),
        vec!["bloom", "petal"]
    );
}

#[test]
fn a_nested_module_may_import_another_nested_module() {
    assert_eq!(
        run(
            &[
                (
                    "bloom/menu",
                    "import bloom/motion\npub fn open()\n  motion.ease()\nend",
                ),
                ("bloom/motion", "pub fn ease()\n  \"eased\"\nend"),
            ],
            "import bloom/menu\nprint(menu.open())",
        ),
        vec!["eased"]
    );
}

#[test]
fn a_traversing_path_is_rejected_before_the_filesystem_is_touched() {
    // The parser rejects a written `a/../b`; this is the backstop for a
    // path that arrives some other way (here, a hand-built import).
    assert!(module_path_error("bloom/../etc").is_some());
    assert!(module_path_error("bloom/./menu").is_some());
    assert!(module_path_error("/bloom/menu").is_some());
    assert!(module_path_error("").is_some());
    assert!(module_path_error("bloom/menu").is_none());
    assert!(module_path_error("ui").is_none());
}

#[test]
fn a_module_path_becomes_directories_under_the_root() {
    assert_eq!(
        super::module_file_path(std::path::Path::new("/root"), "bloom/menu"),
        std::path::Path::new("/root/bloom/menu.ptl")
    );
    assert_eq!(
        super::module_file_path(std::path::Path::new("/root"), "ui"),
        std::path::Path::new("/root/ui.ptl")
    );
}

// ---- re-exports (`pub import`) -------------------------------------

/// The overload set is the property the hand-written facade
/// (`pub let f = m.f`) already had, and the one a declarative re-export
/// must not lose.
const BUTTON: &str = "pub fn button(l)\n  \"[\" ++ l ++ \"]\"\nend\n\
                          pub fn button(l, w)\n  \"[\" ++ l ++ str(w) ++ \"]\"\nend";

#[test]
fn a_plain_re_export_carries_a_whole_overload_set() {
    assert_eq!(
        run(
            &[
                ("bloom/button", BUTTON),
                ("bloom", "pub import bloom/button"),
            ],
            "import bloom: button\nprint(button(\"a\"))\nprint(button(\"a\", 2))",
        ),
        vec!["[a]", "[a2]"]
    );
}

#[test]
fn a_plain_re_export_also_binds_the_names_locally() {
    // The facade can use what it re-exports.
    assert_eq!(
        run(
            &[
                ("bloom/button", BUTTON),
                (
                    "bloom",
                    "pub import bloom/button\npub fn twice(l)\n  button(l) ++ button(l)\nend",
                ),
            ],
            "import bloom: twice\nprint(twice(\"a\"))",
        ),
        vec!["[a][a]"]
    );
}

#[test]
fn a_selective_re_export_names_exactly_what_it_passes_on() {
    assert_eq!(
        run(
            &[
                (
                    "impl",
                    "pub fn a()\n  \"a\"\nend\npub fn b()\n  \"b\"\nend",
                ),
                ("facade", "pub import impl: a"),
            ],
            "import facade\nprint(facade.a())",
        ),
        vec!["a"]
    );
    let err = load_err(
        &[
            (
                "impl",
                "pub fn a()\n  \"a\"\nend\npub fn b()\n  \"b\"\nend",
            ),
            ("facade", "pub import impl: a"),
        ],
        "import facade: b\nprint(b())",
    );
    assert!(err.contains("module 'facade' has no export 'b'"), "{err}");
}

#[test]
fn re_exporting_a_name_the_module_does_not_have_is_an_error() {
    let err = load_err(
        &[
            ("impl", "pub fn a()\n  1\nend"),
            ("facade", "pub import impl: a, nope"),
        ],
        "import facade\nprint(facade.a())",
    );
    assert!(err.contains("module 'impl' has no export 'nope'"), "{err}");
}

#[test]
fn a_local_declaration_wins_over_a_plain_re_export() {
    assert_eq!(
        run(
            &[
                ("impl", "pub fn tag(l)\n  \"impl\" ++ l\nend"),
                (
                    "facade",
                    "pub import impl\npub fn tag(l)\n  \"facade\" ++ l\nend",
                ),
            ],
            "import facade: tag\nprint(tag(\"!\"))",
        ),
        vec!["facade!"]
    );
}

#[test]
fn two_plain_re_exports_of_one_function_name_merge_by_arity() {
    assert_eq!(
        run(
            &[
                ("one", "pub fn f(a)\n  \"one\" ++ a\nend"),
                ("two", "pub fn f(a, b)\n  \"two\" ++ a ++ b\nend"),
                ("facade", "pub import one\npub import two"),
            ],
            "import facade: f\nprint(f(\"x\"))\nprint(f(\"x\", \"y\"))",
        ),
        vec!["onex", "twoxy"]
    );
}

#[test]
fn two_plain_re_exports_of_one_value_name_are_ambiguous_where_used() {
    let modules = [
        ("one", "pub let v = 1\npub let only_one = 10"),
        ("two", "pub let v = 2"),
        ("facade", "pub import one\npub import two"),
    ];
    // Nothing is wrong until someone uses the name.
    assert_eq!(
        run(&modules, "import facade\nprint(only_one)"),
        vec!["10"]
    );
    // The use is in the entry file, which never imported `one` or `two`:
    // the message names the facade and spells an import this file can
    // write, not qualifiers that are only bound inside the facade.
    let err = load_err(&modules, "import facade: v\nprint(v)");
    assert!(
        err.contains(
            "`v` is ambiguous: 'facade' re-exports it from both 'one' and 'two' — import \
                 it from one of them directly, as `import one: v`"
        ),
        "{err}"
    );
    assert!(!err.contains("one.v"), "{err}");
    let err = load_err(&modules, "import facade\nprint(facade.v)");
    assert!(err.contains("`v` is ambiguous"), "{err}");
}

#[test]
fn a_re_export_chain_passes_a_name_along() {
    assert_eq!(
        run(
            &[
                ("deep", "pub fn go()\n  \"deep\"\nend"),
                ("mid", "pub import deep"),
                ("top", "pub import mid"),
            ],
            "import top: go\nprint(go())",
        ),
        vec!["deep"]
    );
}

#[test]
fn a_re_export_cycle_is_an_error_not_a_hang() {
    let err = load_err(
        &[("a", "pub import b"), ("b", "pub import a")],
        "import a\nprint(1)",
    );
    assert!(err.contains("import cycle"), "{err}");
}

#[test]
fn a_plain_pub_import_re_exports_every_export_not_the_qualifier() {
    let modules = [
        ("bloom/menu", "pub fn open()\n  \"open\"\nend"),
        ("bloom", "pub import ./bloom/menu"),
    ];
    assert_eq!(
        run(&modules, "import bloom\nprint(open())\nprint(bloom.open())"),
        vec!["open", "open"]
    );
    let err = load_err(&modules, "import bloom: menu\nprint(menu.open())");
    assert!(err.contains("module 'bloom' has no export 'menu'"), "{err}");
}

// ---- the new import forms ------------------------------------------

const HUD: &str = "pub fn draw()\n  \"hud\"\nend\npub fn score(a)\n  \"hud1\"\nend\n\
                       pub let hud_only = 1";
const LEVEL: &str = "pub fn draw()\n  \"level\"\nend\n\
                         pub fn score(a, b)\n  \"level2\"\nend";

#[test]
fn a_plain_import_binds_every_export_bare_and_the_qualifier() {
    assert_eq!(
        run(
            &[("hud", HUD)],
            "import hud\nprint(draw())\nprint(hud.draw())\nprint(hud_only)",
        ),
        vec!["hud", "hud", "1"]
    );
}

#[test]
fn an_alias_import_binds_bare_names_and_renames_the_qualifier() {
    assert_eq!(
        run(&[("hud", HUD)], "import hud as h\nprint(draw())\nprint(h.draw())"),
        vec!["hud", "hud"]
    );
    // The module's own name is no longer a qualifier.
    let mut env = Env::new();
    env.register_module("hud", HUD);
    let pid = env.load_program("import hud as h\nprint(hud.draw())").unwrap();
    let sid = env.create_stack(pid).unwrap();
    let err = format!("{:?}", env.run(sid));
    assert!(err.contains("Undefined variable: hud"), "{err}");
}

#[test]
fn a_selective_import_binds_only_its_names_and_no_qualifier() {
    let mut env = Env::new();
    env.register_module("hud", HUD);
    // The qualifier is not bound: `hud` is an undefined name at run time.
    let pid = env.load_program("import hud: draw\nprint(draw())\nprint(hud.draw())").unwrap();
    let sid = env.create_stack(pid).unwrap();
    let err = format!("{:?}", env.run(sid));
    assert!(err.contains("Undefined variable: hud"), "{err}");
    assert_eq!(env.take_output(), vec!["hud"]);
    let pid = env.load_program("import hud: draw\nprint(hud_only)").unwrap();
    let sid = env.create_stack(pid).unwrap();
    assert!(env.run(sid).is_err());
}

#[test]
fn a_star_import_is_an_error_pointing_at_the_plain_form() {
    let err = load_err(&[("hud", HUD)], "import hud: *\nprint(draw())");
    assert!(err.contains("`import hud: *` is no longer a form"), "{err}");
    let err = load_err(
        &[("hud", HUD), ("f", "pub import hud: *")],
        "import f\nprint(1)",
    );
    assert!(err.contains("`pub import hud: *` is no longer a form"), "{err}");
}

#[test]
fn two_plain_imports_offering_one_name_are_fine_until_it_is_used_bare() {
    let modules = [("hud", HUD), ("level", LEVEL)];
    assert_eq!(
        run(
            &modules,
            "import hud\nimport level\nprint(hud.draw())\nprint(level.draw())\nprint(hud_only)",
        ),
        vec!["hud", "level", "1"]
    );
    let err = load_err(&modules, "import hud\nimport level\nprint(draw())\nlet d = draw");
    assert!(
        err.contains(
            "`draw` is ambiguous: 'hud' and 'level' export it — write `hud.draw` or \
                 `level.draw`, or pin one with `import hud: draw` [line 3, column 7]"
        ),
        "{err}"
    );
    // Each bare use is its own error.
    assert!(err.contains("[line 4, column 9]"), "{err}");
}

#[test]
fn a_selective_import_or_a_declaration_settles_an_ambiguity() {
    let modules = [("hud", HUD), ("level", LEVEL)];
    assert_eq!(
        run(
            &modules,
            "import hud\nimport level\nimport level: draw\nprint(draw())",
        ),
        vec!["level"]
    );
    assert_eq!(
        run(
            &modules,
            "import hud\nimport level\nfn draw()\n  \"mine\"\nend\nprint(draw())",
        ),
        vec!["mine"]
    );
}

#[test]
fn precedence_is_declaration_then_selective_then_plain_then_prelude() {
    // `sum` is std's; a plain import hides it, a selective import hides
    // that, a declaration hides them all.
    let modules = [
        ("a", "pub fn sum(xs)\n  \"a\"\nend"),
        ("b", "pub fn sum(xs)\n  \"b\"\nend"),
    ];
    assert_eq!(run(&modules, "print(sum([1, 2]))"), vec!["3"]);
    assert_eq!(run(&modules, "import a\nprint(sum([1, 2]))"), vec!["a"]);
    assert_eq!(
        run(&modules, "import a\nimport b: sum\nprint(sum([1, 2]))"),
        vec!["b"]
    );
    assert_eq!(
        run(
            &modules,
            "import a\nprint(sum([1, 2]))\nlet sum = fn(xs) \"mine\" end\nprint(sum([1]))",
        ),
        vec!["a", "mine"]
    );
    // A selective import and a declaration of one name is still the loud
    // collision it always was: both are explicit.
    let err = load_err(&modules, "import b: sum\nfn sum(xs)\n  1\nend\nprint(sum([1]))");
    assert!(err.contains("is imported from 'b' but is also declared"), "{err}");
}

#[test]
fn an_importers_export_shadows_the_export_of_what_it_imports() {
    // `kit` is built on `base` and redeclares `button` on purpose; a file
    // importing both gets kit's, whichever order it imports them in.
    let modules = [
        ("base", "pub fn button(l)\n  \"base\"\nend\npub let base_only = 1"),
        ("kit", "import base\npub fn button(l)\n  \"kit\"\nend"),
        ("deep", "import kit\npub fn button(l)\n  \"deep\"\nend"),
    ];
    for order in ["import base\nimport kit\n", "import kit\nimport base\n"] {
        assert_eq!(
            run(&modules, &format!("{order}print(button(1))\nprint(base_only)")),
            vec!["kit", "1"]
        );
    }
    // Transitively too.
    assert_eq!(
        run(&modules, "import base\nimport deep\nprint(button(1))"),
        vec!["deep"]
    );
}

#[test]
fn one_declaration_reached_by_two_routes_is_not_ambiguous() {
    let modules = [
        ("impl", "pub fn go()\n  \"go\"\nend"),
        ("facade", "pub import impl"),
    ];
    assert_eq!(
        run(&modules, "import impl\nimport facade\nprint(go())"),
        vec!["go"]
    );
}

#[test]
fn disjoint_overload_sets_from_two_plain_imports_merge_with_a_warning() {
    let mut env = Env::new();
    env.register_module("hud", HUD);
    env.register_module("level", LEVEL);
    let pid = env
        .load_program("import hud\nimport level\nprint(score(1))\nprint(score(1, 2))")
        .unwrap();
    let warnings: Vec<String> = env
        .get_program(pid)
        .unwrap()
        .warnings
        .iter()
        .map(|w| w.message.clone())
        .collect();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(
        warnings[0].contains(
            "`score` is exported by 'hud' and 'level' with different parameter counts"
        ),
        "{warnings:?}"
    );
    // Each call is told the module whose set it reaches, by the
    // qualifier this file binds.
    assert!(warnings[0].contains("so it calls the one from 'hud'"), "{warnings:?}");
    assert!(warnings[0].contains("(`hud.score`)"), "{warnings:?}");
    assert!(warnings[1].contains("so it calls the one from 'level'"), "{warnings:?}");
    assert!(warnings[1].contains("(`level.score`)"), "{warnings:?}");
    let sid = env.create_stack(pid).unwrap();
    env.run(sid).unwrap();
    assert_eq!(env.take_output(), vec!["hud1", "level2"]);
}

#[test]
fn the_arity_merge_warning_uses_this_files_qualifier_and_skips_arity_errors() {
    let mut env = Env::new();
    env.register_module("hud", HUD);
    env.register_module("level", LEVEL);
    let pid = env
        .load_program("import hud
import level as lv
print(score(1, 2))")
        .unwrap();
    let warnings: Vec<String> = env
        .get_program(pid)
        .unwrap()
        .warnings
        .iter()
        .map(|w| w.message.clone())
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("(`lv.score`)"), "{warnings:?}");
    // A count no set takes is an arity error, and only that.
    let pid = env
        .load_program("import hud\nimport level\nprint(score(1, 2, 3))")
        .unwrap();
    let found: Vec<String> = env
        .get_program(pid)
        .unwrap()
        .warnings
        .iter()
        .map(|w| w.message.clone())
        .collect();
    assert!(
        found.iter().any(|m| m.contains("expects 1 or 2 arguments, got 3")),
        "{found:?}"
    );
    assert!(
        !found.iter().any(|m| m.contains("different parameter counts")),
        "{found:?}"
    );
}

#[test]
fn the_same_arity_from_two_unrelated_modules_is_ambiguous_at_the_call() {
    let err = load_err(
        &[
            ("a", "pub fn f(x)\n  1\nend\npub fn f(x, y)\n  2\nend"),
            ("b", "pub fn f(x)\n  3\nend"),
        ],
        "import a\nimport b\nprint(f(1))",
    );
    assert!(err.contains("`f` is ambiguous: 'a' and 'b' export it"), "{err}");
}

/// The warnings of a program that loads.
fn warnings(modules: &[(&str, &str)], entry: &str) -> Vec<String> {
    let mut env = Env::new();
    for (name, source) in modules {
        env.register_module(name, source);
    }
    let pid = env.load_program(entry).unwrap();
    env.get_program(pid)
        .unwrap()
        .warnings
        .iter()
        .map(|w| w.message.clone())
        .collect()
}

#[test]
fn a_plain_import_hiding_a_builtin_warns_once_where_it_is_used() {
    let tween = [("tween", "pub fn clamp(a)\n  a\nend\npub fn other()\n  1\nend")];
    let w = warnings(&tween, "import tween\nprint(clamp(1))\nprint(clamp(2))");
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].contains("`clamp` here is the one module 'tween' exports, which hides the builtin"),
        "{w:?}"
    );
    // Not used bare: nothing to say. Qualified, selective: on purpose.
    assert!(warnings(&tween, "import tween\nprint(other())").is_empty());
    assert!(warnings(&tween, "import tween\nprint(tween.clamp(1))").is_empty());
    assert!(warnings(&tween, "import tween: clamp\nprint(clamp(1))").is_empty());
    // A std name counts as a builtin too.
    let w = warnings(&[("m", "pub fn sum(xs)\n  0\nend")], "import m\nprint(sum([1]))");
    assert_eq!(w.len(), 1, "{w:?}");
}

#[test]
fn only_the_bundled_copy_of_a_first_party_package_is_exempt() {
    // The exemption is for the first-party source itself, not for the
    // name: a package that merely takes a bundled package's name (a
    // manifest dependency, `vendor/`, `-I`, a host registration of
    // something else) warns like any other.
    let w = warnings(
        &[("ui", "pub fn clamp(a)\n  a\nend")],
        "import ui\nprint(clamp(1))",
    );
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("module 'ui' exports, which hides the builtin"), "{w:?}");
    // The bundled text, registered in memory the way petal-ui does it,
    // is still the first-party package.
    let bundled = crate::bundled::package("ui").expect("ui is bundled");
    let (path, source) = bundled
        .sources()
        .find(|(path, _)| *path == "src/draw.ptl")
        .expect("ui has src/draw.ptl");
    let name = format!("ui/{}", path.trim_start_matches("src/").trim_end_matches(".ptl"));
    let module = super::LoadedModule {
        name: Some(name),
        display_name: path.to_string(),
        source: source.to_string(),
        origin: None,
        stmts: Vec::new(),
        imports: Vec::new(),
        file_id: crate::source_map::FileId(1),
        requires: Vec::new(),
        module_doc: None,
    };
    assert!(crate::compiler::is_bundled_copy(&module));
    let edited = super::LoadedModule {
        source: format!("{source}\n// patched"),
        ..module
    };
    assert!(!crate::compiler::is_bundled_copy(&edited));
}

/// Each loaded module carries its file's `@module_doc`, the entry's too,
/// through the parse cache as well as without it.
#[test]
fn a_loaded_module_carries_its_module_doc() {
    let mut registry = super::ModuleRegistry::default();
    registry.register("lib", "@module_doc(\"Helpers.\", see: [\"x\"])\n\npub fn f()\n  1\n");
    registry.register("bare", "pub fn g()\n  2\n");
    let entry = "@module_doc(\"\"\"\n  The app.\n\"\"\")\nimport lib\nimport bare\nprint(f(), g())\n";
    for _ in 0..2 {
        let modules = super::load_modules(entry, None, &registry, &[]).unwrap();
        let doc = |name: Option<&str>| {
            let m = modules.iter().find(|m| m.name.as_deref() == name).unwrap();
            m.module_doc.as_ref().and_then(|d| d.cleaned_body())
        };
        assert_eq!(doc(Some("lib")).as_deref(), Some("Helpers."));
        assert_eq!(doc(Some("bare")), None);
        assert_eq!(doc(None).as_deref(), Some("The app."));
    }
}

#[test]
fn a_module_that_exports_its_own_name_is_still_a_qualifier() {
    // `import noise` binds the qualifier and, bare, the function.
    assert_eq!(
        run(
            &[("noise", "pub fn noise(x)\n  \"n\"\nend\npub fn fbm(x)\n  \"f\"\nend")],
            "import noise\nprint(noise(1))\nprint(noise.fbm(1))\nprint(noise.noise(1))",
        ),
        vec!["n", "f", "n"]
    );
}

#[test]
fn a_qualifier_spelled_like_a_builtin_still_reaches_its_module() {
    // `random` is a builtin; a module of that name that exports no `random`
    // leaves the bare name to the builtin and the qualifier to itself.
    let modules = [("random", "pub fn fbm(x)\n  \"fbm\"\nend")];
    assert_eq!(
        run(&modules, "import random\nprint(random.fbm(1))\nprint(type(random()))"),
        vec!["fbm", "float"]
    );
    // A binding of the file's own takes the name back, as ever.
    assert_eq!(
        run(&modules, "import random\nlet random = {fbm: 3}\nprint(random.fbm)"),
        vec!["3"]
    );
    assert_eq!(
        run(
            &modules,
            "import random\nfn f(random)\n  random.fbm\nend\nprint(f({fbm: 4}))\nprint(random.fbm(1))",
        ),
        vec!["4", "fbm"]
    );
}

// ---- relative paths and canonical identity --------------------------

#[test]
fn a_relative_import_between_memory_modules_resolves_against_the_importers_name() {
    assert_eq!(
        run(
            &[
                ("bloom/menu", "import ./motion\npub fn open()\n  ease()\nend"),
                ("bloom/motion", "pub fn ease()\n  \"eased\"\nend"),
                ("bloom/widgets/button", "import ../motion\npub fn b()\n  motion.ease()\nend"),
            ],
            "import bloom/menu\nimport bloom/widgets/button\nprint(open())\nprint(b())",
        ),
        vec!["eased", "eased"]
    );
    let err = load_err(
        &[("a", "import ../x\npub let v = 1")],
        "import a\nprint(1)",
    );
    assert!(err.contains("climbs above"), "{err}");
}

#[test]
fn a_relative_import_from_a_program_with_no_path_names_a_registered_module() {
    assert_eq!(
        run(&[("hud", HUD)], "import ./hud\nprint(draw())"),
        vec!["hud"]
    );
    let err = load_err(&[], "import ./nope\nprint(1)");
    assert!(err.contains("has no file path"), "{err}");
}

/// What the check reports for a program that loads.
fn findings(modules: &[(&str, &str)], entry: &str) -> String {
    let mut env = Env::new();
    for (name, source) in modules {
        env.register_module(name, source);
    }
    let pid = env.load_program(entry).unwrap();
    let program = env.get_program(pid).unwrap();
    program.warnings.iter().map(|d| format!("{}\n", d.message)).collect()
}

#[test]
fn a_selective_import_of_a_private_name_says_pub_is_missing() {
    let model = "fn f() 1\nlet LIMIT = 2\nclass Point\n  x: num,\nenum Side\n  left,\n\
                 state n = 0\nvar hits = 0\npub fn g() 3\n";
    for (name, keyword) in [
        ("f", "fn"),
        ("LIMIT", "let"),
        ("Point", "class"),
        ("Side", "enum"),
        ("n", "state"),
        ("hits", "var"),
    ] {
        let err = load_err(&[("model", model)], &format!("import ./model: {name}\nprint(1)"));
        assert!(
            err.contains(&format!(
                "has no export '{name}': it is declared there without `pub` (write `pub {keyword} \
                 {name}`); exports: g"
            )),
            "{err}"
        );
    }
    let err = load_err(&[("model", "fn f() 1")], "import ./model: f\nprint(f())");
    assert!(err.contains("(write `pub fn f`); exports: none"), "{err}");
    // A name that is not there at all reads as before.
    let err = load_err(&[("model", model)], "import ./model: nope\nprint(1)");
    assert!(err.contains("has no export 'nope' (exports: g)"), "{err}");
}

#[test]
fn a_bare_use_of_an_imported_files_private_name_says_pub_is_missing() {
    let modules = [("model", "fn balance(x) x\nlet RATE = 2\npub fn g() 3")];
    let found = findings(&modules, "import ./model\nprint(balance(1), RATE)");
    assert!(
        found.contains(
            "unknown function `balance`: nothing by that name is in scope — ./model declares it \
             without `pub`; write `pub fn balance` there"
        ),
        "{found}"
    );
    assert!(
        found.contains(
            "undefined variable `RATE` — ./model declares it without `pub`; write `pub let RATE` \
             there"
        ),
        "{found}"
    );
    // A selective import of another name reaches the same file.
    let found = findings(&modules, "import ./model: g\nprint(g(), balance(1))");
    assert!(found.contains("./model declares it without `pub`"), "{found}");
    // Two files declare it: neither is named. No file declares it: as before.
    let two = [modules[0], ("other", "fn balance(x) x")];
    let found = findings(&two, "import ./model\nimport ./other\nprint(balance(1))");
    assert!(found.contains("`balance`") && !found.contains("without `pub`"), "{found}");
    let found = findings(&modules, "import ./model\nprint(nope(1))");
    assert!(found.contains("and it is not a builtin"), "{found}");
}

#[test]
fn a_packages_private_name_is_not_the_importers_to_export() {
    let modules = [("bloom", "fn _pad() 1\npub fn g() 3")];
    let err = load_err(&modules, "import bloom: _pad\nprint(_pad())");
    assert!(
        err.contains("module 'bloom' has no export '_pad': it is private to bloom; exports: g"),
        "{err}"
    );
    let found = findings(&modules, "import bloom\nprint(_pad())");
    assert!(found.contains("in scope — it is private to bloom"), "{found}");
    assert!(!found.contains("write `pub"), "{found}");
}

#[test]
fn a_package_module_is_one_module_however_it_is_reached() {
    // `./motion` inside the package and `bloom/motion` from outside: one
    // module, so its top-level code runs once and its state is shared.
    let mut env = Env::new();
    env.register_package(
        "bloom",
        [
            ("motion", "print(\"motion loaded\")\npub var n = 0\npub fn bump()\n  set n = get n + 1\n  get n\nend"),
            ("menu", "import ./motion\npub fn open()\n  motion.bump()\nend"),
            ("bar", "import bloom/motion\npub fn tick()\n  motion.bump()\nend"),
        ],
    )
    .unwrap();
    let pid = env
        .load_program(
            "import bloom/menu\nimport bloom/bar\nimport bloom/motion\n\
                 print(menu.open())\nprint(bar.tick())\nprint(motion.bump())",
        )
        .unwrap();
    let sid = env.create_stack(pid).unwrap();
    env.run(sid).unwrap();
    assert_eq!(env.take_output(), vec!["motion loaded", "1", "2", "3"]);
    let names: Vec<String> = env
        .module_manifest(pid)
        .into_iter()
        .map(|m| m.name)
        .collect();
    assert_eq!(names.iter().filter(|n| n.contains("motion")).count(), 1, "{names:?}");
    assert!(names.contains(&"bloom/motion.ptl".to_string()), "{names:?}");
}

#[test]
fn a_relative_import_may_not_leave_an_in_memory_package() {
    let mut env = Env::new();
    env.register_module("secret", "pub let v = 1");
    env.register_package("bloom", [("menu", "import ../secret\npub let m = 1")])
        .unwrap();
    let err = env.load_program("import bloom/menu\nprint(1)").unwrap_err();
    assert!(err.contains("leaves the package 'bloom'"), "{err}");
}

#[test]
fn a_bare_name_is_a_package_never_a_missing_file() {
    let err = load_err(&[], "import nope\nprint(1)");
    assert!(err.contains("there is no package named 'nope'"), "{err}");
}

#[cfg(not(feature = "glsl"))]
#[test]
fn a_library_left_out_of_the_build_names_its_feature() {
    assert!(crate::bundled::OMITTED_LIBRARIES.contains(&("glsl", "glsl")));
    let err = load_err(&[], "import glsl\nprint(1)");
    assert!(
        err.contains(
            "package `glsl` is not in this build of Petal: enable the `glsl` feature of the \
                 `petal` crate, or register it with `register_package` (see `petal package bundle`)"
        ),
        "{err}"
    );
    // A host that registers the package is not refused.
    assert_eq!(
        run(&[("glsl", "pub let v = 7")], "import glsl\nprint(v)"),
        vec!["7"]
    );
}

/// A bundled library's directory in the form `petal package bundle` writes it:
/// its `petal.toml` and each module's source.
#[cfg(not(feature = "bloom"))]
fn library_as_bundled(dir: &str) -> Vec<(String, String)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(dir);
    let package = crate::package::Package::from_dir(&root).unwrap();
    let mut modules = vec![(
        crate::package::MANIFEST_FILE.to_string(),
        std::fs::read_to_string(root.join(crate::package::MANIFEST_FILE)).unwrap(),
    )];
    for module in &package.info.modules {
        modules.push((module.clone(), package.load(module).unwrap().source));
    }
    modules
}

/// What `petal package bundle` carries for a program that imports bloom — bloom
/// and text_layout, registered from memory — loads in a host built
/// without the libraries (the wasm runtimes).
#[cfg(not(feature = "bloom"))]
#[test]
fn a_bundled_library_registered_from_memory_loads_where_it_is_left_out() {
    let entry = "import bloom\nimport text_layout\nprint(1)";
    let mut env = Env::new();
    let err = env.load_program(entry).unwrap_err().to_string();
    assert!(err.contains("not in this build of Petal"), "{err}");
    env.register_package("text_layout", library_as_bundled("../core-stdlib/text-layout"))
        .unwrap();
    env.register_package("bloom", library_as_bundled("../core-stdlib/bloom"))
        .unwrap();
    // Their manifests ride along, so their [requires] are checked.
    let err = env.load_program(entry).unwrap_err().to_string();
    assert!(err.contains("requires the host interface `ui`"), "{err}");
    let ui = crate::bundled::package("ui").unwrap().manifest();
    let ui = crate::package::Manifest::parse(ui, std::path::Path::new("ui")).unwrap();
    env.provides("ui", &ui.version.unwrap()).unwrap();
    // The rest of the load wants the ui natives, which a petal-ui host
    // registers: compiling what `import bloom` loads stops short of that.
    let err = env.load_program(entry).unwrap_err().to_string();
    assert!(err.contains("needs native fns this host does not register"), "{err}");
    let (exports, modules) = env.exports_and_modules_of("bloom").unwrap();
    assert!(exports.iter().any(|e| e == "button"), "{exports:?}");
    assert!(modules.iter().any(|m| m.starts_with("text_layout")), "{modules:?}");
    // Nothing comes from an embedded copy: there is none.
    assert_eq!(env.bundled_libraries_loaded(entry, None).unwrap(), Vec::<&str>::new());
}

#[cfg(not(feature = "glsl"))]
#[test]
fn an_import_of_a_left_out_library_is_not_a_bundled_library_loaded() {
    let err = Env::new()
        .bundled_libraries_loaded("import glsl\nprint(1)", None)
        .unwrap_err();
    assert!(err.to_string().contains("not in this build of Petal"), "{err}");
}

#[cfg(feature = "libraries")]
#[test]
fn the_bundled_libraries_a_program_loads_are_named_in_bundling_order() {
    let env = Env::new();
    let loaded = |src: &str| env.bundled_libraries_loaded(src, None).unwrap();
    assert_eq!(loaded("import glsl\nprint(1)"), ["glsl"]);
    // bloom's own modules import text_layout.
    assert_eq!(loaded("import bloom\nprint(1)"), ["bloom", "text_layout"]);
    assert_eq!(loaded("import text_layout/fit\nprint(1)"), ["text_layout"]);
    // Every host carries ui and the builtin packages: they are not libraries.
    assert!(loaded("import ui\nimport noise\nprint(1)").is_empty());
    // A host registration of the name is not the embedded copy.
    let mut env = Env::new();
    env.register_package("glsl", [("glsl", "pub let v = 7")]).unwrap();
    assert!(env.bundled_libraries_loaded("import glsl\nprint(v)", None).unwrap().is_empty());
}

#[cfg(feature = "glsl")]
#[test]
fn a_library_in_the_build_resolves() {
    assert!(crate::bundled::LIBRARIES.contains(&"glsl"));
    assert!(crate::bundled::OMITTED_LIBRARIES.iter().all(|(name, _)| *name != "glsl"));
    assert!(crate::bundled::package("glsl").is_some());
}

#[test]
fn a_bundled_package_is_the_last_place_a_name_is_looked_up() {
    // `core/math` is bundled; a host registration of the same path wins.
    assert_eq!(run(&[], "import core/math\nprint(abs(-2))"), vec!["2"]);
    assert_eq!(
        run(
            &[("core/math", "pub fn mine()\n  \"host\"\nend")],
            "import core/math\nprint(mine())",
        ),
        vec!["host"]
    );
}

#[test]
fn normalizing_a_path_folds_dots_without_the_filesystem() {
    use std::path::Path;
    assert_eq!(
        super::normalize_lexical(Path::new("/a/b/./c/../d.ptl")),
        Some(Path::new("/a/b/d.ptl").to_path_buf())
    );
    assert_eq!(super::normalize_lexical(Path::new("a/../../x")), None);
    assert_eq!(
        super::relative_module_name(Path::new("/p/game"), Path::new("/p/game/ui/hud.ptl")),
        "ui/hud"
    );
    assert_eq!(
        super::relative_module_name(Path::new("/p/game"), Path::new("/p/shared/rng.ptl")),
        "../shared/rng"
    );
}

#[test]
fn a_plain_import_without_pub_binds_locally_only() {
    let err = load_err(
        &[
            ("impl", "pub fn a()\n  \"a\"\nend"),
            ("plain", "import impl\npub fn use_a()\n  a()\nend"),
        ],
        "import plain: a\nprint(a())",
    );
    assert!(err.contains("module 'plain' has no export 'a'"), "{err}");
    assert_eq!(
        run(
            &[
                ("impl", "pub fn a()\n  \"a\"\nend"),
                ("plain", "import impl\npub fn use_a()\n  a()\nend"),
            ],
            "import plain: use_a\nprint(use_a())",
        ),
        vec!["a"]
    );
}

#[test]
fn a_re_exported_name_reaches_a_nested_path_facade() {
    assert_eq!(
        run(
            &[
                ("bloom/button", BUTTON),
                ("bloom/menu", "pub fn open()\n  \"m\"\nend"),
                (
                    "bloom/all",
                    "pub import bloom/button\npub import bloom/menu",
                ),
            ],
            "import bloom/all: button, open\nprint(button(\"a\"))\nprint(open())",
        ),
        vec!["[a]", "m"]
    );
}

#[test]
fn a_plain_re_export_composes_with_cross_module_overload_merging() {
    // A plainly imported `ui` has `f(a)`; a library adds `f(a, b)`; the
    // facade re-exports the library and the entry pins `f` from it. Both
    // arities have to survive the two hops — the merge inside the
    // facade, and the cross-tier merge at the importer.
    assert_eq!(
        run(
            &[
                ("ui", "pub fn f(a)\n  \"ui\" ++ a\nend"),
                ("ext", "pub fn f(a, b)\n  \"ext\" ++ a ++ b\nend"),
                ("facade", "pub import ext"),
            ],
            "import ui\nimport facade: f\nprint(f(\"x\"))\nprint(f(\"x\", \"y\"))",
        ),
        vec!["uix", "extxy"]
    );
}

#[test]
fn a_plain_re_export_carries_classes_and_vars() {
    assert_eq!(
        run(
            &[
                (
                    "impl",
                    "pub class Point\n  x: int\nend\n\
                         pub var hits = 0\n\
                         pub fn bump()\n  set hits = get hits + 1\nend",
                ),
                ("facade", "pub import impl"),
            ],
            "import facade: Point, hits, bump\n\
                 bump()\nlet p = Point(3)\nprint(str(p.x) ++ \"/\" ++ str(hits))",
        ),
        vec!["3/1"]
    );
}

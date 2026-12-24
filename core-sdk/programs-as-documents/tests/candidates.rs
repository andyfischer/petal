//! Values the program chose among literals (an `if`'s arm, a `??`'s side,
//! a list entry read at a computed index, a `map` item's field): the
//! resolver edits the literal that holds the value the output shows, and
//! the rerun confirms it was the one that ran.

mod common;

use common::{key_of, run, value_runner};
use petal::static_value::StaticValue;
use programs_as_documents::{Intent, Resolution, ResolveOptions, ResolvedEdit, Step, resolve};

fn edit(res: Resolution) -> ResolvedEdit {
    match res {
        Resolution::Edit(e) => e,
        other => panic!("expected an edit, got {other:?}"),
    }
}

fn text(src: &str, tag: &str, i: usize, to: &str) -> Resolution {
    let r = value_runner();
    let doc = run(&r, src);
    let intent = Intent::SetText { target: key_of(&doc, tag, i), text: to.into() };
    resolve(&r, &doc, &intent, &ResolveOptions::default())
}

#[test]
fn the_arm_of_an_if_that_ran_is_edited() {
    let src = "fn tab(on)\n  <text>{if on then \"Active\" else \"Idle\" end}</text>\nend\n[tab(true), tab(false)]\n";
    let e = edit(text(src, "text", 1, "Sleeping"));
    assert_eq!(e.source, src.replace("\"Idle\"", "\"Sleeping\""));
    assert_eq!(e.step, Step::DirectLiteral);
    let e = edit(text(src, "text", 0, "On"));
    assert_eq!(e.source, src.replace("\"Active\"", "\"On\""));
}

#[test]
fn the_side_of_a_coalesce_that_ran_is_edited() {
    let src = "fn tile(region)\n  <text>{region ?? \"Anywhere\"}</text>\nend\n[tile(\"Alps\"), tile(nil)]\n";
    let e = edit(text(src, "text", 0, "Rockies"));
    assert_eq!(e.source, src.replace("\"Alps\"", "\"Rockies\""));
    let e = edit(text(src, "text", 1, "Nowhere"));
    assert_eq!(e.source, src.replace("\"Anywhere\"", "\"Nowhere\""));
}

#[test]
fn a_list_entry_read_at_a_computed_index_is_edited() {
    let src = "fn notes(ns)\n  map(range(len(ns)), fn(i) -> <text>{ns[i]}</text>)\nend\nnotes([\"one\", \"two\", \"three\"])\n";
    let e = edit(text(src, "text", 1, "deux"));
    assert_eq!(e.source, src.replace("\"two\"", "\"deux\""));
}

#[test]
fn a_map_items_field_read_through_an_if_is_edited_in_its_entry() {
    let src = "let TABS = [{id: \"a\", label: \"Home\"}, {id: \"b\", label: \"Friends\"}]
fn bar(special)
  map(TABS, fn(t)
    let label = if t.id == \"a\" then special else t.label end
    <text>{label}</text>
  )
end
bar(\"Start\")
";
    // The item's own label.
    let e = edit(text(src, "text", 1, "Pals"));
    assert_eq!(e.source, src.replace("label: \"Friends\"", "label: \"Pals\""));
    // The other arm: the argument.
    let e = edit(text(src, "text", 0, "Begin"));
    assert_eq!(e.source, src.replace("bar(\"Start\")", "bar(\"Begin\")"));
}

#[test]
fn a_field_an_if_chooses_is_edited_in_the_arm_that_ran() {
    let r = value_runner();
    let src = "fn chip(on)\n  <chip fill={if on then :FFFFFF else :112233 end} />\nend\n[chip(true), chip(false)]\n";
    let doc = run(&r, src);
    let intent = Intent::SetField {
        target: key_of(&doc, "chip", 1),
        field: "fill".into(),
        value: StaticValue::Color { r: 0x44, g: 0x55, b: 0x66, a: None },
    };
    let e = edit(resolve(&r, &doc, &intent, &ResolveOptions::default()));
    assert!(e.source.contains("else :445566 end"), "{}", e.source);
}

#[test]
fn a_text_no_literal_holds_is_still_refused() {
    let src = "fn n(i)\n  <text>{\"{i + 1}\"}</text>\nend\n[n(1)]\n";
    assert!(matches!(text(src, "text", 0, "x"), Resolution::Unresolved { .. }));
}

#[test]
fn a_templates_hole_is_edited_where_its_value_comes_from() {
    let src = "fn tile(common)\n  <text>{\"{common} in common\"}</text>\nend\n[tile(3), tile(5)]\n";
    // A number stays a number.
    let e = edit(text(src, "text", 1, "7 in common"));
    assert_eq!(e.source, src.replace("tile(5)", "tile(7)"));
    // A string through a name.
    let src = "fn why(name)\n  let label = \"Why you're seeing {name}\"\n  <text>{label}</text>\nend\n[why(\"Omar\")]\n";
    let e = edit(text(src, "text", 0, "Why you're seeing Priya"));
    assert_eq!(e.source, src.replace("\"Omar\"", "\"Priya\""));
}

#[test]
fn a_templates_own_text_is_rewritten_around_its_hole() {
    let src = "fn why(name)\n  <text>{\"Why you're seeing {name}\"}</text>\nend\n[why(\"Omar\"), why(\"Jun\")]\n";
    match text(src, "text", 0, "Suggested: Omar") {
        // The template draws both: a choice.
        Resolution::NeedsChoice { options, .. } => {
            let e = options[0].edit.as_ref().unwrap();
            assert_eq!(e.source, src.replace("\"Why you're seeing {name}\"", "\"Suggested: {name}\""));
        }
        other => panic!("{other:?}"),
    }
    let src = "fn n(c)\n  <text>{\"{c} \\\"likes\\\"\"}</text>\nend\n[n(4)]\n";
    let e = edit(text(src, "text", 0, "4 {hearts}"));
    assert!(e.source.contains("\"{c} \\{hearts}\""), "{}", e.source);
}

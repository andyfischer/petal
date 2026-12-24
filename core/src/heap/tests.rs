use super::text::{INLINE_TEXT, Text};
use super::*;

/// A reclaimed slot is reused, but the reuse mints a new id: the stale id
/// is neither equal to the new one nor live. (Before generational ids the
/// two compared equal and the stale id dereferenced to the new list.)
#[test]
fn a_reused_slot_does_not_alias_a_stale_id() {
    let mut heap = Heap::new();
    let old = heap.alloc_list(vec![Value::Int(1)]);
    heap.sweep();
    let new = heap.alloc_list(vec![Value::Int(2)]);

    assert_eq!(new.index(), old.index(), "the slot is reused");
    assert_ne!(new, old);
    assert_ne!(Value::List(new), Value::List(old));
    assert!(!heap.is_live(Value::List(old)));
    assert!(heap.is_live(Value::List(new)));
    assert_eq!(heap.try_get_list(old), None);
    assert_eq!(heap.try_get_list(new), Some(&[Value::Int(2)][..]));
}

#[test]
fn a_swept_but_unreused_id_is_not_live() {
    let mut heap = Heap::new();
    let s = heap.alloc_string("gone".to_string());
    let kept = heap.alloc_string("kept".to_string());
    heap.mark_value(Value::String(kept));
    heap.sweep();

    assert!(!heap.is_live(Value::String(s)));
    assert_eq!(heap.try_get_string(s), None);
    assert_eq!(heap.try_get_string(kept), Some("kept"));
    // An enum variant's tag is permanent, so the variant is live while
    // its payload is.
    let data = heap.alloc_list(vec![]);
    let variant = heap.enum_variant(kept, data);
    assert!(heap.is_live(variant));
    heap.sweep();
    assert!(!heap.is_live(variant), "the unrooted payload went");
    let Value::EnumVariant { tag, .. } = variant else { unreachable!() };
    assert_eq!(heap.tag_str(tag), "kept", "the tag stays");
}

/// Marking a stale id must not resurrect the slot's new occupant.
#[test]
fn marking_a_stale_id_marks_nothing() {
    let mut heap = Heap::new();
    let old = heap.alloc_list(vec![]);
    heap.sweep();
    let new = heap.alloc_list(vec![]);
    assert_eq!(new.index(), old.index());

    heap.mark_value(Value::List(old));
    heap.sweep();
    assert!(!heap.is_live(Value::List(new)));
}

/// Re-interning content after its string was collected hands out a fresh
/// id, and the intern table never returns the stale one.
#[test]
fn interning_after_collection_mints_a_fresh_id() {
    let mut heap = Heap::new();
    let old = heap.intern_str("hello");
    heap.sweep();
    let new = heap.intern_str("hello");
    assert_ne!(new, old);
    assert_eq!(heap.intern_str("hello"), new);
    assert_eq!(heap.get_string(new), "hello");
}

/// Text up to [`INLINE_TEXT`] bytes is held in the slot, longer text in
/// one allocation; either way the string reads back as it was written,
/// counts its code points, and interns to one id.
#[test]
fn short_text_is_inline_and_long_text_is_boxed() {
    let mut heap = Heap::new();
    let cases = [
        String::new(),
        "a".to_string(),
        "x".repeat(INLINE_TEXT),
        "x".repeat(INLINE_TEXT + 1),
        // A multi-byte character ending exactly at the inline limit, and
        // one that would straddle it.
        format!("{}é", "x".repeat(INLINE_TEXT - 2)),
        format!("{}é", "x".repeat(INLINE_TEXT - 1)),
        "日本語のテキスト".to_string(),
    ];
    for text in &cases {
        let id = heap.alloc_string(text.clone());
        let obj = &heap.strings.get(id.raw()).text;
        assert_eq!(matches!(obj, Text::Inline { .. }), text.len() <= INLINE_TEXT, "{text:?}");
        assert_eq!(heap.get_string(id), text);
        assert_eq!(heap.string_char_len(id), text.chars().count(), "{text:?}");
        assert_eq!(heap.intern_str(text), id, "{text:?}");
    }
}

/// The intern table holds ids, not text: a reclaimed string's entry goes
/// with it, and every other string is still found afterwards.
#[test]
fn the_intern_table_follows_the_strings_it_names() {
    let mut heap = Heap::new();
    let keep: Vec<StringId> = (0..200).map(|i| heap.intern_str(&format!("keep-{i}"))).collect();
    for i in 0..200 {
        heap.intern_str(&format!("drop-{i}-{}", "z".repeat(i % 40)));
    }
    for &id in &keep {
        heap.mark_value(Value::String(id));
    }
    heap.sweep();
    assert_eq!(heap.intern_table.len(), keep.len());
    for (i, &id) in keep.iter().enumerate() {
        assert_eq!(heap.intern_str(&format!("keep-{i}")), id);
    }
    // Content that was collected is allocated afresh, then found.
    let again = heap.intern_str("drop-3-zzz");
    assert_eq!(heap.intern_str("drop-3-zzz"), again);
    assert_eq!(heap.intern_table.len(), keep.len() + 1);
}

/// A slot whose generations are exhausted is retired, not wrapped: it is
/// never handed out again.
#[test]
fn an_exhausted_slot_is_retired() {
    let mut slab: Slab<u8> = Slab::new();
    let a = slab.alloc(1);
    slab.slots[a.index() as usize].high_water = u32::MAX;
    slab.slots[a.index() as usize].generation = u32::MAX;
    slab.sweep_with(|_, _| {});

    let b = slab.alloc(2);
    assert_ne!(b.index(), a.index());
    assert_eq!(slab.slot_count(), 2);
    slab.sweep_with(|_, _| {});
    assert_ne!(slab.alloc(3).index(), a.index());
}

/// `inherit_generations` raises high-water marks and extends with dead
/// slots, so a replacement slab never reissues an id the replaced one had.
#[test]
fn inherit_generations_never_reissues_a_replaced_slab_s_ids() {
    let mut live: Slab<u8> = Slab::new();
    let snapshot = live.clone();
    // The live slab moves on: two slots, the first reused once.
    let first = live.alloc(1);
    live.sweep_with(|_, _| {});
    let reused = live.alloc(2);
    let second = live.alloc(3);
    assert_eq!(reused.index(), first.index());
    let held = [first, reused, second];

    let mut restored = snapshot.clone();
    restored.inherit_generations(&live, || 0);
    assert_eq!(restored.slot_count(), 2);
    for _ in 0..4 {
        let id = restored.alloc(9);
        assert!(!held.contains(&id), "reissued {id:?}");
    }
}

#[test]
fn list_append_does_not_mutate_the_input() {
    let mut heap = Heap::new();
    let original = heap.alloc_list(vec![Value::Int(1), Value::Int(2)]);

    let grown = heap.list_append(original, Value::Int(3));

    // A new, distinct list is returned with the extra element…
    assert_ne!(original, grown);
    assert_eq!(
        heap.get_list(grown),
        &[Value::Int(1), Value::Int(2), Value::Int(3)]
    );
    // …and the original list is untouched (value semantics).
    assert_eq!(heap.get_list(original), &[Value::Int(1), Value::Int(2)]);
}

#[test]
fn list_append_to_empty_list() {
    let mut heap = Heap::new();
    let empty = heap.alloc_list(vec![]);
    let one = heap.list_append(empty, Value::Int(42));
    assert_eq!(heap.get_list(empty), &[] as &[Value]);
    assert_eq!(heap.get_list(one), &[Value::Int(42)]);
}

#[test]
fn list_set_does_not_mutate_the_input() {
    let mut heap = Heap::new();
    let original = heap.alloc_list(vec![Value::Int(1), Value::Int(2), Value::Int(3)]);

    let updated = heap.list_set(original, 0, Value::Int(99));

    // A new, distinct list is returned with the element replaced…
    assert_ne!(original, updated);
    assert_eq!(
        heap.get_list(updated),
        &[Value::Int(99), Value::Int(2), Value::Int(3)]
    );
    // …and the original list is untouched (value semantics).
    assert_eq!(
        heap.get_list(original),
        &[Value::Int(1), Value::Int(2), Value::Int(3)]
    );
}

/// A class instance is an ordinary entry table plus a tag: the entries are
/// indistinguishable from a record's, and the tag is what dispatch and
/// `type()` read. See [`MapObj`].
#[test]
fn a_class_instance_is_a_record_with_a_tag() {
    let mut heap = Heap::new();
    let tag = heap.alloc_string("Rect".to_string());
    let mut entries = RecordMap::default();
    entries.insert("x".to_string(), Value::Int(1));
    let instance = heap.alloc_class_instance(entries.clone(), tag);
    let plain = heap.alloc_map(entries);

    assert_eq!(heap.get_map(instance), heap.get_map(plain));
    assert_eq!(heap.map_class_name(instance), Some("Rect"));
    assert_eq!(heap.map_class_name(plain), None);
}

/// A copy-on-write field update keeps the instance an instance: `r.x = 5`
/// on a `Rect` must not silently demote it to a plain record.
#[test]
fn map_set_and_remove_carry_the_class_tag() {
    let mut heap = Heap::new();
    let tag = heap.alloc_string("Rect".to_string());
    let mut entries = RecordMap::default();
    entries.insert("x".to_string(), Value::Int(1));
    entries.insert("y".to_string(), Value::Int(2));
    let r = heap.alloc_class_instance(entries, tag);

    let moved = heap.map_set(r, "x".to_string(), Value::Int(5));
    assert_ne!(moved, r, "value semantics: a new map");
    assert_eq!(heap.map_class_name(moved), Some("Rect"));
    assert_eq!(heap.get_map(moved).get("x"), Some(&Value::Int(5)));

    let shrunk = heap.map_remove(r, "y");
    assert_eq!(heap.map_class_name(shrunk), Some("Rect"));

    // The in-place forms keep the id, so they keep the tag by construction.
    let same = heap.map_set_in_place(r, "x".to_string(), Value::Int(9));
    assert_eq!(same, r);
    assert_eq!(heap.map_class_name(r), Some("Rect"));
}

/// The tag names a heap string, so the collector has to trace it — an
/// instance that survives a sweep must not be left pointing at a reclaimed
/// (and possibly reused) string slot.
#[test]
fn the_class_tag_survives_a_collection() {
    let mut heap = Heap::new();
    let tag = heap.alloc_string("Rect".to_string());
    let mut entries = RecordMap::default();
    entries.insert("x".to_string(), Value::Int(1));
    let r = heap.alloc_class_instance(entries, tag);
    // Garbage the collector should reclaim, so the sweep really runs.
    heap.alloc_string("unreferenced".to_string());

    heap.mark_value(Value::Map(r));
    heap.sweep();

    assert_eq!(heap.map_class_name(r), Some("Rect"));
}

#[test]
fn map_set_does_not_mutate_the_input() {
    let mut heap = Heap::new();
    let mut entries = RecordMap::default();
    entries.insert("a".to_string(), Value::Int(1));
    entries.insert("b".to_string(), Value::Int(2));
    let original = heap.alloc_map(entries);

    let updated = heap.map_set(original, "a".to_string(), Value::Int(99));

    // A new, distinct map is returned with the key updated…
    assert_ne!(original, updated);
    assert_eq!(heap.get_map(updated).get("a"), Some(&Value::Int(99)));
    assert_eq!(heap.get_map(updated).get("b"), Some(&Value::Int(2)));
    // …and the original map is untouched (value semantics).
    assert_eq!(heap.get_map(original).get("a"), Some(&Value::Int(1)));
    assert_eq!(heap.get_map(original).get("b"), Some(&Value::Int(2)));
}

#[test]
fn map_set_can_add_a_new_key() {
    let mut heap = Heap::new();
    let mut entries = RecordMap::default();
    entries.insert("a".to_string(), Value::Int(1));
    let original = heap.alloc_map(entries);

    let updated = heap.map_set(original, "b".to_string(), Value::Int(2));

    assert_eq!(heap.get_map(updated).get("b"), Some(&Value::Int(2)));
    // Original is unchanged: the new key is not present.
    assert_eq!(heap.get_map(original).get("b"), None);
}

#[test]
fn f64_array_set_does_not_mutate_the_input() {
    let mut heap = Heap::new();
    let original = heap.alloc_f64_array(vec![1.0, 2.0, 3.0]);

    let updated = heap.f64_array_set(original, 1, 9.5);

    // A new, distinct array is returned with the element replaced…
    assert_ne!(original, updated);
    assert_eq!(heap.get_f64_array(updated), &[1.0, 9.5, 3.0]);
    // …and the original array is untouched (value semantics).
    assert_eq!(heap.get_f64_array(original), &[1.0, 2.0, 3.0]);
}

#[test]
fn list_drop_last_does_not_mutate_the_input() {
    let mut heap = Heap::new();
    let original = heap.alloc_list(vec![Value::Int(1), Value::Int(2), Value::Int(3)]);

    let shorter = heap.list_drop_last(original);

    // A new, distinct list is returned without the last element…
    assert_ne!(original, shorter);
    assert_eq!(heap.get_list(shorter), &[Value::Int(1), Value::Int(2)]);
    // …and the original list is untouched (value semantics).
    assert_eq!(
        heap.get_list(original),
        &[Value::Int(1), Value::Int(2), Value::Int(3)]
    );
}

#[test]
fn list_drop_last_on_empty_list() {
    let mut heap = Heap::new();
    let empty = heap.alloc_list(vec![]);
    let still_empty = heap.list_drop_last(empty);
    assert_eq!(heap.get_list(still_empty), &[] as &[Value]);
}

#[test]
fn f64_array_swap_does_not_mutate_the_input() {
    let mut heap = Heap::new();
    let original = heap.alloc_f64_array(vec![1.0, 2.0, 3.0]);

    let swapped = heap.f64_array_swap(original, 0, 2);

    // A new, distinct array is returned with the two elements swapped…
    assert_ne!(original, swapped);
    assert_eq!(heap.get_f64_array(swapped), &[3.0, 2.0, 1.0]);
    // …and the original array is untouched (value semantics).
    assert_eq!(heap.get_f64_array(original), &[1.0, 2.0, 3.0]);
}

#[test]
fn map_remove_does_not_mutate_the_input() {
    let mut heap = Heap::new();
    let mut entries = RecordMap::default();
    entries.insert("a".to_string(), Value::Int(1));
    entries.insert("b".to_string(), Value::Int(2));
    let original = heap.alloc_map(entries);

    let removed = heap.map_remove(original, "a");

    // A new, distinct map is returned without the key…
    assert_ne!(original, removed);
    assert_eq!(heap.get_map(removed).get("a"), None);
    assert_eq!(heap.get_map(removed).get("b"), Some(&Value::Int(2)));
    // …and the original map is untouched (value semantics).
    assert_eq!(heap.get_map(original).get("a"), Some(&Value::Int(1)));
    assert_eq!(heap.get_map(original).get("b"), Some(&Value::Int(2)));
}

#[test]
fn a_cell_write_is_visible_through_every_copy_of_its_id() {
    // The one mutable object in the heap: a second holder of the id — which
    // is what a closure capture is — observes the write.
    let mut heap = Heap::new();
    let cell = heap.alloc_cell(Value::Int(1));
    let captured = cell;

    heap.cell_write(cell, Value::Int(2));

    assert_eq!(heap.cell_read(captured), Value::Int(2));
}

#[test]
fn gc_traces_through_a_cell_into_its_contents() {
    // A `var` holding a list is the list's only root. Marking the cell has
    // to reach the payload, or the list is swept out from under it.
    let mut heap = Heap::new();
    let list = heap.alloc_list(vec![Value::Int(7)]);
    let cell = heap.alloc_cell(Value::List(list));

    heap.mark_value(Value::Cell(cell));
    heap.sweep();

    assert_eq!(heap.get_list(list), &[Value::Int(7)]);
}

#[test]
fn an_unreachable_cell_is_reclaimed_with_its_contents() {
    let mut heap = Heap::new();
    let list = heap.alloc_list(vec![Value::Int(7)]);
    let cell = heap.alloc_cell(Value::List(list));

    // Nothing marked: both the cell and the list it holds are garbage.
    heap.sweep();

    assert!(!heap.cells.is_live(cell.raw()));
    assert!(!heap.lists.is_live(list.raw()));
}

#[test]
fn a_fork_writes_its_own_copy_of_a_cell() {
    // Speculative execution must not be able to reach back and mutate the
    // parent's `var`s — `Heap::fork` deep-copies the cell slab, so it can't.
    let mut parent = Heap::new();
    let cell = parent.alloc_cell(Value::Int(1));

    let mut child = parent.fork();
    child.cell_write(cell, Value::Int(99));

    assert_eq!(child.cell_read(cell), Value::Int(99));
    assert_eq!(parent.cell_read(cell), Value::Int(1));
}

#[test]
fn a_cell_lends_its_container_only_while_it_is_the_only_holder() {
    let mut heap = Heap::new();
    let list = heap.alloc_list(vec![Value::Int(1), Value::Int(2)]);
    let cell = heap.alloc_cell(Value::List(list));
    assert!(!heap.cell_owns_contents(cell), "whoever made the list may hold it");

    // Not the only holder: a take is a copy, and the put makes it the cell's.
    let Value::List(taken) = heap.cell_take(cell) else {
        panic!("a list cell takes a list")
    };
    assert_ne!(taken, list);
    assert_eq!(heap.cell_mutations(cell), 0);
    heap.list_set_in_place(taken, 0, Value::Int(9));
    heap.cell_put(cell, Value::List(taken), true);
    assert_eq!(heap.get_list(list), &[Value::Int(1), Value::Int(2)]);

    // The only holder: a take is the container itself, and says so.
    assert_eq!(heap.cell_take(cell), Value::List(taken));
    assert_eq!(heap.cell_mutations(cell), 1);

    // A look does not disturb that; a read to keep, or a write, ends it.
    assert_eq!(heap.cell_read(cell), Value::List(taken));
    assert!(heap.cell_owns_contents(cell));
    assert_eq!(heap.cell_read_shared(cell), Value::List(taken));
    assert!(!heap.cell_owns_contents(cell));
    assert_ne!(heap.cell_take(cell), Value::List(taken));
    heap.cell_put(cell, Value::List(taken), true);
    heap.cell_write(cell, Value::List(taken));
    assert!(!heap.cell_owns_contents(cell));
}

#[test]
fn a_watched_cell_is_fingerprinted_once_before_it_is_edited() {
    let mut heap = Heap::new();
    let list = heap.alloc_list(vec![Value::Int(1)]);
    let cell = heap.alloc_cell(Value::Nil);
    heap.cell_put(cell, Value::List(list), true);
    assert!(!heap.cell_wants_fingerprint(cell), "nobody asked");
    heap.cell_watch(cell);
    assert!(heap.cell_wants_fingerprint(cell));
    heap.cell_note_fingerprint(cell, Some(7));
    assert!(!heap.cell_wants_fingerprint(cell), "one answer per watch");
    assert_eq!(
        heap.cell_fingerprint_before(cell),
        Some((Value::List(list), Some(7)))
    );
    // A container the cell does not own is copied, not edited: nothing
    // to fingerprint.
    heap.cell_watch(cell);
    heap.cell_read_shared(cell);
    assert!(!heap.cell_wants_fingerprint(cell));
    assert_eq!(heap.cell_fingerprint_before(cell), None);
}

#[test]
fn fork_yields_an_isolated_heap_sharing_pre_fork_objects() {
    let mut parent = Heap::new();
    let shared = parent.alloc_list(vec![Value::Int(1), Value::Int(2)]);

    let mut child = parent.fork();

    // A pre-fork object is visible and equal in both heaps.
    assert_eq!(
        child.get_list(shared),
        &[Value::Int(1), Value::Int(2)],
        "fork should preserve pre-fork objects under their original ids"
    );

    // An immutable "mutation" in the child allocates a new id; the parent's
    // pre-fork object is untouched.
    let grown = child.list_append(shared, Value::Int(3));
    assert_eq!(
        child.get_list(grown),
        &[Value::Int(1), Value::Int(2), Value::Int(3)]
    );
    assert_eq!(
        parent.get_list(shared),
        &[Value::Int(1), Value::Int(2)],
        "child mutation leaked into the parent heap"
    );

    // Fresh allocations on each side are independent and land in their own
    // heap only: the parent never sees the child's new object.
    let child_only = child.alloc_list(vec![Value::Int(9)]);
    let parent_only = parent.alloc_list(vec![Value::Int(8)]);
    assert_eq!(child.get_list(child_only), &[Value::Int(9)]);
    assert_eq!(parent.get_list(parent_only), &[Value::Int(8)]);
}

#[test]
fn map_remove_absent_key_is_a_noop_copy() {
    let mut heap = Heap::new();
    let mut entries = RecordMap::default();
    entries.insert("a".to_string(), Value::Int(1));
    let original = heap.alloc_map(entries);

    let removed = heap.map_remove(original, "missing");

    assert_eq!(heap.get_map(removed).get("a"), Some(&Value::Int(1)));
    assert_eq!(heap.get_map(removed).len(), 1);
}

// The dup-stats assertions below only hold when collection is on by
// default (debug builds, which `cargo test` is, or the `dup-stats` feature).
#[test]
fn dup_stats_count_cow_operations() {
    if !crate::stats::DUP_STATS_ENABLED {
        return;
    }
    use crate::stats::DupKind;
    let mut heap = Heap::new();
    let list = heap.alloc_list(vec![Value::Int(1), Value::Int(2), Value::Int(3)]);

    let _ = heap.list_append(list, Value::Int(4));
    let _ = heap.list_set(list, 0, Value::Int(9));

    let stats = heap.dup_stats();
    assert_eq!(stats.get(DupKind::List).count, 2);
    // Each clone copied the 3-element backing store.
    assert_eq!(stats.get(DupKind::List).bytes, 2 * value_slice_bytes(3),);
    assert_eq!(stats.total_count(), 2);
}

/// The counters are a runtime switch: off, nothing is recorded; on, they
/// count — whatever the build profile.
#[test]
fn stats_follow_the_runtime_switch() {
    let mut heap = Heap::new();
    heap.set_stats_enabled(false);
    let list = heap.alloc_list(vec![Value::Int(1)]);
    let list = heap.list_append(list, Value::Int(2));
    assert_eq!(heap.alloc_stats().total(), 0);
    assert!(heap.dup_stats().is_empty());
    assert!(heap.dup_stats().to_string().contains("disabled"));

    heap.set_stats_enabled(true);
    heap.list_append(list, Value::Int(3));
    assert_eq!(heap.alloc_stats().get(AllocKind::List), 1);
    assert_eq!(heap.dup_stats().get(DupKind::List).count, 1);
    // A fork inherits the switch, and resetting keeps it.
    let mut child = heap.fork();
    assert!(child.dup_stats().enabled() && child.alloc_stats().enabled());
    child.dup_stats_mut().reset();
    assert!(child.dup_stats().enabled());
}

#[test]
fn alloc_stats_count_new_objects_per_kind() {
    if !crate::stats::DUP_STATS_ENABLED {
        return;
    }
    use crate::stats::AllocKind;
    let mut heap = Heap::new();

    let list = heap.alloc_list(vec![Value::Int(1)]);
    let _ = heap.alloc_list(vec![Value::Int(2)]);
    let _ = heap.alloc_f64_array(vec![0.0; 3]);
    // A copy-on-write also allocates a fresh list.
    let _ = heap.list_append(list, Value::Int(9));

    let allocs = heap.alloc_stats();
    assert_eq!(allocs.get(AllocKind::List), 3); // two literals + the append's result
    assert_eq!(allocs.get(AllocKind::F64Array), 1);
    assert_eq!(allocs.get(AllocKind::Map), 0);
    assert_eq!(allocs.total(), 4);
}

/// A string past [`INTERN_MAX_LEN`] is allocated without touching the
/// intern table: equal content gets two ids, still compares equal, and is
/// reclaimed like any other string.
#[test]
fn long_strings_are_not_interned() {
    let mut heap = Heap::new();
    let long = "x".repeat(INTERN_MAX_LEN + 1);
    let a = heap.alloc_string(long.clone());
    let b = heap.intern_str(&long);
    assert_ne!(a, b);
    assert!(heap.intern_table.is_empty());
    assert!(crate::value::values_equal(
        &Value::String(a),
        &Value::String(b),
        &heap
    ));
    // At the limit a string is still interned.
    let edge = "y".repeat(INTERN_MAX_LEN);
    assert_eq!(heap.alloc_string(edge.clone()), heap.intern_str(&edge));
    heap.mark_value(Value::String(a));
    heap.sweep();
    assert_eq!(heap.try_get_string(a), Some(long.as_str()));
    assert_eq!(heap.try_get_string(b), None);
}

/// Code-point → byte translation against `char_indices`, for every index
/// in an order that makes the cursor walk forward, backward and far, and
/// with lookups on another string in between.
#[test]
fn char_offsets_match_a_char_walk_in_any_order() {
    let mut heap = Heap::new();
    let samples = [
        "",
        "plain ascii",
        "é",
        "Óscar ✓ 😀 end",
        "😀😀😀",
        "aé✓😀".repeat(40).as_str().to_owned().leak(),
    ];
    let other = heap.intern_str("ünrelated ✓ string");
    for text in samples {
        let id = heap.intern_str(text);
        let offsets: Vec<usize> = text
            .char_indices()
            .map(|(b, _)| b)
            .chain([text.len()])
            .collect();
        let n = offsets.len() - 1;
        assert_eq!(heap.string_char_len(id), n);
        assert_eq!(heap.string_is_ascii(id), text.is_ascii());
        // A stride coprime to the count visits every index, out of order.
        let stride = [7usize, 1, (n.max(1) - 1) | 1, 13];
        for step in stride {
            let mut k = 0;
            for round in 0..=n {
                k = (k + step) % (n + 1);
                assert_eq!(heap.string_char_to_byte(id, k), offsets[k], "{text:?}[{k}]");
                assert_eq!(heap.string_byte_to_char(id, offsets[k]), k);
                if round % 5 == 0 {
                    // Moves the cursor to a different string.
                    heap.string_char_to_byte(other, round % 18);
                }
            }
        }
        assert_eq!(heap.string_char_to_byte(id, n + 9), text.len());
        for (k, ch) in text.chars().enumerate() {
            let got = heap.string_char_at(id, k).map(|c| heap.get_string(c).to_string());
            assert_eq!(got, Some(ch.to_string()));
        }
        assert_eq!(heap.string_char_at(id, n), None);
        let (a, b) = heap.string_char_range(id, n / 3, n - n / 4);
        assert_eq!(&text[a..b], text.chars().skip(n / 3).take(n - n / 4 - n / 3).collect::<String>());
    }
}

#[test]
fn interned_string_reuse_is_not_a_new_allocation() {
    if !crate::stats::DUP_STATS_ENABLED {
        return;
    }
    use crate::stats::AllocKind;
    let mut heap = Heap::new();
    let _ = heap.alloc_string("hello".to_string());
    let _ = heap.alloc_string("hello".to_string()); // interned — reuses the slot

    assert_eq!(heap.alloc_stats().get(AllocKind::String), 1);
}

#[test]
fn fork_records_one_duplication_on_the_child() {
    if !crate::stats::DUP_STATS_ENABLED {
        return;
    }
    use crate::stats::DupKind;
    let mut parent = Heap::new();
    // Give the parent some COW history; the fork must not inherit it.
    let list = parent.alloc_list(vec![Value::Int(1), Value::Int(2)]);
    let _ = parent.list_append(list, Value::Int(3));
    assert_eq!(parent.dup_stats().get(DupKind::List).count, 1);

    let child = parent.fork();

    // The child starts fresh and records exactly the fork that birthed it.
    assert_eq!(child.dup_stats().get(DupKind::List).count, 0);
    assert_eq!(child.dup_stats().get(DupKind::Fork).count, 1);
    assert_eq!(child.dup_stats().total_count(), 1);
    // The parent's own counters are untouched by the fork.
    assert_eq!(parent.dup_stats().get(DupKind::Fork).count, 0);
    assert_eq!(parent.dup_stats().get(DupKind::List).count, 1);
}

/// An immutable value (what a static-value slot holds) is copied by
/// every one of the seven in-place operations, at any depth, and is
/// still collected like any other object once nothing holds it.
#[test]
fn immutable_values_are_copied_by_every_in_place_operation_and_still_collected() {
    let mut heap = Heap::new();
    let inner = heap.alloc_list(vec![Value::Int(1), Value::Int(2)]);
    let nums = heap.alloc_f64_array(vec![1.0, 2.0]);
    let mut entries = record_map_with_capacity(2);
    entries.insert("inner", Value::List(inner));
    entries.insert("nums", Value::F64Array(nums));
    let rec = heap.alloc_map(entries);
    let root = heap.alloc_list(vec![Value::Map(rec), Value::Int(7)]);
    let loose = heap.alloc_list(vec![Value::Int(0)]);

    assert_eq!(heap.mark_immutable(Value::List(root)), Ok(4));
    assert_eq!(heap.mark_immutable(Value::List(root)), Ok(0), "already marked");
    for v in [Value::List(root), Value::Map(rec), Value::List(inner), Value::F64Array(nums)] {
        assert!(heap.is_immutable(v) && !heap.is_frozen(v));
    }
    assert!(!heap.is_immutable(Value::List(loose)));

    assert_ne!(heap.list_append_in_place(root, Value::Int(8)), root);
    assert_ne!(heap.list_set_in_place(inner, 0, Value::Int(9)), inner);
    assert_ne!(heap.list_drop_last_in_place(inner), inner);
    assert_ne!(heap.f64_array_set_in_place(nums, 0, 5.0), nums);
    assert_ne!(heap.f64_array_swap_in_place(nums, 0, 1), nums);
    assert_ne!(heap.map_set_in_place(rec, "inner", Value::Nil), rec);
    assert_ne!(heap.map_remove_in_place(rec, "nums"), rec);
    assert_eq!(heap.get_list(root).len(), 2);
    assert_eq!(heap.get_list(inner), &[Value::Int(1), Value::Int(2)]);
    assert_eq!(heap.get_f64_array(nums), &[1.0, 2.0]);
    assert_eq!(heap.get_map(rec).len(), 2);
    // An object that is not marked is still edited in place, and a copy
    // of a marked one is an ordinary object again.
    assert_eq!(heap.list_append_in_place(loose, Value::Int(1)), loose);
    let copy = heap.list_append(inner, Value::Int(3));
    assert!(!heap.is_immutable(Value::List(copy)));
    assert_eq!(heap.list_append_in_place(copy, Value::Int(4)), copy);

    // Rooted, it survives; released, it goes, and the slot it leaves is
    // an ordinary one.
    heap.mark_value(Value::List(root));
    heap.sweep();
    assert!(heap.is_live(Value::List(inner)) && heap.is_immutable(Value::List(inner)));
    heap.sweep();
    assert!(!heap.is_live(Value::List(root)) && !heap.is_live(Value::Map(rec)));
    let reused = heap.alloc_list(vec![]);
    assert!(!heap.is_immutable(Value::List(reused)));
    assert_eq!(heap.list_append_in_place(reused, Value::Int(1)), reused);
}

/// A value that holds a cell, a function or a handle
/// is not marked at all, not even the part that was walked first.
#[test]
fn marking_immutable_is_all_or_nothing() {
    let mut heap = Heap::new();
    let cell = heap.alloc_cell(Value::Int(1));
    for (bad, what) in [
        (Value::Cell(cell), "a `var` cell"),
        (Value::Handle(crate::handle::HandleVal { class: crate::handle::HandleClassId(0), slot: 1, serial: 0 }), "a host handle"),
    ] {
        let good = heap.alloc_list(vec![Value::Int(1)]);
        let holder = heap.alloc_list(vec![bad]);
        let root = heap.alloc_list(vec![Value::List(holder), Value::List(good)]);
        assert_eq!(heap.mark_immutable(Value::List(root)), Err(what));
        for l in [root, holder, good] {
            assert!(!heap.is_immutable(Value::List(l)));
            assert_eq!(heap.list_append_in_place(l, Value::Nil), l);
        }
        // The walk borrowed the mark bit and gave it back: a sweep with
        // nothing marked frees all three.
        heap.sweep();
        assert!(!heap.is_live(Value::List(root)) && !heap.is_live(Value::List(good)));
    }
    assert_eq!(heap.mark_immutable(Value::Int(3)), Ok(0));
    assert_eq!(heap.mark_immutable(Value::Cell(cell)), Err("a `var` cell"));
}

/// A fork carries the bit, as it carries the frozen one.
#[test]
fn a_fork_carries_the_immutable_bit() {
    let mut parent = Heap::new();
    let list = parent.alloc_list(vec![Value::Int(1)]);
    parent.mark_immutable(Value::List(list)).unwrap();
    let mut child = parent.fork();
    assert!(child.is_immutable(Value::List(list)));
    assert_ne!(child.list_append_in_place(list, Value::Int(2)), list);
}

/// Frozen objects survive collections that mark nothing, are not traced,
/// and are never mutated in place (the in-place ops copy instead).
#[test]
fn frozen_values_survive_sweeps_and_are_never_mutated() {
    let mut heap = Heap::new();
    let name = heap.alloc_string("tower".to_string());
    let inner = heap.alloc_list(vec![Value::Int(1), Value::String(name)]);
    let mut entries = RecordMap::default();
    entries.insert("parts".to_string(), Value::List(inner));
    let root = heap.alloc_map(entries);
    let garbage = heap.alloc_list(vec![Value::Int(9)]);

    assert_eq!(heap.freeze(Value::Map(root)), Ok(3));
    assert!(heap.is_frozen(Value::Map(root)));
    assert!(heap.is_frozen(Value::List(inner)));
    assert!(!heap.is_frozen(Value::List(garbage)));
    assert_eq!(heap.freeze(Value::Map(root)), Ok(0), "already frozen");

    heap.sweep(); // nothing was marked: only the unfrozen list goes
    assert!(heap.maps.is_live(root.raw()));
    assert!(heap.lists.is_live(inner.raw()));
    assert!(heap.strings.is_live(name.raw()));
    assert!(!heap.lists.is_live(garbage.raw()));

    let grown = heap.list_append_in_place(inner, Value::Int(2));
    assert_ne!(grown, inner, "a frozen list is copied, not grown in place");
    assert_eq!(heap.lists.get(inner.raw()).len(), 2);
    let set = heap.map_set_in_place(root, "h".to_string(), Value::Int(3));
    assert_ne!(set, root);
    assert!(!heap.maps.get(root.raw()).entries.contains_key("h"));
}

/// A vec3 inside frozen data is frozen with it: the marker never traces
/// a permanent map, so an unfrozen vec3 in it would be swept.
#[test]
fn frozen_values_freeze_their_vec3s() {
    let mut heap = Heap::new();
    let v = heap.alloc_vec3([1.0, 2.0, 3.0]);
    let mut entries = RecordMap::default();
    entries.insert("pos".to_string(), Value::Vec3(v));
    let root = heap.alloc_map(entries);
    assert_eq!(heap.freeze(Value::Map(root)), Ok(2));
    assert!(heap.is_frozen(Value::Vec3(v)));
    heap.sweep();
    assert!(heap.vec3s.is_live(v.raw()));
    assert_eq!(heap.get_vec3(v), [1.0, 2.0, 3.0]);
}

/// Every payload-free enum variant carries the heap's one shared empty
/// payload list, so freezing data that holds such a variant makes that
/// list permanent. That is safe (nothing grows it in place, and `sweep`
/// marking it is a no-op on a permanent slot), and the variant survives
/// collections with the record that holds it.
#[test]
fn frozen_values_freeze_the_shared_empty_enum_payload() {
    let mut heap = Heap::new();
    let tag = heap.intern_str("Kind.park");
    let data = heap.alloc_payload(&[]);
    let variant = heap.enum_variant(tag, data);
    let mut entries = RecordMap::default();
    entries.insert("kind".to_string(), variant);
    let root = heap.alloc_map(entries);
    // The record, the payload and the tag.
    assert_eq!(heap.freeze(Value::Map(root)), Ok(3));
    assert!(heap.is_frozen(variant));
    heap.sweep();
    heap.sweep();
    assert!(heap.is_live(variant));
    // A variant made afterwards shares the (now permanent) payload.
    assert_eq!(heap.alloc_payload(&[]), data);
    assert_eq!(heap.get_list(data), &[] as &[Value]);
}

/// Freezing a value that holds a `var` cell fails and freezes nothing.
#[test]
fn freezing_a_cell_fails_and_freezes_nothing() {
    let mut heap = Heap::new();
    let cell = heap.alloc_cell(Value::Int(1));
    let list = heap.alloc_list(vec![Value::Int(1)]);
    let root = heap.alloc_list(vec![Value::List(list), Value::Cell(cell)]);
    assert!(heap.freeze(Value::List(root)).is_err());
    assert!(!heap.is_frozen(Value::List(root)));
    assert!(!heap.is_frozen(Value::List(list)));
    heap.sweep(); // the visited flags were cleared: everything is garbage
    assert!(!heap.lists.is_live(root.raw()));
}

/// A program that allocates garbage at a steady rate reaches a steady
/// heap: the slot count and the collection budget stop growing. (The
/// budget once charged the full trace cost for free slots too, so the
/// garbage it let pile up raised the next budget, without bound.)
#[test]
fn steady_garbage_keeps_a_steady_heap() {
    let mut heap = Heap::new();
    let keep = heap.alloc_list((0..1000).map(Value::Int).collect());
    let mut slots_at = Vec::new();
    for round in 0..400 {
        for i in 0..2000 {
            let mut e = RecordMap::default();
            e.insert("a".to_string(), Value::Int(i));
            heap.alloc_map(e);
        }
        if heap.should_collect() {
            heap.mark_value(Value::List(keep));
            heap.sweep();
        }
        if round % 100 == 99 {
            slots_at.push(heap.maps.slot_count());
        }
    }
    assert!(heap.collections() > 10);
    assert_eq!(slots_at[1], slots_at[3], "slot count keeps growing: {slots_at:?}");
}

/// A fork clones the slots, frozen bits included: the child's collector
/// skips the same objects and its in-place operations copy the same
/// ones. `inherit_generations` (the restore path) leaves the bits alone.
#[test]
fn a_fork_carries_the_frozen_bit() {
    let mut parent = Heap::new();
    let inner = parent.alloc_list(vec![Value::Int(1)]);
    let root = parent.alloc_list(vec![Value::List(inner)]);
    let loose = parent.alloc_list(vec![Value::Int(7)]);
    parent.freeze(Value::List(root)).unwrap();

    let mut child = parent.fork();
    assert!(child.is_frozen(Value::List(root)));
    assert!(child.is_frozen(Value::List(inner)));
    assert!(!child.is_frozen(Value::List(loose)));
    assert_eq!(child.frozen_counts(), parent.frozen_counts());
    assert_eq!(child.frozen_counts().lists, 2);

    child.sweep(); // nothing marked: the frozen pair stays, the rest goes
    assert!(child.lists.is_live(root.raw()));
    assert!(child.lists.is_live(inner.raw()));
    assert!(!child.lists.is_live(loose.raw()));
    let grown = child.list_append_in_place(root, Value::Int(2));
    assert_ne!(grown, root);
    assert_eq!(child.get_list(root).len(), 1);

    // Freezing in the child does not reach back into the parent.
    child.freeze(Value::List(grown)).unwrap();
    assert_eq!(parent.frozen_counts().lists, 2);
    assert!(parent.lists.is_live(loose.raw()));

    // Restoring the fork over the parent's timeline keeps its frozen set.
    let before = child.frozen_counts();
    child.inherit_generations(&parent);
    assert_eq!(child.frozen_counts(), before);
    assert!(child.is_frozen(Value::List(root)));
}

/// The marker stops at a frozen object: a collection with a frozen table
/// rooted marks nothing inside it, and the budget set by the sweep does
/// not count it. (This is the point of freezing: the pause no longer
/// scales with the table.)
#[test]
fn a_collection_neither_traces_nor_budgets_frozen_data() {
    fn table(heap: &mut Heap, n: i64) -> ListId {
        let rows = (0..n)
            .map(|i| {
                let mut e = RecordMap::default();
                e.insert("id".to_string(), Value::Int(i));
                Value::Map(heap.alloc_map(e))
            })
            .collect();
        heap.alloc_list(rows)
    }
    let mut plain = Heap::new();
    let t = table(&mut plain, 5000);
    plain.mark_value(Value::List(t));
    plain.sweep();
    let plain_budget = plain.gc_budget;

    let mut frozen = Heap::new();
    let t = table(&mut frozen, 5000);
    assert_eq!(frozen.freeze(Value::List(t)), Ok(5001));
    frozen.mark_value(Value::List(t));
    assert!(
        frozen.lists.slots.iter().all(|s| !s.gc_mark) && frozen.maps.slots.iter().all(|s| !s.gc_mark),
        "marking a frozen root must not touch any slot"
    );
    frozen.sweep();
    assert_eq!(frozen.frozen_counts().maps, 5000);
    assert!(
        frozen.gc_budget < plain_budget,
        "frozen data must not raise the collection budget: {} vs {plain_budget}",
        frozen.gc_budget
    );
}

/// The sweep skips permanent slots through the slab's bit index instead
/// of reading them. With frozen and unfrozen objects interleaved across
/// several 64-slot words (all-frozen, mixed, none, and a short last
/// word), it must still free exactly the unmarked unfrozen ones, keep
/// the marked ones, clear their marks, and rebuild the free list in
/// index order without a permanent slot on it.
#[test]
fn the_sweep_skips_frozen_slots_and_still_frees_the_rest() {
    let mut heap = Heap::new();
    let ids: Vec<ListId> = (0..200).map(|i| heap.alloc_list(vec![Value::Int(i)])).collect();
    // 0..64 all frozen; 64..128 every third; 128..192 none; 192..200 two.
    let is_frozen = |i: usize| i < 64 || (i < 128 && i.is_multiple_of(3)) || i == 193 || i == 199;
    let is_kept = |i: usize| i.is_multiple_of(5);
    for (i, id) in ids.iter().enumerate() {
        if is_frozen(i) {
            assert_eq!(heap.freeze(Value::List(*id)), Ok(1));
        }
    }
    let frozen_total = (0..200).filter(|&i| is_frozen(i)).count();
    assert_eq!(heap.frozen_counts().lists, frozen_total);
    assert_eq!(heap.lists.permanent_bits[0], u64::MAX);

    for round in 0..3 {
        for (i, id) in ids.iter().enumerate() {
            if is_kept(i) {
                heap.mark_value(Value::List(*id));
            }
        }
        heap.sweep();
        let mut expect_free = Vec::new();
        for (i, id) in ids.iter().enumerate() {
            let live = is_frozen(i) || is_kept(i);
            assert_eq!(heap.lists.is_live(id.raw()), live, "round {round}, slot {i}");
            assert!(!heap.lists.slots[i].gc_mark, "round {round}: mark left on slot {i}");
            assert_eq!(heap.lists.slots[i].permanent, is_frozen(i));
            if live {
                assert_eq!(heap.get_list(*id), &[Value::Int(i as i64)]);
            } else {
                expect_free.push(i as u32);
            }
        }
        assert_eq!(heap.lists.free, expect_free, "round {round}");
        assert_eq!(heap.frozen_counts().lists, frozen_total);
    }

    // New allocations reuse the freed slots and never a permanent one.
    let free_before = heap.lists.free.len();
    for _ in 0..free_before {
        let id = heap.alloc_list(vec![]);
        assert!(!is_frozen(id.index() as usize) && !is_kept(id.index() as usize));
        assert!(!heap.is_frozen(Value::List(id)));
    }
    assert_eq!(heap.lists.slot_count(), 200);

    // A fork carries the index with the bits it summarizes.
    let mut child = heap.fork();
    assert_eq!(child.lists.permanent_bits, heap.lists.permanent_bits);
    child.sweep();
    assert_eq!(child.lists.live_count(), frozen_total);
}

/// What a collection costs does not depend on how much frozen data the
/// heap holds: the budget walk charges nothing for it, and freezing the
/// last unfrozen object in a slab leaves that slab's walk empty.
#[test]
fn frozen_data_adds_nothing_to_the_collection_cost() {
    let mut heap = Heap::new();
    let rows: Vec<Value> = (0..1000)
        .map(|i| {
            let name = heap.alloc_string(format!("row {i}"));
            let mut e = RecordMap::default();
            e.insert("name".to_string(), Value::String(name));
            Value::Map(heap.alloc_map(e))
        })
        .collect();
    let table = heap.alloc_list(rows);
    assert!(heap.collection_cost() > 1000 * SLOT_TRACE_COST);
    assert_eq!(heap.freeze(Value::List(table)), Ok(2001));
    assert_eq!(heap.collection_cost(), 0);
    let mut visited = 0;
    heap.maps.for_each_unfrozen(|_| visited += 1);
    heap.strings.for_each_unfrozen(|_| visited += 1);
    assert_eq!(visited, 0, "the walk must not load a permanent slot");

    // One unfrozen object beside it is all the next collection pays for.
    let loose = heap.alloc_list(vec![]);
    assert_eq!(heap.collection_cost(), SLOT_TRACE_COST + SLOT_WALK_COST);
    heap.mark_value(Value::List(loose));
    heap.mark_value(Value::List(table));
    heap.sweep();
    assert!(heap.lists.is_live(loose.raw()) && heap.lists.is_live(table.raw()));
    assert_eq!(heap.frozen_counts().total(), 2001);
}

/// Freezing takes the frozen objects' share out of the budget the last
/// sweep set. Otherwise a table built, collected and then frozen leaves
/// the collector waiting for a table's worth of garbage before it runs
/// again: the long pause freezing was meant to remove, once more, and
/// slabs grown to hold that garbage.
#[test]
fn freezing_lowers_the_budget_the_frozen_data_had_raised() {
    let mut heap = Heap::new();
    let rows: Vec<Value> = (0..50_000)
        .map(|i| Value::List(heap.alloc_list(vec![Value::Int(i), Value::Int(i + 1)])))
        .collect();
    let table = heap.alloc_list(rows);
    let loose = heap.alloc_list(vec![Value::Int(0); 1000]);
    heap.mark_value(Value::List(table));
    heap.mark_value(Value::List(loose));
    heap.sweep();
    let rooted_budget = heap.gc_budget;
    assert!(rooted_budget > 4 * GC_MIN_BUDGET_BYTES, "{rooted_budget}");

    heap.freeze(Value::List(table)).unwrap();
    let after_freeze = heap.gc_budget;
    heap.mark_value(Value::List(loose));
    heap.sweep();
    assert_eq!(
        after_freeze, heap.gc_budget,
        "freezing data the last sweep traced leaves the budget the next sweep would set"
    );
    assert_eq!(after_freeze, GC_MIN_BUDGET_BYTES);

    // A failed freeze changes nothing, and neither does a repeated one.
    let cell = heap.alloc_cell(Value::Int(1));
    let bad = heap.alloc_list(vec![Value::List(loose), Value::Cell(cell)]);
    heap.gc_budget = 10 * GC_MIN_BUDGET_BYTES;
    assert!(heap.freeze(Value::List(bad)).is_err());
    assert_eq!(heap.freeze(Value::List(table)), Ok(0));
    assert_eq!(heap.gc_budget, 10 * GC_MIN_BUDGET_BYTES);
}

/// Every payload-free variant shares the heap's one empty payload list.
/// Once some frozen value holds such a variant that list is permanent,
/// but another variant with the same (empty) payload is not thereby
/// frozen: its tag is not.
#[test]
fn a_variant_is_frozen_only_when_its_tag_is_too() {
    let mut heap = Heap::new();
    let park = heap.intern_str("Kind.park");
    let data = heap.alloc_payload(&[]);
    let held = heap.enum_variant(park, data);
    assert!(!heap.is_frozen(held));
    let holder = heap.alloc_list(vec![held]);
    heap.freeze(Value::List(holder)).unwrap();
    assert!(heap.is_frozen(held));

    let lake = heap.intern_str("Kind.lake");
    let payload = heap.alloc_payload(&[]);
    let other = heap.enum_variant(lake, payload);
    assert!(!heap.is_frozen(other), "sharing the empty payload is not being frozen");
    assert_eq!(heap.freeze(other), Ok(1), "only the tag was left to freeze");
    assert!(heap.is_frozen(other));
}

/// Freezing a value that holds a closure fails and freezes nothing, and
/// a value already holding frozen parts freezes only the new ones.
#[test]
fn freezing_is_all_or_nothing_and_incremental() {
    let mut heap = Heap::new();
    let a = heap.alloc_list(vec![Value::Int(1)]);
    assert_eq!(heap.freeze(Value::List(a)), Ok(1));
    let b = heap.alloc_list(vec![Value::List(a), Value::Int(2)]);
    assert_eq!(heap.freeze(Value::List(b)), Ok(1), "only the new outer list");

    let c = heap.alloc_list(vec![Value::List(a)]);
    let bad = heap.alloc_list(vec![
        Value::List(c),
        Value::Closure(ClosureId::from_raw(RawId { index: 0, generation: 0 })),
    ]);
    let err = heap.freeze(Value::List(bad)).unwrap_err();
    assert!(err.contains("a function"), "{err}");
    assert!(!heap.is_frozen(Value::List(bad)));
    assert!(!heap.is_frozen(Value::List(c)));
    assert!(heap.is_frozen(Value::List(a)), "what was frozen before stays frozen");
    assert_eq!(heap.frozen_counts().total(), 2);
}

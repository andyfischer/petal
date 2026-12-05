//! Garbage collection: freezing, the immutable mark, and mark-and-sweep.

use crate::dict::DictEntries;
use crate::value::Value;

use super::slab::Slab;
use super::text::{INTERN_MAX_LEN, StrObj, text_hash};
use super::{
    CellId, CellSlot, DictId, ElementId, EnumTag, F64ArrayId, FrozenCounts, GC_HEAP_GROWTH,
    GC_MIN_BUDGET_BYTES, Heap, ListId, MapId, PAIR_BYTES, RawId, RecordMap, SLOT_TRACE_COST,
    SLOT_WALK_COST, StringId, VEC3_BYTES, map_entries_bytes, value_slice_bytes,
};

impl Heap {
    // -----------------------------------------------------------------------
    // Garbage collection: mark-and-sweep
    // -----------------------------------------------------------------------

    /// Make `root` and everything it references **frozen** (permanent): the
    /// collector never traces or sweeps them again. For big data that lives
    /// as long as the program (a generated world kept in `state`, a rule
    /// table) and would otherwise be re-traced by every collection: a rooted
    /// table of 100,000 records is a pause of several milliseconds each time.
    ///
    /// Sound because heap objects are immutable (the escape-analysed in-place
    /// operations fall back to copying for a frozen object), so a frozen
    /// object can only ever reference other frozen objects. Values that can
    /// change or reach outside the heap (a `var` cell, a closure or an
    /// overload set) cannot be frozen: the whole call fails and nothing is
    /// frozen.
    ///
    /// Freezing is one-way. There is no unfreeze, and a frozen value that
    /// becomes unreachable stays allocated until the heap goes away (its
    /// context is dropped, or replaced by a restored snapshot). A fork carries
    /// the frozen set with it ([`fork`](Self::fork) clones the slots), so a
    /// restored snapshot has exactly the frozen objects it was taken with.
    ///
    /// This is not a general "immutable value" bit: a cache whose entries are
    /// rebuilt and released (static values, `docs/proposals/static-values.md`)
    /// must not freeze them, because a frozen object is never freed.
    ///
    /// Must not be called while a collection is marking: the visited flag of
    /// the walk borrows the mark bit, which is clear between collections.
    ///
    /// Returns how many objects were newly frozen (0 when `root` already was).
    pub fn freeze(&mut self, root: Value) -> Result<usize, String> {
        #[derive(Clone, Copy)]
        enum Obj {
            S(RawId),
            L(RawId),
            F(RawId),
            V(RawId),
            P(RawId),
            M(RawId),
            D(RawId),
            E(RawId),
        }
        let mut visited: Vec<Obj> = Vec::new();
        let mut frozen_tags: Vec<EnumTag> = Vec::new();
        let mut stack = vec![root];
        let mut error: Option<&'static str> = None;
        while let Some(v) = stack.pop() {
            match v {
                Value::String(id) => {
                    if self.strings.visit_for_freeze(id.raw()) {
                        visited.push(Obj::S(id.raw()));
                    }
                }
                Value::List(id) => {
                    if self.lists.visit_for_freeze(id.raw()) {
                        visited.push(Obj::L(id.raw()));
                        stack.extend_from_slice(self.lists.get(id.raw()));
                    }
                }
                Value::F64Array(id) => {
                    if self.f64_arrays.visit_for_freeze(id.raw()) {
                        visited.push(Obj::F(id.raw()));
                    }
                }
                Value::Vec3(id) => {
                    if self.vec3s.visit_for_freeze(id.raw()) {
                        visited.push(Obj::V(id.raw()));
                    }
                }
                Value::Vec2(id) => {
                    if self.pairs.visit_for_freeze(id.raw()) {
                        visited.push(Obj::P(id.raw()));
                    }
                }
                Value::Map(id) => {
                    if self.maps.visit_for_freeze(id.raw()) {
                        visited.push(Obj::M(id.raw()));
                        let m = self.maps.get(id.raw());
                        stack.extend(m.entries.values().copied());
                        if let Some(class) = m.class {
                            stack.push(Value::String(class));
                        }
                    }
                }
                Value::Dict(id) => {
                    if self.dicts.visit_for_freeze(id.raw()) {
                        visited.push(Obj::D(id.raw()));
                        stack.extend(self.dicts.get(id.raw()).all_values());
                    }
                }
                // The tag's string is permanent already; what freezing adds
                // is the tag's own frozen bit.
                Value::EnumVariant { tag, data } => {
                    if !self.tag_frozen(tag) && !frozen_tags.contains(&tag) {
                        frozen_tags.push(tag);
                    }
                    stack.push(Value::List(data));
                }
                Value::Element(id) => {
                    if self.elements.visit_for_freeze(id.raw()) {
                        visited.push(Obj::E(id.raw()));
                        let e = *self.elements.get(id.raw());
                        stack.push(Value::String(e.tag));
                        stack.push(Value::Map(e.props));
                        stack.push(Value::List(e.children));
                    }
                }
                Value::Cell(_) => error = Some("a `var` cell"),
                Value::Closure(_) | Value::OverloadSet(_) => error = Some("a function"),
                Value::Nil
                | Value::Bool(_)
                | Value::Int(_)
                | Value::Float(_)
                | Value::Ramp(_)
                | Value::NativeFunction(_)
                | Value::Symbol(_)
                | Value::Handle(_) => {}
            }
            if error.is_some() {
                break;
            }
        }
        let ok = error.is_none();
        // What the newly frozen objects would have cost the next collection,
        // as `collection_cost` prices them.
        let mut released: u64 = 0;
        if ok {
            for &tag in &frozen_tags {
                self.set_tag_frozen(tag);
            }
        }
        for o in &visited {
            let bytes = match *o {
                Obj::S(id) => {
                    self.strings.finish_freeze(id, ok);
                    self.strings.get(id).text.len() as u64
                }
                Obj::L(id) => {
                    self.lists.finish_freeze(id, ok);
                    value_slice_bytes(self.lists.get(id).len())
                }
                Obj::F(id) => {
                    self.f64_arrays.finish_freeze(id, ok);
                    (self.f64_arrays.get(id).len() * std::mem::size_of::<f64>()) as u64
                }
                Obj::V(id) => {
                    self.vec3s.finish_freeze(id, ok);
                    VEC3_BYTES as u64
                }
                Obj::P(id) => {
                    self.pairs.finish_freeze(id, ok);
                    PAIR_BYTES as u64
                }
                Obj::M(id) => {
                    self.maps.finish_freeze(id, ok);
                    map_entries_bytes(&self.maps.get(id).entries)
                }
                Obj::D(id) => {
                    self.dicts.finish_freeze(id, ok);
                    self.dicts.get(id).payload_bytes()
                }
                Obj::E(id) => {
                    self.elements.finish_freeze(id, ok);
                    0
                }
            };
            released += bytes + SLOT_TRACE_COST + SLOT_WALK_COST;
        }
        if ok && released > 0 {
            // The budget in force was sized by the last sweep, when these
            // objects (if they existed) still had to be traced. Left alone it
            // would let that much garbage pile up once more before the next
            // collection: one long pause, and slabs grown to hold it that
            // every later sweep then walks. Take the frozen objects' share
            // out now. Objects allocated since that sweep were never in the
            // budget, so this can undershoot; the floor bounds that, and the
            // next sweep sets the exact figure.
            self.gc_budget = GC_MIN_BUDGET_BYTES
                .max(self.gc_budget.saturating_sub(GC_HEAP_GROWTH * released));
        }
        match error {
            Some(what) => Err(format!("freeze: the value holds {what}, which cannot be frozen")),
            None => Ok(visited.len() + frozen_tags.len()),
        }
    }

    fn tag_frozen(&self, tag: EnumTag) -> bool {
        let i = tag.0 as usize;
        self.frozen_tags.get(i / 64).is_some_and(|w| w & (1 << (i % 64)) != 0)
    }

    fn set_tag_frozen(&mut self, tag: EnumTag) {
        let i = tag.0 as usize;
        if self.frozen_tags.len() <= i / 64 {
            self.frozen_tags.resize(i / 64 + 1, 0);
        }
        self.frozen_tags[i / 64] |= 1 << (i % 64);
    }

    /// How many frozen objects this heap holds, per kind. A diagnostic: frozen
    /// objects are never reclaimed, so a count that keeps rising means a
    /// script is freezing values it builds repeatedly (per frame, per
    /// reload) and leaking each one. O(1).
    pub fn frozen_counts(&self) -> FrozenCounts {
        fn count<T>(slab: &Slab<T>) -> usize {
            slab.permanent_count()
        }
        FrozenCounts {
            strings: count(&self.strings),
            lists: count(&self.lists),
            f64_arrays: count(&self.f64_arrays),
            vec3s: count(&self.vec3s),
            pairs: count(&self.pairs),
            maps: count(&self.maps),
            dicts: count(&self.dicts),
            elements: count(&self.elements),
        }
    }

    /// Whether `val` is a frozen (permanent) heap object (see [`freeze`](Self::freeze)).
    /// Scalars and other non-heap values answer false.
    pub fn is_frozen(&self, val: Value) -> bool {
        match val {
            Value::String(id) => self.strings.is_permanent(id.raw()),
            Value::List(id) => self.lists.is_permanent(id.raw()),
            Value::F64Array(id) => self.f64_arrays.is_permanent(id.raw()),
            Value::Vec3(id) => self.vec3s.is_permanent(id.raw()),
            Value::Vec2(id) => self.pairs.is_permanent(id.raw()),
            Value::Map(id) => self.maps.is_permanent(id.raw()),
            Value::Dict(id) => self.dicts.is_permanent(id.raw()),
            Value::Element(id) => self.elements.is_permanent(id.raw()),
            // Both halves: every payload-free variant shares one payload
            // list, so that list being permanent says nothing about this
            // variant's tag.
            Value::EnumVariant { tag, data } => {
                self.tag_frozen(tag) && self.lists.is_permanent(data.raw())
            }
            _ => false,
        }
    }

    /// Make `root` and every container it references **immutable**: from now
    /// on the in-place operations copy such an object instead of editing it,
    /// exactly as they do for a frozen one. This is the guard on a value a
    /// static-value slot keeps across runs (`crate::static_cache`): whatever
    /// reaches that value later, by whatever alias, cannot change it under
    /// the slot.
    ///
    /// Unlike [`freeze`](Self::freeze) it says nothing to the collector. An
    /// immutable object is traced and swept like any other and is released
    /// when the slot (and every other holder) lets go of it, which is what a
    /// cache that is rebuilt on every reload needs.
    ///
    /// A value kept across runs must also hold nothing that changes or dies
    /// with the run: a `var` cell, a function or a host handle. When `root` reaches one the call fails with its name and
    /// marks nothing.
    ///
    /// Must not be called while a collection is marking, for the reason
    /// `freeze` gives. Returns how many containers were newly marked.
    pub fn mark_immutable(&mut self, root: Value) -> Result<usize, &'static str> {
        #[derive(Clone, Copy)]
        enum Obj {
            L(RawId),
            F(RawId),
            M(RawId),
            D(RawId),
        }
        // The common stored value is a scalar: nothing to walk.
        if !matches!(
            root,
            Value::List(_)
                | Value::F64Array(_)
                | Value::Map(_)
                | Value::Dict(_)
                | Value::EnumVariant { .. }
                | Value::Element(_)
                | Value::Cell(_)
                | Value::Closure(_)
                | Value::OverloadSet(_)
                | Value::Handle(_)
        ) {
            return Ok(0);
        }
        let mut visited: Vec<Obj> = Vec::new();
        let mut stack = vec![root];
        let mut error: Option<&'static str> = None;
        while let Some(v) = stack.pop() {
            match v {
                Value::List(id) => {
                    if self.lists.visit_for_immutable(id.raw()) {
                        visited.push(Obj::L(id.raw()));
                        stack.extend(self.lists.get(id.raw()).iter().copied().filter(|v| {
                            !matches!(
                                v,
                                Value::Nil
                                    | Value::Bool(_)
                                    | Value::Int(_)
                                    | Value::Float(_)
                                    | Value::String(_)
                            )
                        }));
                    }
                }
                Value::F64Array(id) => {
                    if self.f64_arrays.visit_for_immutable(id.raw()) {
                        visited.push(Obj::F(id.raw()));
                    }
                }
                Value::Map(id) => {
                    if self.maps.visit_for_immutable(id.raw()) {
                        visited.push(Obj::M(id.raw()));
                        stack.extend(self.maps.get(id.raw()).entries.values().copied().filter(
                            |v| {
                                !matches!(
                                    v,
                                    Value::Nil
                                        | Value::Bool(_)
                                        | Value::Int(_)
                                        | Value::Float(_)
                                        | Value::String(_)
                                )
                            },
                        ));
                    }
                }
                Value::Dict(id) => {
                    if self.dicts.visit_for_immutable(id.raw()) {
                        visited.push(Obj::D(id.raw()));
                        stack.extend(self.dicts.get(id.raw()).all_values().filter(|v| {
                            !matches!(
                                v,
                                Value::Nil
                                    | Value::Bool(_)
                                    | Value::Int(_)
                                    | Value::Float(_)
                                    | Value::String(_)
                            )
                        }));
                    }
                }
                Value::EnumVariant { data, .. } => stack.push(Value::List(data)),
                Value::Element(id) => {
                    let e = *self.elements.get(id.raw());
                    stack.push(Value::Map(e.props));
                    stack.push(Value::List(e.children));
                }
                Value::Cell(_) => error = Some("a `var` cell"),
                Value::Closure(_) | Value::OverloadSet(_) => error = Some("a function"),
                Value::Handle(_) => error = Some("a host handle"),
                Value::Ramp(_) => error = Some("a clock value"),
                Value::Nil
                | Value::Bool(_)
                | Value::Int(_)
                | Value::Float(_)
                | Value::String(_)
                | Value::Vec3(_)
                | Value::NativeFunction(_)
                | Value::Vec2(_)
                | Value::Symbol(_) => {}
            }
            if error.is_some() {
                break;
            }
        }
        let ok = error.is_none();
        for o in &visited {
            match *o {
                Obj::L(id) => self.lists.finish_immutable(id, ok),
                Obj::F(id) => self.f64_arrays.finish_immutable(id, ok),
                Obj::M(id) => self.maps.finish_immutable(id, ok),
                Obj::D(id) => self.dicts.finish_immutable(id, ok),
            }
        }
        match error {
            Some(what) => Err(what),
            None => Ok(visited.len()),
        }
    }

    /// Whether `val` is a container marked immutable (see
    /// [`mark_immutable`](Self::mark_immutable)). Scalars, strings and other
    /// values nothing edits in place answer false.
    pub fn is_immutable(&self, val: Value) -> bool {
        match val {
            Value::List(id) => self.lists.is_immutable(id.raw()),
            Value::F64Array(id) => self.f64_arrays.is_immutable(id.raw()),
            Value::Map(id) => self.maps.is_immutable(id.raw()),
            Value::Dict(id) => self.dicts.is_immutable(id.raw()),
            _ => false,
        }
    }

    /// Mark a single value as reachable, recursively marking any heap objects it references.
    ///
    /// The scalar check is split out and inlined so marking a list of numbers
    /// does not pay a call (and the id-carrying arms' stack frame) per element.
    #[inline]
    pub fn mark_value(&mut self, val: Value) {
        if !matches!(
            val,
            Value::Nil
                | Value::Bool(_)
                | Value::Int(_)
                | Value::Float(_)
                | Value::NativeFunction(_)
                | Value::Symbol(_)
                | Value::Handle(_)
        ) {
            self.mark_referenced(val);
        }
    }

    fn mark_referenced(&mut self, val: Value) {
        match val {
            Value::String(id) => self.mark_string(id),
            Value::List(id) => self.mark_list(id),
            Value::F64Array(id) => self.mark_f64_array(id),
            // Leaf: three f64s, nothing to recurse into.
            Value::Vec3(id) => {
                self.vec3s.mark(id.raw());
            }
            Value::Vec2(id) => {
                self.pairs.mark(id.raw());
            }
            Value::Map(id) => self.mark_map(id),
            Value::Dict(id) => self.mark_dict(id),
            Value::Element(id) => self.mark_element(id),
            Value::Cell(id) => self.mark_cell(id),
            // The tag is permanent: nothing to mark.
            Value::EnumVariant { data, .. } => self.mark_list(data),
            // Ids into the context's ClosureTable, which this heap cannot
            // reach: record them for the collector to follow (see
            // `gray_closures`) instead of marking them here.
            Value::Closure(id) => self.gray_closures.push(id),
            Value::OverloadSet(id) => self.gray_overload_sets.push(id),
            // Non-heap values need no marking.
            Value::Nil
            | Value::Bool(_)
            | Value::Int(_)
            | Value::Float(_)
            | Value::Ramp(_)
            | Value::NativeFunction(_)
            | Value::Symbol(_)
            | Value::Handle(_) => {}
        }
    }

    fn mark_string(&mut self, id: StringId) {
        // Leaf: no children to recurse into.
        self.strings.mark(id.raw());
    }

    fn mark_list(&mut self, id: ListId) {
        if self.lists.mark(id.raw()) {
            // Move the elements out to release the slab borrow during the
            // recursion, and put them back after. Nothing reads this payload
            // meanwhile: the slot is already marked, so reaching it again (a
            // cycle) returns before looking inside. Cheaper than cloning,
            // which copied every list on every collection.
            let elements = std::mem::take(self.lists.get_mut(id.raw()));
            for &val in &elements {
                self.mark_value(val);
            }
            *self.lists.get_mut(id.raw()) = elements;
        }
    }

    fn mark_f64_array(&mut self, id: F64ArrayId) {
        // Leaf: f64s are primitives — nothing recursive to mark.
        self.f64_arrays.mark(id.raw());
    }

    fn mark_map(&mut self, id: MapId) {
        if self.maps.mark(id.raw()) {
            // Move the entries out while recursing, as mark_list does (a
            // cycle returns at the mark before looking inside); copying the
            // values into a fresh Vec cost an allocation per record.
            let entries = std::mem::take(&mut self.maps.get_mut(id.raw()).entries);
            for val in entries.values() {
                self.mark_value(*val);
            }
            self.maps.get_mut(id.raw()).entries = entries;
            // The class tag names a heap string. Marking it here is what keeps
            // the name alive for exactly as long as some instance carries it.
            if let Some(class) = self.maps.get(id.raw()).class {
                self.mark_string(class);
            }
        }
    }

    fn mark_dict(&mut self, id: DictId) {
        if self.dicts.mark(id.raw()) {
            // Move the table out while recursing, as mark_list does.
            let entries = std::mem::take(self.dicts.get_mut(id.raw()));
            for val in entries.all_values() {
                self.mark_value(val);
            }
            *self.dicts.get_mut(id.raw()) = entries;
        }
    }

    fn mark_element(&mut self, id: ElementId) {
        if self.elements.mark(id.raw()) {
            let e = *self.elements.get(id.raw());
            self.mark_string(e.tag);
            self.mark_map(e.props);
            self.mark_list(e.children);
        }
    }

    fn mark_cell(&mut self, id: CellId) {
        if self.cells.mark(id.raw()) {
            // A cell's contents are an ordinary value and may themselves be
            // heap-backed (a `var` holding a list). The `mark` guard makes the
            // recursion terminate even if a cell ever reached itself.
            let contents = self.cells.get(id.raw()).value;
            self.mark_value(contents);
        }
    }

    /// Sweep phase: free all unmarked objects and reset marks.
    /// Call this after marking all roots.
    pub fn sweep(&mut self) {
        // The shared empty payload is the heap's own; no root names it.
        if let Some(id) = self.empty_payload {
            self.mark_value(Value::List(id));
        }
        if let Some(id) = self.shared_empty_list {
            self.mark_value(Value::List(id));
        }
        // Reclaiming a string must also drop its interned entry. Destructure to
        // borrow `strings` and `intern_table` disjointly (the closure needs the
        // table while `sweep_with` holds `strings` mutably).
        let Self {
            strings,
            intern_table,
            ..
        } = self;
        //
        // Each reclaim *replaces* the payload rather than clearing it: an
        // emptied `Vec`/`String`/`IndexMap` keeps its buffer, which would leave
        // a swept 160 KB array squatting on 160 KB while it sits on the free
        // list — and `Slab::alloc` drops that buffer unread when it reuses the
        // slot, so nothing is gained by keeping it. See `Slab::sweep_with`.
        strings.sweep_with(|id, s| {
            // Remove only this id's entry. The table maps content to the one
            // live id with that content, so it should always be this one; the
            // check keeps a reclaim from ever evicting a different, live id.
            if s.text.len() <= INTERN_MAX_LEN {
                let id = StringId::from_raw(id);
                if let Ok(entry) = intern_table.find_entry(text_hash(&s.text), |&e| e == id) {
                    entry.remove();
                }
            }
            *s = StrObj::default();
        });

        self.lists.sweep_with(|_, v| *v = Vec::new());
        self.f64_arrays.sweep_with(|_, v| *v = Vec::new());
        self.vec3s.sweep_with(|_, _| {});
        self.pairs.sweep_with(|_, _| {});
        self.maps.sweep_with(|_, v| {
            v.entries = RecordMap::default();
            v.class = None;
        });
        self.dicts.sweep_with(|_, v| *v = DictEntries::default());
        self.elements.sweep_with(|_, _| {});
        self.cells.sweep_with(|_, v| *v = CellSlot::default());

        // Size the next collection's budget against what this collection would
        // cost to repeat (see `should_collect`). Computed here, once per cycle,
        // where an O(slots) walk is already being paid — never per allocation.
        // The collector drains the gray set before sweeping; anything left is
        // a leftover from an interrupted mark and must not survive into the
        // next cycle, where those ids would resurrect unrelated entries.
        self.gray_closures.clear();
        self.gray_overload_sets.clear();
        self.alloc_charge = 0;
        self.gc_budget = GC_MIN_BUDGET_BYTES.max(GC_HEAP_GROWTH * self.collection_cost());
        self.collections += 1;
    }
}

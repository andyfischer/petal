//! Heap - Garbage-collected storage for strings, lists, and maps.
//!
//! See docs/internals/Architecture.md for the surrounding runtime design.
//!
//! Heap objects have **value semantics**: the ordinary "mutations"
//! (`list_append`, `list_set`, `list_drop_last`, `map_set`, `map_remove`,
//! `f64_array_set`, `f64_array_swap`) allocate and return a *new* id, leaving
//! the input untouched. This is what makes sharing heap objects between
//! executions safe — see the "Speculative execution" section of
//! docs/features/program-modification.md.
//!
//! The `*_in_place` family (`list_append_in_place`, `map_set_in_place`,
//! `dict_set_in_place`, …) does mutate the backing store and return the same
//! id. The optimizer emits them only where escape analysis has proven the
//! object uniquely owned (`backend/bytecode/escape.rs`, gated by
//! `OptFlags`), and they fall back to copying when the object is shared
//! (frozen or held by a static slot), so no live observer sees the change.
//!
//! **[`CellId`]** is the box behind a `var` binding, which
//! [`Heap::cell_write`] overwrites in place. It is confined by construction —
//! no expression evaluates to a `Value::Cell`, so a cell id never enters a
//! collection payload — and `fork` deep-copies the cell slab like every other,
//! so speculative execution stays isolated.
//! A cell may also lend its *container* to an in-place write while it is that
//! container's only holder; see [`Heap::cell_take`].
//!
//! ## Ids are generational
//!
//! Every id ([`ListId`], [`StringId`], ..., and the closure table's
//! `ClosureId`/`OverloadSetId`) is a `(slot index, generation)` pair naming one
//! *allocation*. Reusing a reclaimed slot bumps its generation, so an id that
//! outlives its object never compares equal to the slot's new occupant, and
//! [`Heap::is_live`] can tell that it is stale.
//!
//! The rule for anything that keeps an id past the instruction that produced
//! it: **an id held across a collection must either be a GC root (strong; list
//! it in `Env::collect_garbage`) or be checked with [`Heap::is_live`] before
//! every dereference (weak).** The execution trace buffer is the model weak
//! holder. Dereferencing a stale id is checked only in debug builds.

/// A record's fields: name → value, in insertion order: a shared key list
/// (shape) plus a value vector. See `crate::record`. Build one with
/// `RecordMap::default()` or [`record_map_with_capacity`].
pub use crate::record::RecordMap;

/// An empty [`RecordMap`] with room for `n` fields.
pub fn record_map_with_capacity(n: usize) -> RecordMap {
    RecordMap::with_capacity(n)
}

use crate::dict::DictEntries;
use crate::program::{ClosureId, OverloadSetId};
use crate::stats::{AllocKind, AllocStats, DupKind, DupStats};
use crate::value::Value;

mod gc;
mod slab;
mod text;

pub(crate) use slab::Slab;
#[cfg(doc)]
use slab::Slot;
pub use text::INTERN_MAX_LEN;
#[cfg(doc)]
use text::text_hash;
use text::{CharCursor, StrObj};

/// Bytes copied when a `Vec<Value>`/map of `n` `Value`s is cloned. The `Value`
/// enum is `Copy`, so cloning the backing store copies `n * size_of::<Value>()`
/// bytes (string/list/map payloads referenced by id are shared, not copied).
fn value_slice_bytes(len: usize) -> u64 {
    (len * std::mem::size_of::<Value>()) as u64
}

/// Bytes copied when a map's entry table is cloned: each key `String`'s content
/// plus one `Copy` `Value` per entry.
fn map_entries_bytes(entries: &RecordMap) -> u64 {
    entries.payload_bytes()
}

/// The raw `(slot index, generation)` pair a [`Slab`] hands out. Wrapped by
/// every typed id ([`ListId`], [`ClosureId`], ...) through
/// [`generational_id!`]; only a slab builds one, so no code outside the stores
/// can conjure an id from bare numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct RawId {
    index: u32,
    generation: u32,
}

/// Define a typed generational id: a `(index, generation)` pair naming *one
/// allocation*, not one slot. A slot that is reclaimed and reused gets a new
/// generation, so a stale id never compares equal to (or passes
/// [`Slab::is_live`] for) whatever lives in the slot now. See the module docs.
///
/// `Debug` prints `ListId(7#2)` (index `#` generation).
macro_rules! generational_id {
    ($(#[$meta:meta])* pub struct $name:ident;) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        pub struct $name($crate::heap::RawId);

        impl $name {
            /// The slot index, for display and debugging only. Two ids with
            /// the same index are not the same object unless their
            /// generations match too.
            pub fn index(self) -> u32 {
                self.0.index()
            }

            /// The slot generation this id was minted with.
            pub fn generation(self) -> u32 {
                self.0.generation()
            }

            pub(crate) fn from_raw(raw: $crate::heap::RawId) -> Self {
                Self(raw)
            }

            pub(crate) fn raw(self) -> $crate::heap::RawId {
                self.0
            }
        }

        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "{}({}#{})", stringify!($name), self.index(), self.generation())
            }
        }
    };
}
pub(crate) use generational_id;

impl RawId {
    pub(crate) fn index(self) -> u32 {
        self.index
    }

    pub(crate) fn generation(self) -> u32 {
        self.generation
    }
}

generational_id! {
    /// Opaque handle to a heap-allocated string.
    pub struct StringId;
}

generational_id! {
    /// Opaque handle to a heap-allocated list.
    pub struct ListId;
}

generational_id! {
    /// Opaque handle to a heap-allocated flat f64 array.
    pub struct F64ArrayId;
}

generational_id! {
    /// Opaque handle to a heap-allocated map.
    pub struct MapId;
}

generational_id! {
    /// Opaque handle to a heap-allocated `map` (`Map()`): entries keyed by any
    /// hashable value, compared by content. See [`crate::dict`]. (A record's id
    /// is [`MapId`]; the names predate the `map` type.)
    pub struct DictId;
}

generational_id! {
    /// Opaque handle to a heap-allocated 3D vector: three `f64` components.
    ///
    /// Opaque handle to a heap-allocated **vec3**: three `f64`s do not fit in
    /// a 16-byte [`Value`], and neither do a vec2's two ([`Vec2Id`]). The
    /// payload is a fixed `[f64; 3]` stored directly in the slab slot, so an
    /// allocation is a free-list pop with no `malloc`, and a vec3 is immutable
    /// like every other heap object. See docs/internals/Architecture.md, "Value".
    pub struct Vec3Id;
}

generational_id! {
    /// Opaque handle to a heap-allocated **vec2**: two `f64`s in the heap's
    /// pair slab, immutable like a vec3. Boxed so that a `Value` fits in 16
    /// bytes; see docs/internals/Architecture.md, "Value".
    pub struct Vec2Id;
}

/// The tag of an enum variant: the slab index of the variant's name, an
/// interned string the heap has made **permanent** ([`Heap::enum_tag`]). A
/// permanent slot is never reclaimed or reused, so the index alone names the
/// string for the heap's whole life and needs no generation. That keeps a
/// `Value::EnumVariant` (tag plus payload id) in 12 bytes. Tags are variant
/// names, bounded by the program text, so keeping them is cheap.
///
/// Equal tags name the same string. Two tags with equal text are equal too,
/// since tag names are interned (and well under [`INTERN_MAX_LEN`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct EnumTag(u32);

impl EnumTag {
    /// The slab index of the tag's string.
    pub(crate) fn index(self) -> u32 {
        self.0
    }
}

generational_id! {
    /// Opaque handle to a heap-allocated element.
    pub struct ElementId;
}

generational_id! {
    /// Opaque handle to a heap-allocated **cell** — the one-value mutable box
    /// behind a `var` binding.
    ///
    /// Cells are the sole exception to this module's immutable-by-construction
    /// rule: [`cell_write`](Heap::cell_write) overwrites the slot in place and
    /// keeps the id, which is the whole point (every holder of the id, including a
    /// closure that captured it, observes the write). What keeps that sound is the
    /// *containment invariant*: no expression evaluates to a `Value::Cell`, so a
    /// cell id never reaches a collection payload, a host, or user code. Reads
    /// dereference; only closure capture shares one. See
    /// docs/standard-docs/syntax/var.md (Containment).
    pub struct CellId;
}

/// Payload of a cell: the value it holds, and what the in-place write path
/// needs to know about it (see [`Heap::cell_take`]).
#[derive(Clone, Copy)]
struct CellSlot {
    value: Value,
    /// The cell is the only holder of the container in `value`.
    owned: bool,
    /// Times that container was mutated under its id.
    mutations: u64,
    /// What the frame gate has asked to know about this cell's next in-place
    /// mutation (see [`Heap::cell_watch`]).
    watch: CellWatch,
}

impl Default for CellSlot {
    fn default() -> Self {
        CellSlot {
            value: Value::Nil,
            owned: false,
            mutations: 0,
            watch: CellWatch::Off,
        }
    }
}

/// A request to fingerprint a cell's contents just before they are first
/// mutated in place, and the answer.
#[derive(Clone, Copy)]
enum CellWatch {
    Off,
    /// Asked; no in-place mutation since.
    On,
    /// The container `of` was about to be mutated in place, and its content
    /// fingerprinted as `fingerprint` at that moment.
    Before { of: Value, fingerprint: Option<u64> },
}

/// Payload of a single heap map: its entry table plus an optional **class
/// tag**.
///
/// The tag is what makes a record an *instance*: `Rect(0, 0, 10, 4)` allocates
/// an ordinary entry table and stamps it with the interned name `"Rect"`, so
/// the value keeps behaving exactly like `{x: 0, y: 0, w: 10, h: 4}` for every
/// record operation while method dispatch and `type()` can still tell which
/// class it came from. See `crate::classes`.
///
/// The tag rides along through the copy-on-write updates that keep an
/// instance's identity (`map_set`, `map_remove` — a field write on a `Rect` is
/// still a `Rect`) and is *not* carried by anything that builds a fresh record
/// from parts (a `{...r, extra: 1}` spread allocates an untagged record,
/// because the result is no longer that class's shape).
#[derive(Clone)]
struct MapObj {
    entries: RecordMap,
    /// The interned class name, or `None` for a plain record. Marked by the
    /// collector so the name outlives every instance that carries it.
    class: Option<StringId>,
}

/// Payload of a single heap element: three `Copy` ids referencing the element's
/// tag string, props map, and children list. Stored as the `T` of an element
/// slab; the `gc_mark`/`alive` bits live in the enclosing [`Slot`].
#[derive(Clone, Copy)]
struct ElementPayload {
    tag: StringId,
    props: MapId,
    children: ListId,
}

#[derive(Clone)]
pub struct Heap {
    strings: Slab<StrObj>,
    /// See [`CharCursor`]. Keyed by a generational id and strings are
    /// immutable, so a stale entry can only miss, never mislead.
    char_cursor: Option<CharCursor>,
    lists: Slab<Vec<Value>>,
    f64_arrays: Slab<Vec<f64>>,
    /// `vec3` components, inline in the slot. See [`Vec3Id`].
    vec3s: Slab<[f64; 3]>,
    /// `vec2` components, inline in the slot. See [`Vec2Id`].
    pairs: Slab<[f64; 2]>,
    maps: Slab<MapObj>,
    /// `map` values (`Value::Dict`). See [`DictId`].
    dicts: Slab<DictEntries>,
    elements: Slab<ElementPayload>,
    /// One-value mutable boxes behind `var` bindings. See [`CellId`].
    cells: Slab<CellSlot>,
    /// String intern table: content → the one live `StringId` with that
    /// content. Holds ids only, hashed by the text they name ([`text_hash`]),
    /// so a string's text is stored once, in its slot.
    intern_table: hashbrown::HashTable<StringId>,
    /// Estimated collector work owed by everything allocated since the last
    /// collection, in the "bytes" currency of [`Heap::collection_cost`]: each
    /// allocation charges its payload size plus [`SLOT_TRACE_COST`]. Tracked
    /// incrementally (an allocation must stay O(1)) and compared against
    /// [`gc_budget`](Self::gc_budget) by [`should_collect`](Self::should_collect).
    alloc_charge: u64,
    /// How much may be charged to [`alloc_charge`](Self::alloc_charge) before
    /// the next collection. Recomputed at the end of every sweep from the live
    /// set; see [`should_collect`](Self::should_collect).
    gc_budget: u64,
    /// The real `gc_budget` while an [`interrupt`](Self::interrupt) holds it
    /// at zero.
    held_budget: Option<u64>,
    /// Mark-and-sweep cycles run so far — see [`collections`](Self::collections).
    collections: u64,
    /// Value-duplication statistics. Records every copy-on-write and fork so we
    /// can track (and shrink) how much copying immutable values cost. Collected
    /// only while switched on ([`set_stats_enabled`](Self::set_stats_enabled));
    /// on by default in debug builds or with the `dup-stats` feature — see
    /// [`crate::stats`].
    dup_stats: DupStats,
    /// Allocation statistics: how many new heap objects were created, per kind.
    /// Cumulative over the run (never decremented by GC), so it surfaces
    /// temporary-object churn. Same gate as `dup_stats`.
    alloc_stats: AllocStats,
    alloc_work: u64,
    /// Closures and overload sets seen while marking, for the collector to
    /// follow — the heap's half of a mark that spans two stores.
    ///
    /// A `Value::Closure`/`Value::OverloadSet` is an id into the owning
    /// context's [`ClosureTable`](crate::closure_table::ClosureTable), which
    /// the heap cannot reach, so marking one records it here instead. The
    /// collector ([`Env::collect_garbage`](crate::env::Env)) drains this
    /// "gray set", marks those entries in the table, and feeds their captures
    /// back through [`mark_value`](Self::mark_value) until nothing new turns
    /// up — the two stores reach a joint fixpoint before either is swept.
    gray_closures: Vec<ClosureId>,
    gray_overload_sets: Vec<OverloadSetId>,
    /// The one empty list every payload-free enum variant carries as its
    /// payload, so `Color.red` allocates nothing. Never handed out as a list
    /// value (so nothing can grow it in place), and kept alive by
    /// [`sweep`](Self::sweep) itself. See [`empty_payload`](Self::empty_payload).
    empty_payload: Option<ListId>,
    /// One empty list handed out as a value wherever an empty result needs
    /// no list of its own (`speculate`'s `emits` and `places` when there are
    /// none). Marked immutable, so the in-place operations copy it instead of
    /// growing it, and kept alive by [`sweep`](Self::sweep) itself. See
    /// [`shared_empty_list`](Self::shared_empty_list).
    shared_empty_list: Option<ListId>,
    /// Which enum tags `freeze` has reached, by [`EnumTag`] index (bit
    /// `i % 64` of word `i / 64`). Every tag's string is permanent from the
    /// start (see [`EnumTag`]), so this is what [`is_frozen`](Self::is_frozen)
    /// asks about a variant: freezing a table that holds `Kind.park` does not
    /// make `Kind.lake`, which shares its empty payload, read as frozen.
    frozen_tags: Vec<u64>,
    /// Bare enum names a host may write in a tag for an enum another module
    /// declares, with that enum's identity: `Kind` → `./config::Kind`, so a
    /// host's `"Kind.park"` builds the variant the program's `Kind.park` is.
    /// Only names exactly one declared enum has, and no entry-file enum (whose
    /// identity is already the bare name). Installed from the running
    /// program's enums ([`set_enum_aliases`](Self::set_enum_aliases)); empty
    /// for a program whose enums are all the entry file's.
    enum_aliases: std::sync::Arc<std::collections::HashMap<String, String>>,
}

/// How many frozen (permanent) objects a heap holds, per kind. See
/// [`Heap::frozen_counts`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrozenCounts {
    pub strings: usize,
    pub lists: usize,
    pub f64_arrays: usize,
    pub vec3s: usize,
    /// Frozen `vec2`s.
    pub pairs: usize,
    pub maps: usize,
    pub dicts: usize,
    pub elements: usize,
}

impl FrozenCounts {
    pub fn total(&self) -> usize {
        self.strings
            + self.lists
            + self.f64_arrays
            + self.vec3s
            + self.pairs
            + self.maps
            + self.dicts
            + self.elements
    }
}

/// What tracing one live object costs a collection, expressed in the same
/// "bytes" currency as payload sizes so the two can be added into a single
/// work estimate — without this term a heap of a million empty lists would
/// look free to trace and get collected constantly. The exact value is a
/// rough weighting, not a measurement: it says "visiting an object costs
/// about as much as copying 64 bytes". (Walking a slot during the sweep is
/// charged separately, as [`SLOT_WALK_COST`].)
const SLOT_TRACE_COST: u64 = 64;

/// What walking one slot costs the sweep, live or free, in the same currency
/// (permanent slots are skipped, not walked). Much less than tracing a live object — and it must stay
/// well under `SLOT_TRACE_COST / GC_HEAP_GROWTH`, or the budget grows with
/// the slots its own garbage occupies (see `collection_cost`).
const SLOT_WALK_COST: u64 = 8;

/// Payload bytes of one `vec3` slot (three `f64`s).
const VEC3_BYTES: usize = 3 * std::mem::size_of::<f64>();

/// Payload bytes of one pair slot (a `vec2`).
const PAIR_BYTES: usize = 2 * std::mem::size_of::<f64>();

/// Floor on the work budget between collections. Below this the heap is small
/// enough that collecting is pointless: a megabyte of floating garbage is
/// cheaper to tolerate than the collections that would reclaim it. (The previous
/// count-based rule collected every 1024 allocations no matter how tiny they
/// were; for small-object programs this floor is the replacement, and it lets
/// them run considerably further between traces.)
const GC_MIN_BUDGET_BYTES: u64 = 1024 * 1024;

/// How far the heap may grow, as a multiple of what tracing it costs, before
/// the next collection. This is what keeps collection cost *proportional to
/// live data*: a cycle costs O(live set), and we run one only after allocating
/// `GC_HEAP_GROWTH` times that much, so the collector's amortized cost per
/// allocated byte is a constant no matter how big the heap gets. Raising it
/// trades peak memory for throughput.
const GC_HEAP_GROWTH: u64 = 2;

impl Heap {
    pub fn new() -> Self {
        Self {
            strings: Slab::new(),
            char_cursor: None,
            lists: Slab::new(),
            f64_arrays: Slab::new(),
            vec3s: Slab::new(),
            pairs: Slab::new(),
            maps: Slab::new(),
            dicts: Slab::new(),
            elements: Slab::new(),
            cells: Slab::new(),
            intern_table: hashbrown::HashTable::new(),
            alloc_charge: 0,
            gc_budget: GC_MIN_BUDGET_BYTES,
            held_budget: None,
            collections: 0,
            gray_closures: Vec::new(),
            gray_overload_sets: Vec::new(),
            empty_payload: None,
            shared_empty_list: None,
            frozen_tags: Vec::new(),
            enum_aliases: Default::default(),
            dup_stats: DupStats::new(),
            alloc_stats: AllocStats::new(),
            alloc_work: 0,
        }
    }

    /// Value-duplication statistics accumulated by this heap's copy-on-write
    /// operations and forks. All zero unless collection is on — see
    /// [`set_stats_enabled`](Self::set_stats_enabled) and [`crate::stats`].
    pub fn dup_stats(&self) -> &DupStats {
        &self.dup_stats
    }

    /// Turn the duplication and allocation counters on or off together. A
    /// fork inherits the setting. Counts already taken are kept.
    pub fn set_stats_enabled(&mut self, on: bool) {
        self.dup_stats.set_enabled(on);
        self.alloc_stats.set_enabled(on);
    }

    /// Mutable access to the duplication stats, e.g. to [`DupStats::reset`] them
    /// between runs.
    pub fn dup_stats_mut(&mut self) -> &mut DupStats {
        &mut self.dup_stats
    }

    /// Allocation statistics: how many new heap objects this heap created, per
    /// kind. Cumulative over the run; same gate as [`dup_stats`](Self::dup_stats).
    pub fn alloc_stats(&self) -> &AllocStats {
        &self.alloc_stats
    }

    /// Mutable access to the allocation stats, e.g. to reset them between runs.
    pub fn alloc_stats_mut(&mut self) -> &mut AllocStats {
        &mut self.alloc_stats
    }

    /// How many mark-and-sweep cycles this heap has run. A diagnostic: paired
    /// with [`live_bytes`](Self::live_bytes) it says whether collection is
    /// keeping up with allocation, and whether the *number* of collections is
    /// tracking bytes allocated (what we want) or object count (what the old
    /// count-based trigger did).
    pub fn collections(&self) -> u64 {
        self.collections
    }

    /// Bytes of backing store this heap is *holding onto*, live or not: the
    /// capacity of every slot's payload, including slots sitting on the free
    /// list. Compare against [`live_bytes`](Self::live_bytes) to see how much
    /// memory reclaimed-but-not-yet-reused slots are squatting on — the two
    /// should stay close after a sweep. Approximate for maps (it prices the
    /// entry table, not each key's own `String` buffer) — this is a diagnostic,
    /// not an allocator accounting.
    ///
    /// O(slots) and only used by diagnostics/tests, never on an allocation path.
    pub fn reserved_bytes(&self) -> u64 {
        let strings: u64 = self
            .strings
            .slots
            .iter()
            .map(|s| s.data.text.heap_bytes() as u64)
            .sum();
        let lists: u64 = self
            .lists
            .slots
            .iter()
            .map(|l| value_slice_bytes(l.data.capacity()))
            .sum();
        let f64s: u64 = self
            .f64_arrays
            .slots
            .iter()
            .map(|a| (a.data.capacity() * std::mem::size_of::<f64>()) as u64)
            .sum();
        let maps: u64 = self
            .maps
            .slots
            .iter()
            .map(|m| value_slice_bytes(m.data.entries.capacity()))
            .sum();
        let dicts: u64 = self.dicts.slots.iter().map(|d| d.data.payload_bytes()).sum();
        let vec3s = (self.vec3s.slots.len() * VEC3_BYTES) as u64;
        let pairs = (self.pairs.slots.len() * PAIR_BYTES) as u64;
        strings + lists + f64s + maps + dicts + vec3s + pairs
    }

    /// Total bytes of live payload this heap holds — the rough cost of cloning
    /// it. Used to attribute a `Fork`'s byte count and to size the GC budget
    /// (see [`should_collect`](Self::should_collect)); also handy for
    /// diagnostics. O(slots): never call it on an allocation path.
    pub fn live_bytes(&self) -> u64 {
        let strings: u64 = self
            .strings
            .slots
            .iter()
            .filter(|s| s.alive)
            .map(|s| s.data.text.len() as u64)
            .sum();
        let lists: u64 = self
            .lists
            .slots
            .iter()
            .filter(|l| l.alive)
            .map(|l| value_slice_bytes(l.data.len()))
            .sum();
        let f64s: u64 = self
            .f64_arrays
            .slots
            .iter()
            .filter(|a| a.alive)
            .map(|a| (a.data.len() * std::mem::size_of::<f64>()) as u64)
            .sum();
        let maps: u64 = self
            .maps
            .slots
            .iter()
            .filter(|m| m.alive)
            .map(|m| map_entries_bytes(&m.data.entries))
            .sum();
        let dicts: u64 = self
            .dicts
            .slots
            .iter()
            .filter(|d| d.alive)
            .map(|d| d.data.payload_bytes())
            .sum();
        let vec3s = (self.vec3s.slots.iter().filter(|v| v.alive).count() * VEC3_BYTES) as u64;
        let pairs = (self.pairs.slots.iter().filter(|v| v.alive).count() * PAIR_BYTES) as u64;
        strings + lists + f64s + maps + dicts + vec3s + pairs
    }

    /// Estimated cost of running one collection right now: the live payload
    /// this heap would have to trace plus [`SLOT_TRACE_COST`] per live object
    /// plus [`SLOT_WALK_COST`] for every slot the sweep walks. Permanent
    /// objects are neither traced nor walked (the sweep skips them through
    /// the slab's bit index), so they count for nothing. O(slots that are not
    /// permanent) — only called at the end of a sweep, which is already
    /// paying that walk.
    ///
    /// Charging the full trace cost for *every* slot, live or free (as this
    /// once did), fed back on itself: a bigger budget lets more garbage pile
    /// up, the garbage needs more slots, and more slots raise the budget, so
    /// a steadily allocating program's heap and collection pauses grew
    /// without bound.
    fn collection_cost(&self) -> u64 {
        fn traced<T>(slab: &Slab<T>, bytes: impl Fn(&T) -> u64) -> u64 {
            let mut cost = 0;
            slab.for_each_unfrozen(|s| {
                if s.alive {
                    cost += bytes(&s.data) + SLOT_TRACE_COST;
                }
            });
            cost
        }
        fn walked<T>(slab: &Slab<T>) -> u64 {
            (slab.slots.len() - slab.permanent_count()) as u64
        }
        let traced_cost = traced(&self.strings, |d| d.text.len() as u64)
            + traced(&self.lists, |d| value_slice_bytes(d.len()))
            + traced(&self.f64_arrays, |d| (d.len() * std::mem::size_of::<f64>()) as u64)
            + traced(&self.vec3s, |_| VEC3_BYTES as u64)
            + traced(&self.pairs, |_| PAIR_BYTES as u64)
            + traced(&self.maps, |d| map_entries_bytes(&d.entries))
            + traced(&self.dicts, DictEntries::payload_bytes)
            + traced(&self.elements, |_| 0)
            + traced(&self.cells, |_| 0);
        let slots = walked(&self.strings)
            + walked(&self.lists)
            + walked(&self.f64_arrays)
            + walked(&self.vec3s)
            + walked(&self.pairs)
            + walked(&self.maps)
            + walked(&self.dicts)
            + walked(&self.elements)
            + walked(&self.cells);
        traced_cost + SLOT_WALK_COST * slots
    }

    /// Returns true when enough has been allocated since the last collection to
    /// justify another one.
    ///
    /// "Enough" is measured in *work owed*, not objects created. A collection is
    /// a full mark-and-sweep over every slab, so it costs O(live set + slots);
    /// counting allocations instead (the old `alloc_count >= 1024` rule) meant
    /// 1024 allocations of a 160 KB array — 160 MB of garbage — triggered the
    /// same single trace as 1024 tiny strings, while a program churning large
    /// arrays re-traced the whole heap every few frames and got steadily slower
    /// as the slab high-water mark grew.
    ///
    /// So each allocation charges its own size (plus a fixed per-slot term) to
    /// `alloc_charge`, and we collect once that reaches `gc_budget` — which the
    /// previous sweep set to `GC_HEAP_GROWTH ×` the cost of tracing the live
    /// set. Collection cost then stays proportional to live data: a program
    /// allocating steadily pays a constant amortized price per byte, however
    /// long it runs.
    ///
    /// Both sides are maintained incrementally, so this is O(1) — it is polled
    /// after every VM instruction.
    pub fn should_collect(&self) -> bool {
        self.alloc_charge >= self.gc_budget
    }

    /// Make [`should_collect`](Self::should_collect) answer true until
    /// [`end_interrupt`](Self::end_interrupt), so the VM hands control back
    /// to its driver after the instruction in progress. This is how a native
    /// stops a run from inside it (`PetalCxt::suspend`) without the VM's
    /// loop testing a second flag on every instruction: the collector's poll
    /// is the one it already makes. Only a driver that ends the interrupt
    /// before it collects may let one be raised.
    pub(crate) fn interrupt(&mut self) {
        if self.held_budget.is_none() {
            self.held_budget = Some(self.gc_budget);
            self.gc_budget = 0;
        }
    }

    /// Undo [`interrupt`](Self::interrupt), if one is raised.
    pub(crate) fn end_interrupt(&mut self) {
        if let Some(budget) = self.held_budget.take() {
            self.gc_budget = budget;
        }
    }

    /// Take the closures and overload sets marking has run into so far, leaving
    /// the gray set empty. The collector calls this in a loop: each batch it
    /// marks may mark more values, which may turn up more closures, until a
    /// round comes back empty. See [`gray_closures`](Self::gray_closures).
    pub fn take_gray(&mut self) -> (Vec<ClosureId>, Vec<OverloadSetId>) {
        (
            std::mem::take(&mut self.gray_closures),
            std::mem::take(&mut self.gray_overload_sets),
        )
    }

    /// Charge the collector budget for an object allocated *outside* the heap
    /// but collected with it — a closure or an overload set in the context's
    /// [`ClosureTable`](crate::closure_table::ClosureTable). Without this a
    /// program whose only churn is closures (every frame of a panel script
    /// re-runs its `fn` declarations) would never reach
    /// [`should_collect`](Self::should_collect) and never reclaim them.
    pub fn charge_external_alloc(&mut self, payload_bytes: u64) {
        self.alloc_charge += payload_bytes + SLOT_TRACE_COST;
    }

    /// Create an isolated clone of this heap for a forked execution. Because
    /// heap objects are immutable by construction (no in-place mutators), the
    /// fork shares no mutable state with its parent: each side allocates and
    /// GCs independently, while any id that existed at fork time refers to an
    /// equal object in both heaps. This is what makes two side-by-side
    /// executions safe — the variant can "mutate" freely (allocating new ids)
    /// without disturbing the original. Today this deep-copies the slot
    /// vectors; a later optimization can wrap payloads in `Rc` so the fork is
    /// O(live slots) pointer clones rather than a full copy.
    pub fn fork(&self) -> Heap {
        let mut child = self.clone();
        // The fork copied this whole heap. Attribute that copy to the child
        // (the execution that now owns the duplicate) with fresh counters, so
        // each context measures the work done on its own behalf rather than
        // re-counting its parent's history. Allocation counts reset too: the
        // child's objects already exist, so it starts counting new allocations
        // from the fork point.
        child.dup_stats.reset();
        child.alloc_stats.reset();
        child.collections = 0;
        // The GC counters themselves (`alloc_charge`, `gc_budget`) are *not*
        // reset: they describe the state of the heap the child just inherited,
        // not work done on anyone's behalf. The child owns that heap now — it
        // holds the same live set and is the same distance from its next
        // collection as the parent was.
        child.dup_stats.record(DupKind::Fork, || self.live_bytes());
        child
    }

    /// Make this heap safe to install in place of `previous` under the same
    /// execution context: every slab's generation history becomes at least
    /// `previous`'s (see [`Slab::inherit_generations`]).
    ///
    /// `restore_execution` swaps a snapshot's heap in for a live one but keeps
    /// the context key, so ids a host read from the live heap stay in its
    /// hands. Without this, the snapshot could reuse one of their slots at a
    /// generation the live heap already issued, and the old id would alias the
    /// new object.
    pub fn inherit_generations(&mut self, previous: &Heap) {
        // Filler payloads for slots that exist only in `previous`. They are
        // dead, never read, and overwritten on reuse.
        let placeholder_id = RawId {
            index: 0,
            generation: 0,
        };
        self.strings.inherit_generations(&previous.strings, StrObj::default);
        self.lists.inherit_generations(&previous.lists, Vec::new);
        self.f64_arrays
            .inherit_generations(&previous.f64_arrays, Vec::new);
        self.vec3s
            .inherit_generations(&previous.vec3s, || [0.0; 3]);
        self.pairs
            .inherit_generations(&previous.pairs, || [0.0; 2]);
        self.maps.inherit_generations(&previous.maps, || MapObj {
            entries: RecordMap::default(),
            class: None,
        });
        self.dicts
            .inherit_generations(&previous.dicts, DictEntries::default);
        self.elements
            .inherit_generations(&previous.elements, || ElementPayload {
                tag: StringId::from_raw(placeholder_id),
                props: MapId::from_raw(placeholder_id),
                children: ListId::from_raw(placeholder_id),
            });
        self.cells
            .inherit_generations(&previous.cells, CellSlot::default);
    }

    /// Whether every heap object `v` references directly is still live — the
    /// check a *weak* holder (one that is not a GC root) makes before
    /// dereferencing. True for non-heap values. An `EnumVariant` checks both
    /// its tag and its payload list.
    ///
    /// Closures and overload sets live in the context's
    /// [`ClosureTable`](crate::closure_table::ClosureTable), which this heap
    /// cannot see, so they read as live here; ask
    /// [`ExecutionContext::is_live`](crate::execution_context::ExecutionContext::is_live)
    /// for an answer that covers them too.
    ///
    /// Shallow on purpose: the collector marks everything a live object
    /// references, so a live list's elements are live too.
    pub fn is_live(&self, v: Value) -> bool {
        match v {
            Value::String(id) => self.strings.is_live(id.raw()),
            Value::List(id) => self.lists.is_live(id.raw()),
            Value::F64Array(id) => self.f64_arrays.is_live(id.raw()),
            Value::Vec3(id) => self.vec3s.is_live(id.raw()),
            Value::Vec2(id) => self.pairs.is_live(id.raw()),
            Value::Map(id) => self.maps.is_live(id.raw()),
            Value::Dict(id) => self.dicts.is_live(id.raw()),
            Value::Element(id) => self.elements.is_live(id.raw()),
            Value::Cell(id) => self.cells.is_live(id.raw()),
            Value::EnumVariant { tag, data } => {
                self.tag_is_live(tag) && self.lists.is_live(data.raw())
            }
            Value::Closure(_)
            | Value::OverloadSet(_)
            | Value::Nil
            | Value::Bool(_)
            | Value::Int(_)
            | Value::Float(_)
            | Value::Ramp(_)
            | Value::NativeFunction(_)
            | Value::Symbol(_)
            | Value::Handle(_) => true,
        }
    }

    /// [`get_string`](Self::get_string) for a weak id: `None` once collected.
    pub fn try_get_string(&self, id: StringId) -> Option<&str> {
        self.strings.try_get(id.raw()).map(|s| &*s.text)
    }

    /// [`get_list`](Self::get_list) for a weak id: `None` once collected.
    pub fn try_get_list(&self, id: ListId) -> Option<&[Value]> {
        self.lists.try_get(id.raw()).map(Vec::as_slice)
    }

    /// [`get_map`](Self::get_map) for a weak id: `None` once collected.
    pub fn try_get_map(&self, id: MapId) -> Option<&RecordMap> {
        self.maps.try_get(id.raw()).map(|m| &m.entries)
    }

    /// Account for one new heap object: charge the collector budget for the
    /// work this object will cost to trace and reclaim (`payload_bytes` of
    /// backing store plus one slot visit), and record it in the stats. The
    /// charge is what makes the GC trigger size-aware — see
    /// [`should_collect`](Self::should_collect).
    fn tick_alloc(&mut self, kind: AllocKind, payload_bytes: u64) {
        self.alloc_charge += payload_bytes + SLOT_TRACE_COST;
        self.alloc_stats.record(kind);
        self.alloc_work += crate::memo::WORK_PER_ALLOC;
    }

    /// What this heap's allocations so far are worth in instructions, for the
    /// memo's ledger (`MemoTable::admit`).
    #[inline]
    pub(crate) fn alloc_work(&self) -> u64 {
        self.alloc_work
    }

    // --- List allocation ---

    pub fn alloc_list(&mut self, elements: Vec<Value>) -> ListId {
        self.tick_alloc(AllocKind::List, value_slice_bytes(elements.len()));
        ListId::from_raw(self.lists.alloc(elements))
    }

    /// The shared empty payload of a payload-free enum variant, allocated on
    /// first use.
    pub fn empty_payload(&mut self) -> ListId {
        match self.empty_payload {
            Some(id) => id,
            None => {
                let id = self.alloc_list(Vec::new());
                self.empty_payload = Some(id);
                id
            }
        }
    }

    /// An empty list shared by every holder, allocated on first use: a
    /// value, unlike [`empty_payload`](Self::empty_payload), and immutable,
    /// so an in-place edit of it copies (`Slab::is_shared`).
    pub fn shared_empty_list(&mut self) -> ListId {
        match self.shared_empty_list {
            Some(id) => id,
            None => {
                let id = self.alloc_list(Vec::new());
                self.lists.finish_immutable(id.raw(), true);
                self.shared_empty_list = Some(id);
                id
            }
        }
    }

    /// The payload list of an enum variant holding `fields`.
    pub fn alloc_payload(&mut self, fields: &[Value]) -> ListId {
        if fields.is_empty() {
            self.empty_payload()
        } else {
            self.alloc_list(fields.to_vec())
        }
    }

    pub fn get_list(&self, id: ListId) -> &[Value] {
        self.lists.get(id.raw())
    }

    pub fn list_len(&self, id: ListId) -> usize {
        self.lists.get(id.raw()).len()
    }

    // --- Immutable list operations (value semantics) ---
    //
    // These never mutate the input list; they allocate and return a new list.
    // Today they copy the backing `Vec`; once the backing becomes a persistent
    // structure the copy becomes a cheap structural-sharing operation and these
    // signatures stay the same.

    /// Return a new list equal to `id` with `val` appended. `id` is unchanged.
    pub fn list_append(&mut self, id: ListId, val: Value) -> ListId {
        let mut elements = self.lists.get(id.raw()).clone();
        self.dup_stats
            .record(DupKind::List, || value_slice_bytes(elements.len()));
        elements.push(val);
        self.alloc_list(elements)
    }

    /// Return a new list equal to `id` with `elements[index] = val`. `id` is
    /// unchanged. The caller must ensure `index` is in bounds (eval already
    /// bounds-checks before calling).
    pub fn list_set(&mut self, id: ListId, index: usize, val: Value) -> ListId {
        let mut elements = self.lists.get(id.raw()).clone();
        self.dup_stats
            .record(DupKind::List, || value_slice_bytes(elements.len()));
        elements[index] = val;
        self.alloc_list(elements)
    }

    /// Return a new list equal to `id` with its last element removed. `id` is
    /// unchanged. On an empty list, returns a new empty list.
    pub fn list_drop_last(&mut self, id: ListId) -> ListId {
        let mut elements = self.lists.get(id.raw()).clone();
        self.dup_stats
            .record(DupKind::List, || value_slice_bytes(elements.len()));
        elements.pop();
        self.alloc_list(elements)
    }

    // --- In-place list operations (M4; escape-analysis-gated) ---
    //
    // These MUTATE the backing store of `id` and return the SAME id, breaking
    // the immutable-by-construction contract the COW methods uphold. They are
    // sound *only* when the caller has statically proven `id` is uniquely owned
    // and non-escaping — see `backend/bytecode/escape.rs` and the
    // `OptFlags::in_place_mutation` gate. Because no backing `Vec` is cloned,
    // they record no `DupKind` copy: the whole point of M4 is that the byte
    // counters fall. `id` must be a live heap root at the call (the analysis
    // guarantees it stays in a register), which the `debug_assert!` pins.

    /// In-place [`list_append`](Self::list_append): push `val` onto `id`'s
    /// backing store and return `id` unchanged. Amortized O(1), no copy.
    pub fn list_append_in_place(&mut self, id: ListId, val: Value) -> ListId {
        debug_assert!(
            self.lists.is_live(id.raw()),
            "in-place append on a dead list"
        );
        if self.lists.is_shared(id.raw()) {
            // A frozen object is never mutated, and neither is one a static
            // slot holds: copy, as the value-semantic form does.
            return self.list_append(id, val);
        }
        self.lists.get_mut(id.raw()).push(val);
        id
    }

    /// In-place [`list_set`](Self::list_set): overwrite `elements[index]` and
    /// return `id`. The caller must ensure `index` is in bounds.
    pub fn list_set_in_place(&mut self, id: ListId, index: usize, val: Value) -> ListId {
        debug_assert!(
            self.lists.is_live(id.raw()),
            "in-place set on a dead list"
        );
        if self.lists.is_shared(id.raw()) {
            return self.list_set(id, index, val);
        }
        self.lists.get_mut(id.raw())[index] = val;
        id
    }

    /// In-place [`list_drop_last`](Self::list_drop_last): pop `id`'s last
    /// element and return `id`. A no-op on an empty list.
    pub fn list_drop_last_in_place(&mut self, id: ListId) -> ListId {
        debug_assert!(
            self.lists.is_live(id.raw()),
            "in-place drop_last on a dead list"
        );
        if self.lists.is_shared(id.raw()) {
            return self.list_drop_last(id);
        }
        self.lists.get_mut(id.raw()).pop();
        id
    }

    // --- F64 array allocation ---

    pub fn alloc_f64_array(&mut self, data: Vec<f64>) -> F64ArrayId {
        self.tick_alloc(
            AllocKind::F64Array,
            (data.len() * std::mem::size_of::<f64>()) as u64,
        );
        F64ArrayId::from_raw(self.f64_arrays.alloc(data))
    }

    // --- Vec3 allocation ---

    /// Allocate a `vec3`. Cheap: the three components live in the slot itself,
    /// so this is a free-list pop (no `malloc` once the slab has warmed up).
    pub fn alloc_vec3(&mut self, v: [f64; 3]) -> Vec3Id {
        self.tick_alloc(AllocKind::Vec3, VEC3_BYTES as u64);
        Vec3Id::from_raw(self.vec3s.alloc(v))
    }

    /// Allocate a `vec3` and wrap it as a [`Value`] — the usual way a native
    /// or a host hands one to a script.
    pub fn vec3_value(&mut self, x: f64, y: f64, z: f64) -> Value {
        Value::Vec3(self.alloc_vec3([x, y, z]))
    }

    /// A `vec3`'s components, copied out (`[f64; 3]` is `Copy`).
    pub fn get_vec3(&self, id: Vec3Id) -> [f64; 3] {
        *self.vec3s.get(id.raw())
    }

    // --- vec2 ---
    //
    // Two `f64`s in the pair slab, immutable once built: every
    // operation allocates a fresh one, as for a vec3. After warm-up an
    // allocation is a free-list pop.

    /// A new `vec2(x, y)` value.
    pub fn vec2_value(&mut self, x: f64, y: f64) -> Value {
        self.tick_alloc(AllocKind::Vec2, PAIR_BYTES as u64);
        Value::Vec2(Vec2Id::from_raw(self.pairs.alloc([x, y])))
    }

    /// The `(x, y)` components of a vec2.
    #[inline]
    pub fn get_vec2(&self, id: Vec2Id) -> (f64, f64) {
        let [x, y] = *self.pairs.get(id.raw());
        (x, y)
    }

    /// `v` as a number: an int or a float. What
    /// arithmetic and the math builtins read their operands with.
    #[inline]
    pub fn num_f64(&self, v: Value) -> Option<f64> {
        match v {
            Value::Int(n) => Some(n as f64),
            Value::Float(f) => Some(f),
            _ => None,
        }
    }

    /// Truthiness, including the values whose answer lives on the heap: a
    /// zero vec2 is false, as when it was inline. Everything else answers as
    /// [`Value::is_truthy`](crate::value::Value::is_truthy).
    #[inline]
    pub fn truthy(&self, v: Value) -> bool {
        match v {
            Value::Vec2(id) => {
                let (x, y) = self.get_vec2(id);
                x != 0.0 || y != 0.0
            }
            _ => v.truthy_without_heap().unwrap_or(true),
        }
    }

    // --- enum tags ---

    /// The tag for a variant named by `name`, which becomes permanent (see
    /// [`EnumTag`]). `name` must be an interned string.
    pub fn enum_tag(&mut self, name: StringId) -> EnumTag {
        self.strings.make_permanent(name.raw());
        EnumTag(name.raw().index)
    }

    /// The tag for a variant named `name`, interning it.
    ///
    /// A tag with no module part (`"Kind.park"`) whose enum name is one of
    /// the [`enum_aliases`](Self::set_enum_aliases) becomes that enum's
    /// qualified tag (`"./config::Kind.park"`): what a host that writes the
    /// bare name means when exactly one enum has it.
    pub fn enum_tag_str(&mut self, name: &str) -> EnumTag {
        if !self.enum_aliases.is_empty()
            && let Some(qualified) = self.qualified_tag(name)
        {
            let id = self.intern_str(&qualified);
            return self.enum_tag(id);
        }
        let id = self.intern_str(name);
        self.enum_tag(id)
    }

    /// `name` with its enum's module put in, when it names an aliased enum
    /// bare.
    fn qualified_tag(&self, name: &str) -> Option<String> {
        if name.contains("::") {
            return None;
        }
        let (Some(enum_name), variant) = crate::program::split_enum_tag(name) else {
            return None;
        };
        let identity = self.enum_aliases.get(enum_name)?;
        Some(crate::program::enum_variant_tag(identity, variant))
    }

    /// Install the bare enum names a host-built tag may use for a module's
    /// enum (see [`enum_tag_str`](Self::enum_tag_str)). Replaces the previous
    /// set: called when a program's enum layout is installed.
    pub fn set_enum_aliases(&mut self, aliases: std::sync::Arc<std::collections::HashMap<String, String>>) {
        self.enum_aliases = aliases;
    }

    /// The tag `name` already is, if it is one: an interned string some
    /// variant's tag made permanent. Changes nothing, so a read path can ask.
    #[inline]
    pub fn tag_of_string(&self, name: StringId) -> Option<EnumTag> {
        self.strings
            .is_permanent(name.raw())
            .then_some(EnumTag(name.raw().index))
    }

    /// The interned string a tag names.
    #[inline]
    pub fn tag_string(&self, tag: EnumTag) -> StringId {
        let generation = self.strings.slots[tag.0 as usize].generation;
        StringId::from_raw(RawId {
            index: tag.0,
            generation,
        })
    }

    /// The text of a tag.
    #[inline]
    pub fn tag_str(&self, tag: EnumTag) -> &str {
        &self.strings.slots[tag.0 as usize].data.text
    }

    /// Whether `tag` names a string of this heap (it always does for a tag
    /// this heap issued; a tag from another heap may not).
    fn tag_is_live(&self, tag: EnumTag) -> bool {
        self.strings
            .slots
            .get(tag.0 as usize)
            .is_some_and(|s| s.alive && s.permanent)
    }

    /// A variant value: the tag named by `name` (made permanent) and the
    /// payload list `data`.
    pub fn enum_variant(&mut self, name: StringId, data: ListId) -> Value {
        Value::EnumVariant {
            tag: self.enum_tag(name),
            data,
        }
    }

    pub fn get_f64_array(&self, id: F64ArrayId) -> &[f64] {
        self.f64_arrays.get(id.raw())
    }

    pub fn f64_array_len(&self, id: F64ArrayId) -> usize {
        self.f64_arrays.get(id.raw()).len()
    }

    /// Return a new f64 array equal to `id` with `data[index] = val`. `id` is
    /// unchanged. The caller must ensure `index` is in bounds.
    pub fn f64_array_set(&mut self, id: F64ArrayId, index: usize, val: f64) -> F64ArrayId {
        let mut data = self.f64_arrays.get(id.raw()).clone();
        self.dup_stats.record(DupKind::F64Array, || {
            (data.len() * std::mem::size_of::<f64>()) as u64
        });
        data[index] = val;
        self.alloc_f64_array(data)
    }

    /// Return a new f64 array equal to `id` with elements `i` and `j` swapped.
    /// `id` is unchanged. The caller must ensure `i` and `j` are in bounds.
    pub fn f64_array_swap(&mut self, id: F64ArrayId, i: usize, j: usize) -> F64ArrayId {
        let mut data = self.f64_arrays.get(id.raw()).clone();
        self.dup_stats.record(DupKind::F64Array, || {
            (data.len() * std::mem::size_of::<f64>()) as u64
        });
        data.swap(i, j);
        self.alloc_f64_array(data)
    }

    /// In-place [`f64_array_set`](Self::f64_array_set): overwrite `data[index]`
    /// and return `id`. Caller must ensure `index` is in bounds. See the
    /// in-place list methods for the soundness contract.
    pub fn f64_array_set_in_place(&mut self, id: F64ArrayId, index: usize, val: f64) -> F64ArrayId {
        debug_assert!(
            self.f64_arrays.is_live(id.raw()),
            "in-place set on a dead f64 array"
        );
        if self.f64_arrays.is_shared(id.raw()) {
            return self.f64_array_set(id, index, val);
        }
        self.f64_arrays.get_mut(id.raw())[index] = val;
        id
    }

    /// In-place [`f64_array_swap`](Self::f64_array_swap): swap elements `i` and
    /// `j` and return `id`. Caller must ensure both are in bounds.
    pub fn f64_array_swap_in_place(&mut self, id: F64ArrayId, i: usize, j: usize) -> F64ArrayId {
        debug_assert!(
            self.f64_arrays.is_live(id.raw()),
            "in-place swap on a dead f64 array"
        );
        if self.f64_arrays.is_shared(id.raw()) {
            return self.f64_array_swap(id, i, j);
        }
        self.f64_arrays.get_mut(id.raw()).swap(i, j);
        id
    }

    // --- Map allocation ---

    pub fn alloc_map(&mut self, entries: RecordMap) -> MapId {
        self.alloc_map_tagged(entries, None)
    }

    /// Allocate a record tagged as an instance of the class interned at
    /// `class`. The entry table is an ordinary record; only the tag differs.
    /// See [`MapObj`].
    pub fn alloc_class_instance(
        &mut self,
        entries: RecordMap,
        class: StringId,
    ) -> MapId {
        self.alloc_map_tagged(entries, Some(class))
    }

    fn alloc_map_tagged(
        &mut self,
        entries: RecordMap,
        class: Option<StringId>,
    ) -> MapId {
        self.tick_alloc(AllocKind::Map, map_entries_bytes(&entries));
        MapId::from_raw(self.maps.alloc(MapObj { entries, class }))
    }

    pub fn get_map(&self, id: MapId) -> &RecordMap {
        &self.maps.get(id.raw()).entries
    }

    /// The interned class name tagging `id`, or `None` for a plain record.
    pub fn map_class(&self, id: MapId) -> Option<StringId> {
        self.maps.get(id.raw()).class
    }

    /// The class name tagging `id` as a string, or `None` for a plain record.
    /// The borrow is of the heap's own string storage — no allocation.
    pub fn map_class_name(&self, id: MapId) -> Option<&str> {
        self.map_class(id).map(|s| self.get_string(s))
    }

    /// Return a new map equal to `id` with `key` set to `val`. `id` is
    /// unchanged (value semantics).
    pub fn map_set<K: crate::record::IntoKey>(&mut self, id: MapId, key: K, val: Value) -> MapId {
        let class = self.maps.get(id.raw()).class;
        let mut entries = self.maps.get(id.raw()).entries.clone();
        self.dup_stats
            .record(DupKind::Map, || map_entries_bytes(&entries));
        entries.insert(key, val);
        self.alloc_map_tagged(entries, class)
    }

    /// Return a new map equal to `id` with `key` removed. `id` is unchanged
    /// (value semantics). Insertion order of the remaining keys is preserved.
    /// Removing an absent key returns an equivalent new map.
    pub fn map_remove(&mut self, id: MapId, key: &str) -> MapId {
        let class = self.maps.get(id.raw()).class;
        let mut entries = self.maps.get(id.raw()).entries.clone();
        self.dup_stats
            .record(DupKind::Map, || map_entries_bytes(&entries));
        entries.shift_remove(key);
        self.alloc_map_tagged(entries, class)
    }

    /// In-place [`map_set`](Self::map_set): insert/overwrite `key` in `id`'s
    /// entry table and return `id`. See the in-place list methods for the
    /// soundness contract.
    pub fn map_set_in_place<K: crate::record::IntoKey>(
        &mut self,
        id: MapId,
        key: K,
        val: Value,
    ) -> MapId {
        debug_assert!(
            self.maps.is_live(id.raw()),
            "in-place set on a dead map"
        );
        if self.maps.is_shared(id.raw()) {
            return self.map_set(id, key, val);
        }
        self.maps.get_mut(id.raw()).entries.insert(key, val);
        id
    }

    /// In-place [`map_remove`](Self::map_remove): shift-remove `key` from `id`
    /// (preserving order of the rest) and return `id`. A no-op for an absent key.
    pub fn map_remove_in_place(&mut self, id: MapId, key: &str) -> MapId {
        debug_assert!(
            self.maps.is_live(id.raw()),
            "in-place remove on a dead map"
        );
        if self.maps.is_shared(id.raw()) {
            return self.map_remove(id, key);
        }
        self.maps.get_mut(id.raw()).entries.shift_remove(key);
        id
    }

    // --- `map` (Dict) allocation ---

    pub fn alloc_dict(&mut self, entries: DictEntries) -> DictId {
        self.tick_alloc(AllocKind::Map, entries.payload_bytes());
        DictId::from_raw(self.dicts.alloc(entries))
    }

    pub fn get_dict(&self, id: DictId) -> &DictEntries {
        self.dicts.get(id.raw())
    }

    /// [`get_dict`](Self::get_dict) for a weak id: `None` once collected.
    pub fn try_get_dict(&self, id: DictId) -> Option<&DictEntries> {
        self.dicts.try_get(id.raw())
    }

    /// Build a map from `(key, value)` pairs, in order; a repeated key keeps
    /// its first position and its last value. Errors on an unhashable key.
    pub fn dict_from_pairs(
        &mut self,
        pairs: impl IntoIterator<Item = (Value, Value)>,
    ) -> Result<DictId, String> {
        let pairs = pairs.into_iter();
        let mut entries = DictEntries::with_capacity(pairs.size_hint().0);
        for (k, v) in pairs {
            let hash = crate::dict::key_hash(k, self)?;
            let pos = entries.find(hash, &k, self);
            entries.put(hash, pos, k, v);
        }
        Ok(self.alloc_dict(entries))
    }

    /// The value stored under `key`, or `None` when there is none. Errors on an
    /// unhashable key (which could not have been stored).
    pub fn dict_get(&self, id: DictId, key: Value) -> Result<Option<Value>, String> {
        let hash = crate::dict::key_hash(key, self)?;
        let d = self.dicts.get(id.raw());
        Ok(d.find(hash, &key, self).map(|p| d.entry_at(p).1))
    }

    /// Return a new map equal to `id` with `key` set to `val`. `id` is
    /// unchanged (value semantics).
    pub fn dict_set(&mut self, id: DictId, key: Value, val: Value) -> Result<DictId, String> {
        let hash = crate::dict::key_hash(key, self)?;
        let pos = self.dicts.get(id.raw()).find(hash, &key, self);
        let mut entries = self.dicts.get(id.raw()).clone();
        self.dup_stats.record(DupKind::Map, || entries.payload_bytes());
        entries.put(hash, pos, key, val);
        Ok(self.alloc_dict(entries))
    }

    /// Return a new map equal to `id` without `key`. `id` is unchanged;
    /// removing an absent key returns an equal new map.
    pub fn dict_remove(&mut self, id: DictId, key: Value) -> Result<DictId, String> {
        let hash = crate::dict::key_hash(key, self)?;
        let pos = self.dicts.get(id.raw()).find(hash, &key, self);
        let mut entries = self.dicts.get(id.raw()).clone();
        self.dup_stats.record(DupKind::Map, || entries.payload_bytes());
        if let Some(p) = pos {
            entries.remove_at(hash, p);
        }
        Ok(self.alloc_dict(entries))
    }

    /// In-place [`dict_set`](Self::dict_set). See the in-place list methods
    /// for the soundness contract.
    pub fn dict_set_in_place(
        &mut self,
        id: DictId,
        key: Value,
        val: Value,
    ) -> Result<DictId, String> {
        debug_assert!(self.dicts.is_live(id.raw()), "in-place set on a dead map");
        if self.dicts.is_shared(id.raw()) {
            return self.dict_set(id, key, val);
        }
        let hash = crate::dict::key_hash(key, self)?;
        let pos = self.dicts.get(id.raw()).find(hash, &key, self);
        self.dicts.get_mut(id.raw()).put(hash, pos, key, val);
        Ok(id)
    }

    /// In-place [`dict_remove`](Self::dict_remove).
    pub fn dict_remove_in_place(&mut self, id: DictId, key: Value) -> Result<DictId, String> {
        debug_assert!(self.dicts.is_live(id.raw()), "in-place remove on a dead map");
        if self.dicts.is_shared(id.raw()) {
            return self.dict_remove(id, key);
        }
        let hash = crate::dict::key_hash(key, self)?;
        if let Some(p) = self.dicts.get(id.raw()).find(hash, &key, self) {
            self.dicts.get_mut(id.raw()).remove_at(hash, p);
        }
        Ok(id)
    }

    // --- Element allocation ---

    pub fn alloc_element(&mut self, tag: StringId, props: MapId, children: ListId) -> ElementId {
        // Three `Copy` ids: no backing store of its own beyond the slot.
        self.tick_alloc(AllocKind::Element, 0);
        ElementId::from_raw(self.elements.alloc(ElementPayload {
            tag,
            props,
            children,
        }))
    }

    pub fn get_element_tag(&self, id: ElementId) -> StringId {
        self.elements.get(id.raw()).tag
    }

    pub fn get_element_props(&self, id: ElementId) -> MapId {
        self.elements.get(id.raw()).props
    }

    pub fn get_element_children(&self, id: ElementId) -> ListId {
        self.elements.get(id.raw()).children
    }

    // --- Speculative calls (`speculate`) ---

    /// Begin a speculative call: from now until
    /// [`end_speculation`](Self::end_speculation), the in-place operations
    /// copy every container (and the VM treats every cell) allocated before
    /// this point as shared, so the call can build and edit its own values in
    /// place while nothing the live program holds changes under it. Each call
    /// gets an epoch of its own, process-wide and never 0, so an object one
    /// call made is old to the next.
    pub fn begin_speculation(&mut self) {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
        let mut epoch = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if epoch == 0 {
            epoch = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        self.set_epoch(epoch);
    }

    /// End the speculative call [`begin_speculation`](Self::begin_speculation)
    /// began: allocations are ordinary again, and so are the in-place rules.
    pub fn end_speculation(&mut self) {
        self.set_epoch(0);
    }

    /// [`begin_speculation`](Self::begin_speculation) for a call that may run
    /// inside another one (a memo trial inside a trial). Returns what
    /// [`end_nested_speculation`](Self::end_nested_speculation) puts back.
    pub(crate) fn begin_nested_speculation(&mut self) -> u32 {
        let outer = self.cells.epoch;
        self.begin_speculation();
        outer
    }

    pub(crate) fn end_nested_speculation(&mut self, outer: u32) {
        self.set_epoch(outer);
    }

    fn set_epoch(&mut self, epoch: u32) {
        self.lists.epoch = epoch;
        self.f64_arrays.epoch = epoch;
        self.maps.epoch = epoch;
        self.dicts.epoch = epoch;
        self.cells.epoch = epoch;
    }

    /// Whether `id` is a cell the running speculative call created (false
    /// outside one): a write to it needs no undo, since nothing outside the
    /// call can reach it once the call is over.
    pub fn cell_born_in_speculation(&self, id: CellId) -> bool {
        self.cells.born_in_epoch(id.raw())
    }

    // --- Cell allocation (`var` bindings) ---

    /// Allocate a cell holding `init`. The returned id is the *identity* a
    /// `var` binding carries: capturing it in a closure shares the box, and
    /// [`cell_write`](Self::cell_write) is visible through every copy of the id.
    pub fn alloc_cell(&mut self, init: Value) -> CellId {
        // One `Copy` Value: no backing store of its own beyond the slot.
        self.tick_alloc(AllocKind::Cell, 0);
        CellId::from_raw(self.cells.alloc(CellSlot {
            value: init,
            ..CellSlot::default()
        }))
    }

    /// Look at a cell's current contents without taking a reference to them:
    /// for a caller that compares, hashes or formats the value and lets it go,
    /// or that reads an element out of it straight away. A caller that keeps
    /// the value (a register that outlives the read, a record, a host) wants
    /// [`cell_read_shared`](Self::cell_read_shared) instead.
    pub fn cell_read(&self, id: CellId) -> Value {
        self.cells.get(id.raw()).value
    }

    /// Read a cell's contents *to keep*: the value now has a holder besides
    /// the cell, so the cell stops owning it and the next write through
    /// [`cell_take`](Self::cell_take) copies instead of mutating.
    pub fn cell_read_shared(&mut self, id: CellId) -> Value {
        let slot = self.cells.get_mut(id.raw());
        slot.owned = false;
        slot.value
    }

    /// Overwrite a cell's contents in place, keeping its id. `val` came from
    /// somewhere that may still hold it, so the cell does not own it.
    pub fn cell_write(&mut self, id: CellId, val: Value) {
        debug_assert!(self.cells.is_live(id.raw()), "write to a collected cell");
        let slot = self.cells.get_mut(id.raw());
        slot.value = val;
        slot.owned = false;
    }

    // --- In-place writes through a cell ---
    //
    // `set xs[i] = v` is a read of the cell, a mutation of what it held, and a
    // write of the result back. When the cell is the only holder of its
    // container the three can share one backing store, and whether it is the
    // only holder is tracked here, per cell, at run time: a write from a
    // function cannot be proven unique statically, because the cell is shared
    // with every other function that captured it.
    //
    // The invariant: **while `owned` is set, the container the cell holds (its
    // top level, not what it contains) is referenced by the cell alone**, bar
    // registers that are never read again and the two late readers that check
    // [`cell_mutations`](Self::cell_mutations) first. `cell_put` establishes
    // it, `cell_take` relies on it, and every way of handing the contents out
    // to keep (`cell_read_shared`) or of storing a value someone else may hold
    // (`cell_write`) clears it. See `backend::bytecode::cells` for the
    // lowering that pairs the calls up.

    /// Begin an in-place write: the cell's container, exclusively. If the cell
    /// owns it, that is the container itself (and the mutation counter moves,
    /// since its contents are about to change under the same id); otherwise it
    /// is a fresh shallow copy, which is what clone-and-alloc would have made.
    /// A non-container value is returned as is — nothing mutates one in place.
    pub fn cell_take(&mut self, id: CellId) -> Value {
        let slot = self.cells.get_mut(id.raw());
        let value = slot.value;
        if slot.owned {
            // Only a container can change under its id; a scalar the cell
            // "owns" is simply replaced by the put.
            if matches!(
                value,
                Value::List(_) | Value::F64Array(_) | Value::Map(_) | Value::Dict(_)
            ) {
                slot.mutations += 1;
            }
            return value;
        }
        match value {
            Value::List(l) => {
                let elements = self.lists.get(l.raw()).clone();
                self.dup_stats
                    .record(DupKind::List, || value_slice_bytes(elements.len()));
                Value::List(self.alloc_list(elements))
            }
            Value::F64Array(a) => {
                let data = self.f64_arrays.get(a.raw()).clone();
                self.dup_stats.record(DupKind::F64Array, || {
                    (data.len() * std::mem::size_of::<f64>()) as u64
                });
                Value::F64Array(self.alloc_f64_array(data))
            }
            Value::Map(m) => {
                let class = self.maps.get(m.raw()).class;
                let entries = self.maps.get(m.raw()).entries.clone();
                self.dup_stats
                    .record(DupKind::Map, || map_entries_bytes(&entries));
                Value::Map(self.alloc_map_tagged(entries, class))
            }
            Value::Dict(d) => {
                let entries = self.dicts.get(d.raw()).clone();
                self.dup_stats.record(DupKind::Map, || entries.payload_bytes());
                Value::Dict(self.alloc_dict(entries))
            }
            other => other,
        }
    }

    /// Finish an in-place write: store the mutated container back. `owned`
    /// says whether the cell is now its only holder, which is the case unless
    /// the write's value is also handed to the code around it.
    pub fn cell_put(&mut self, id: CellId, val: Value, owned: bool) {
        debug_assert!(self.cells.is_live(id.raw()), "write to a collected cell");
        let slot = self.cells.get_mut(id.raw());
        slot.value = val;
        slot.owned = owned;
    }

    /// How many times this cell's container has been mutated under its id. A
    /// holder that kept the contents without clearing ownership (a memo
    /// record's read, the run-start snapshot of a `state var`) compares this
    /// before trusting what it kept: an unchanged count means the value it
    /// holds is still the value it read.
    pub fn cell_mutations(&self, id: CellId) -> u64 {
        self.cells.get(id.raw()).mutations
    }

    /// Ask for a fingerprint of this cell's contents as they are just before
    /// the next in-place mutation. A holder that kept the contents across a
    /// run (the frame gate's run-start snapshot) cannot compare them
    /// afterwards if they were edited under it; with this it can still say
    /// whether the edits changed anything. Re-arming discards an old answer.
    pub fn cell_watch(&mut self, id: CellId) {
        self.cells.get_mut(id.raw()).watch = CellWatch::On;
    }

    /// Whether the next [`cell_take`](Self::cell_take) will mutate a watched
    /// container that has no fingerprint yet — the moment to take one.
    #[inline]
    pub fn cell_wants_fingerprint(&self, id: CellId) -> bool {
        let slot = self.cells.get(id.raw());
        slot.owned && matches!(slot.watch, CellWatch::On)
    }

    /// Record `fingerprint` as that of the cell's current contents, which are
    /// about to be mutated in place (`None` if they cannot be fingerprinted).
    pub fn cell_note_fingerprint(&mut self, id: CellId, fingerprint: Option<u64>) {
        let slot = self.cells.get_mut(id.raw());
        slot.watch = CellWatch::Before {
            of: slot.value,
            fingerprint,
        };
    }

    /// The container first mutated in place since [`cell_watch`](Self::cell_watch)
    /// and the fingerprint of what it held just before, if that has happened.
    pub fn cell_fingerprint_before(&self, id: CellId) -> Option<(Value, Option<u64>)> {
        match self.cells.get(id.raw()).watch {
            CellWatch::Before { of, fingerprint } => Some((of, fingerprint)),
            _ => None,
        }
    }

    /// Whether the cell is the only holder of its container (tests).
    pub fn cell_owns_contents(&self, id: CellId) -> bool {
        self.cells.get(id.raw()).owned
    }
}

impl Default for Heap {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests;

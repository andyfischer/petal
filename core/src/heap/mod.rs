//! Heap - Garbage-collected storage for strings, lists, and maps.
//!
//! See docs/dev/Architecture.md for the surrounding runtime design.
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
    /// A `vec3` lives on the heap only because three `f64`s do not fit in
    /// [`Value`]'s 16-byte payload (`vec2`'s two do, so it stays inline). The
    /// payload is a fixed `[f64; 3]` stored directly in the slab slot, so an
    /// allocation is a free-list pop with no `malloc`, and a vec3 is immutable
    /// like every other heap object. See docs/dev/vec3.md.
    pub struct Vec3Id;
}

generational_id! {
    /// Opaque handle to a heap-allocated **vec2**: two `f64`s in the heap's
    /// pair slab, immutable like a vec3. Boxed so that a `Value` fits in 16
    /// bytes; see docs/dev/vec3.md.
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
    /// docs/syntax/var.md (Containment).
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

/// One slab slot: a payload plus its GC bits and generation. `gc_mark` is the
/// mark-and-sweep reachability flag (cleared each sweep); `alive` is false for a
/// reclaimed slot sitting on the free list.
#[derive(Clone)]
pub(crate) struct Slot<T> {
    data: T,
    /// Generation of the object currently (or most recently) in this slot. An
    /// id is live iff `alive` and its generation equals this.
    generation: u32,
    /// Highest generation ever issued for this slot. Usually equal to
    /// `generation`; it runs ahead when [`Slab::inherit_generations`] merges in
    /// another timeline's history, so the next reuse still issues a generation
    /// neither timeline has handed out.
    high_water: u32,
    gc_mark: bool,
    alive: bool,
    /// A *permanent* object ([`Heap::freeze`]): never swept, and never traced
    /// by the marker (everything it references is permanent too, so a
    /// collection skips the whole frozen graph). Cleared when the slot is
    /// reused, which cannot happen while it is set.
    permanent: bool,
    /// An *immutable* object ([`Heap::mark_immutable`]): a static-value slot
    /// holds it across runs, so the in-place operations copy it instead of
    /// editing it. Unlike `permanent` this changes nothing about collection:
    /// the object is traced and swept like any other, and is released when
    /// its last holder lets go. Cleared when the slot is reused.
    immutable: bool,
    /// The [`Slab::epoch`] the object was allocated in: the speculative call
    /// (`speculate`) that made it, or 0 for an ordinary allocation. While a
    /// speculative call runs, only an object born in its epoch may be edited
    /// in place ([`Slab::is_shared`]); everything older is the live program's
    /// and is copied instead, so nothing the call does reaches it.
    born: u32,
}

/// A generic slot store with an index free list. Backs each of the heap's object
/// kinds, and the closure table's.
///
/// Ids are generational ([`RawId`]): a reclaimed slot is reused, but reuse bumps
/// its generation, so an id minted before the reuse no longer matches. That
/// makes stale ids detectable ([`is_live`](Self::is_live)) and never equal to a
/// live one. It does *not* make dereferencing them safe for free: in release
/// builds [`get`](Self::get) does not check. An id held across a collection
/// must either be a GC root (strong) or be checked with `is_live` before every
/// dereference (weak).
#[derive(Clone)]
pub(crate) struct Slab<T> {
    slots: Vec<Slot<T>>,
    free: Vec<u32>,
    /// An index over [`Slot::permanent`]: bit `i % 64` of word `i / 64` is set
    /// iff slot `i` is permanent. The sweep and the budget walk read a word
    /// here before touching its 64 slots and skip the permanent ones without
    /// loading them, which is what makes a collection's cost independent of
    /// how much frozen data the heap holds. May be shorter than
    /// `slots.len() / 64`: a missing word reads as zero.
    permanent_bits: Vec<u64>,
    /// How many slots are permanent (the number of set bits above).
    permanent_count: usize,
    /// The speculative call allocations are made under (`speculate`, see
    /// [`Heap::begin_speculation`]); 0 outside one. Stamped onto each new
    /// slot as [`Slot::born`].
    epoch: u32,
}

/// Call `f(index, slot)` for every slot that is not permanent, in index order,
/// skipping the permanent ones a word of `permanent_bits` at a time.
macro_rules! for_each_unfrozen_slot {
    ($chunks:expr, $bits:expr, |$i:ident, $slot:ident| $body:block) => {
        for (word, chunk) in $chunks.enumerate() {
            let frozen = $bits.get(word).copied().unwrap_or(0);
            if frozen == 0 {
                for (offset, $slot) in chunk.into_iter().enumerate() {
                    let $i = word * 64 + offset;
                    $body
                }
            } else if frozen != u64::MAX {
                let mut chunk = chunk.into_iter();
                let mut next = 0usize;
                let mut rest = !frozen;
                while rest != 0 {
                    let offset = rest.trailing_zeros() as usize;
                    rest &= rest - 1;
                    // `nth` consumes up to and including the slot at `offset`;
                    // past the end of a short last chunk it yields nothing.
                    let Some($slot) = chunk.nth(offset - next) else { break };
                    next = offset + 1;
                    let $i = word * 64 + offset;
                    $body
                }
            }
        }
    };
}

impl<T> Slab<T> {
    pub(crate) fn new() -> Self {
        Slab {
            slots: Vec::new(),
            free: Vec::new(),
            permanent_bits: Vec::new(),
            permanent_count: 0,
            epoch: 0,
        }
    }

    /// Allocate `data` into a reused free slot or a fresh one; return its id.
    ///
    /// A reused slot's generation advances past its high-water mark. A slot
    /// whose high-water mark has reached `u32::MAX` is *retired*: it is kept
    /// off the free list for good rather than wrapped, so the no-aliasing
    /// guarantee is unconditional.
    #[inline]
    pub(crate) fn alloc(&mut self, data: T) -> RawId {
        if let Some(idx) = self.free.pop() {
            let slot = &mut self.slots[idx as usize];
            // Exhausted slots never reach the free list (`sweep_with` and
            // `inherit_generations` keep them off it), so this cannot wrap.
            debug_assert!(slot.high_water < u32::MAX, "retired slot on the free list");
            let generation = slot.high_water + 1;
            slot.data = data;
            slot.generation = generation;
            slot.high_water = generation;
            slot.gc_mark = false;
            slot.alive = true;
            slot.permanent = false;
            slot.immutable = false;
            slot.born = self.epoch;
            return RawId {
                index: idx,
                generation,
            };
        }
        let idx = self.slots.len() as u32;
        self.slots.push(Slot {
            data,
            generation: 0,
            high_water: 0,
            gc_mark: false,
            alive: true,
            permanent: false,
            immutable: false,
            born: self.epoch,
        });
        RawId {
            index: idx,
            generation: 0,
        }
    }

    /// How many slots exist, live or free — what a collection has to walk.
    pub(crate) fn slot_count(&self) -> usize {
        self.slots.len()
    }

    /// How many slots are live (allocated and not yet reclaimed). Counted
    /// directly rather than as `slots - free`: a slot is free the moment it is
    /// reclaimed, whether or not it is currently on the list.
    pub(crate) fn live_count(&self) -> usize {
        self.slots.iter().filter(|s| s.alive).count()
    }

    /// Whether `id` still names the object in its slot: the slot is allocated
    /// and has not been reclaimed-and-reused since `id` was minted.
    #[inline]
    pub(crate) fn is_live(&self, id: RawId) -> bool {
        self.slots
            .get(id.index as usize)
            .is_some_and(|slot| slot.alive && slot.generation == id.generation)
    }

    /// Whether `id` is a live permanent object ([`Heap::freeze`]).
    #[inline]
    pub(crate) fn is_permanent(&self, id: RawId) -> bool {
        self.slots
            .get(id.index as usize)
            .is_some_and(|slot| slot.alive && slot.generation == id.generation && slot.permanent)
    }

    /// Whether an in-place operation has to copy `id` instead of editing it:
    /// the object is permanent ([`Heap::freeze`]) or immutable
    /// ([`Heap::mark_immutable`]), or a speculative call is running and the
    /// object is older than it ([`Heap::begin_speculation`]).
    #[inline]
    pub(crate) fn is_shared(&self, id: RawId) -> bool {
        self.slots.get(id.index as usize).is_some_and(|slot| {
            slot.alive
                && slot.generation == id.generation
                && (slot.permanent || slot.immutable || (self.epoch != 0 && slot.born != self.epoch))
        })
    }

    /// Whether `id` was allocated by the speculative call running now.
    #[inline]
    pub(crate) fn born_in_epoch(&self, id: RawId) -> bool {
        self.epoch != 0
            && self
                .slots
                .get(id.index as usize)
                .is_some_and(|slot| slot.alive && slot.generation == id.generation && slot.born == self.epoch)
    }

    /// Whether `id` is a live immutable object ([`Heap::mark_immutable`]).
    pub(crate) fn is_immutable(&self, id: RawId) -> bool {
        self.slots
            .get(id.index as usize)
            .is_some_and(|slot| slot.alive && slot.generation == id.generation && slot.immutable)
    }

    /// Marking immutable, pass 1: visit `id` unless it is dead, already
    /// visited (the mark bit is borrowed as the visited flag, as freezing
    /// does), or already immutable or permanent. Returns true when newly
    /// visited.
    fn visit_for_immutable(&mut self, id: RawId) -> bool {
        let slot = &mut self.slots[id.index as usize];
        if slot.alive
            && slot.generation == id.generation
            && !slot.gc_mark
            && !slot.permanent
            && !slot.immutable
        {
            slot.gc_mark = true;
            true
        } else {
            false
        }
    }

    /// Marking immutable, pass 2: clear the visited flag and, when
    /// `immutable`, set the bit.
    fn finish_immutable(&mut self, id: RawId, immutable: bool) {
        let slot = &mut self.slots[id.index as usize];
        slot.gc_mark = false;
        slot.immutable |= immutable;
    }

    /// Freezing, pass 1: visit `id` unless it is dead, already visited (its
    /// `gc_mark` is borrowed as the visited flag between collections) or
    /// already permanent. Returns true when newly visited.
    fn visit_for_freeze(&mut self, id: RawId) -> bool {
        let slot = &mut self.slots[id.index as usize];
        if slot.alive && slot.generation == id.generation && !slot.gc_mark && !slot.permanent {
            slot.gc_mark = true;
            true
        } else {
            false
        }
    }

    /// Freezing, pass 2: clear the visited flag and, when `permanent`, make
    /// the object permanent.
    fn finish_freeze(&mut self, id: RawId, permanent: bool) {
        let index = id.index as usize;
        let slot = &mut self.slots[index];
        slot.gc_mark = false;
        if permanent && !slot.permanent {
            slot.permanent = true;
            let word = index / 64;
            if self.permanent_bits.len() <= word {
                self.permanent_bits.resize(word + 1, 0);
            }
            self.permanent_bits[word] |= 1u64 << (index % 64);
            self.permanent_count += 1;
        }
    }

    /// Make the live object `id` permanent, outside a freeze walk. Unlike
    /// [`finish_freeze`](Self::finish_freeze) it leaves the mark bit alone,
    /// so it is safe whatever a collection is doing.
    fn make_permanent(&mut self, id: RawId) {
        let index = id.index as usize;
        let slot = &mut self.slots[index];
        debug_assert!(slot.alive && slot.generation == id.generation, "stale id made permanent");
        if !slot.permanent {
            slot.permanent = true;
            let word = index / 64;
            if self.permanent_bits.len() <= word {
                self.permanent_bits.resize(word + 1, 0);
            }
            self.permanent_bits[word] |= 1u64 << (index % 64);
            self.permanent_count += 1;
        }
    }

    /// How many slots hold permanent objects. O(1).
    pub(crate) fn permanent_count(&self) -> usize {
        self.permanent_count
    }

    /// `f` on every slot that is not permanent (live or free), without
    /// loading the permanent ones.
    fn for_each_unfrozen(&self, mut f: impl FnMut(&Slot<T>)) {
        for_each_unfrozen_slot!(self.slots.chunks(64), self.permanent_bits, |_i, slot| {
            f(slot);
        });
    }

    /// The payload `id` names, or `None` if it has been collected. For holders
    /// of weak ids.
    pub(crate) fn try_get(&self, id: RawId) -> Option<&T> {
        let slot = self.slots.get(id.index as usize)?;
        (slot.alive && slot.generation == id.generation).then_some(&slot.data)
    }

    /// The payload `id` names. `id` must be live — a strong (rooted) id, or a
    /// weak one already checked with [`is_live`](Self::is_live). Checked in
    /// debug builds only; the release hot path is a bounds check.
    #[inline]
    pub(crate) fn get(&self, id: RawId) -> &T {
        let slot = &self.slots[id.index as usize];
        debug_assert!(
            slot.alive && slot.generation == id.generation,
            "stale heap id {id:?} (slot alive: {}, generation {})",
            slot.alive,
            slot.generation
        );
        &slot.data
    }

    #[inline]
    pub(crate) fn get_mut(&mut self, id: RawId) -> &mut T {
        let slot = &mut self.slots[id.index as usize];
        debug_assert!(
            slot.alive && slot.generation == id.generation,
            "stale heap id {id:?} (slot alive: {}, generation {})",
            slot.alive,
            slot.generation
        );
        &mut slot.data
    }

    /// Mark `id` live. Returns true iff it was newly marked (live and not
    /// already marked) — the caller then recurses into the payload's children.
    /// A stale id marks nothing: it must not resurrect the slot's new occupant.
    pub(crate) fn mark(&mut self, id: RawId) -> bool {
        let slot = &mut self.slots[id.index as usize];
        // A permanent object is live by definition and so is everything it
        // references: no need to look inside.
        if slot.alive && slot.generation == id.generation && !slot.gc_mark && !slot.permanent {
            slot.gc_mark = true;
            true
        } else {
            false
        }
    }

    /// Sweep: reclaim every unmarked-live slot (flip alive off, run `on_reclaim`
    /// on its id and payload to release backing memory / side-table entries,
    /// push to the free list); clear the mark on every surviving slot. Rebuilds
    /// `free` from *every* dead slot, not just this cycle's — a slot reclaimed
    /// by an earlier sweep and not yet reused is still free, and dropping it
    /// from the list would orphan it for the rest of the run (the slot vector
    /// would then grow monotonically no matter how much was collected). Retired
    /// slots (see [`alloc`](Self::alloc)) stay off the list.
    ///
    /// Generations do not change here: bumping happens at reuse, and a
    /// swept-but-unreused slot already fails `is_live` through `alive`.
    ///
    /// `on_reclaim` must *release* the payload's heap allocation, not merely
    /// empty it: `Vec::clear()` keeps the buffer, so a swept 160 KB array would
    /// sit on the free list still holding its 160 KB. That memory can never be
    /// reused for anything either, because [`alloc`](Self::alloc) overwrites
    /// `slot.data` wholesale (dropping whatever buffer was there). Assign a
    /// fresh empty value (`*v = Vec::new()`) instead.
    pub(crate) fn sweep_with(&mut self, mut on_reclaim: impl FnMut(RawId, &mut T)) {
        self.free.clear();
        let free = &mut self.free;
        // Permanent slots are skipped unread: they are live, never marked
        // (`mark` and `visit_for_freeze` both leave their mark bit clear) and
        // never free, so there is nothing to reset, reclaim or list.
        for_each_unfrozen_slot!(self.slots.chunks_mut(64), self.permanent_bits, |i, slot| {
            debug_assert!(!slot.permanent, "permanent slot {i} missing from the index");
            if slot.alive {
                if slot.gc_mark {
                    slot.gc_mark = false;
                    continue;
                }
                slot.alive = false;
                let id = RawId {
                    index: i as u32,
                    generation: slot.generation,
                };
                on_reclaim(id, &mut slot.data);
            }
            // Dead now or from an earlier sweep and never reused: free, unless
            // its generations are exhausted.
            if slot.high_water != u32::MAX {
                free.push(i as u32);
            }
        });
    }

    /// Reclaim every slot, keeping the generation history — the difference
    /// from replacing the slab with [`Slab::new`], which would let a fresh
    /// allocation reissue an id some holder still has.
    pub(crate) fn clear_with(&mut self, on_reclaim: impl FnMut(RawId, &mut T)) {
        for slot in &mut self.slots {
            slot.gc_mark = false;
            // Clearing reclaims frozen objects too: the store is going away.
            slot.permanent = false;
            slot.immutable = false;
        }
        self.permanent_bits.clear();
        self.permanent_count = 0;
        self.sweep_with(on_reclaim);
    }

    /// Raise every slot's high-water mark to at least `other`'s, extending with
    /// dead slots (payload from `filler`) where `other` has more. Live objects
    /// keep their current generations, but no future reuse will issue a
    /// generation either slab has already handed out.
    ///
    /// Used when this slab *replaces* `other` under the same owner (restoring a
    /// snapshot over a live execution): ids a host kept from `other` must not
    /// come back to life when the restored slab reuses their slots.
    pub(crate) fn inherit_generations(&mut self, other: &Slab<T>, mut filler: impl FnMut() -> T) {
        let mut extra = Vec::new();
        for (i, theirs) in other.slots.iter().enumerate() {
            match self.slots.get_mut(i) {
                Some(slot) => slot.high_water = slot.high_water.max(theirs.high_water),
                None => {
                    self.slots.push(Slot {
                        data: filler(),
                        generation: theirs.high_water,
                        high_water: theirs.high_water,
                        gc_mark: false,
                        alive: false,
                        permanent: false,
                        immutable: false,
                        born: 0,
                    });
                    if theirs.high_water != u32::MAX {
                        extra.push(i as u32);
                    }
                }
            }
        }
        // Put the new dead slots at the bottom of the free list, so the
        // restored slab keeps reusing slots in the order the snapshot would.
        if !extra.is_empty() {
            extra.reverse();
            extra.extend(self.free.iter().copied());
            self.free = extra;
        }
        self.free.retain(|&i| self.slots[i as usize].high_water != u32::MAX);
    }
}

/// Strings longer than this many bytes are not interned. Interning hashes the
/// whole string (and compares it on a hit), which pays for
/// itself on the short strings a program repeats (field names, labels, single
/// characters) and is pure overhead on a long one that is almost never built
/// twice: a loop growing a buffer with `out = out ++ piece` would hash and
/// copy every intermediate. Nothing depends on a long string being interned —
/// equality compares content whenever two ids differ (`value::values_equal`).
pub const INTERN_MAX_LEN: usize = 512;

/// A heap string and its length in code points.
///
/// Strings are stored as UTF-8, but `len`, `slice`, `s[i]` and `index_of`
/// count **code points**. Keeping the count beside the text makes `len` O(1)
/// for every string and tells an ASCII string (`chars == text.len()`) from one
/// that needs a walk: on ASCII a code-point index *is* the byte offset.
#[derive(Clone, Default)]
struct StrObj {
    text: Text,
    chars: usize,
}

impl StrObj {
    fn new(text: Text) -> Self {
        let chars = count_chars(&text);
        StrObj { text, chars }
    }
}

/// Bytes of text a [`Text`] holds in place, without an allocation. Chosen so
/// that a `Text` is the size of the `String` it replaces (24 bytes): most
/// strings a program builds at run time (`str(i)`, keys, labels, single
/// characters) fit, and cost no `malloc` at all.
const INLINE_TEXT: usize = 22;

/// The UTF-8 text of a heap string. Strings are immutable once allocated, so
/// this needs no spare capacity: short text sits inline, and longer text is
/// one exact-size allocation (a `String` would carry its capacity, and often
/// its slack, for the string's whole life).
#[derive(Clone)]
enum Text {
    /// `buf[..len]` is valid UTF-8.
    Inline { len: u8, buf: [u8; INLINE_TEXT] },
    Boxed(Box<str>),
}

const _: () = assert!(std::mem::size_of::<Text>() == 24);

impl Default for Text {
    fn default() -> Self {
        Text::Inline {
            len: 0,
            buf: [0; INLINE_TEXT],
        }
    }
}

impl Text {
    fn from_str(s: &str) -> Self {
        if s.len() <= INLINE_TEXT {
            let mut buf = [0; INLINE_TEXT];
            buf[..s.len()].copy_from_slice(s.as_bytes());
            Text::Inline {
                len: s.len() as u8,
                buf,
            }
        } else {
            Text::Boxed(s.into())
        }
    }

    fn from_string(s: String) -> Self {
        if s.len() <= INLINE_TEXT {
            Text::from_str(&s)
        } else {
            Text::Boxed(s.into_boxed_str())
        }
    }

    /// Bytes allocated outside the slot for this text.
    fn heap_bytes(&self) -> usize {
        match self {
            Text::Inline { .. } => 0,
            Text::Boxed(b) => b.len(),
        }
    }
}

impl std::ops::Deref for Text {
    type Target = str;
    #[inline]
    fn deref(&self) -> &str {
        match self {
            // SAFETY: `Inline` is only built by `from_str`, from the bytes of
            // a `&str` of exactly `len` bytes, so `buf[..len]` is valid UTF-8.
            Text::Inline { len, buf } => unsafe {
                std::str::from_utf8_unchecked(buf.get_unchecked(..*len as usize))
            },
            Text::Boxed(b) => b,
        }
    }
}

/// The intern table's hash of a string's content.
#[inline]
fn text_hash(s: &str) -> u64 {
    use std::hash::Hasher;
    let mut h = crate::fxhash::FxHasher::default();
    h.write(s.as_bytes());
    h.write_usize(s.len());
    h.finish()
}

/// The text in `id`'s slot, live or not (a reclaimed slot holds empty text).
/// What the intern table rehashes with: it must not panic on an entry whose
/// string was reclaimed some way other than the sweep.
fn slot_text(strings: &Slab<StrObj>, id: StringId) -> &str {
    strings
        .slots
        .get(id.raw().index as usize)
        .map_or("", |slot| &slot.data.text)
}

/// Code points in `s`. The ASCII check is a word-at-a-time scan, so the common
/// case costs far less than the copy that produced the string.
fn count_chars(s: &str) -> usize {
    if s.is_ascii() {
        s.len()
    } else {
        s.chars().count()
    }
}

/// Bytes in the UTF-8 sequence that starts with lead byte `b`.
#[inline]
fn utf8_seq_len(b: u8) -> usize {
    if b < 0x80 {
        1
    } else if b < 0xE0 {
        2
    } else if b < 0xF0 {
        3
    } else {
        4
    }
}

/// The last code-point → byte translation done on a non-ASCII string. A
/// scanner asks for neighbouring positions (`s[i]`, then `s[i + 1]`), so the
/// next lookup walks from here instead of from the start of the string: a
/// left-to-right pass over non-ASCII text stays linear overall.
#[derive(Clone, Copy)]
struct CharCursor {
    id: RawId,
    chars: usize,
    bytes: usize,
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
    }

    // --- String allocation ---

    /// The id already interned for this content, if it is still live. A stale
    /// entry (the string was collected) reads as a miss and is overwritten by
    /// the next [`insert_interned`](Self::insert_interned).
    fn interned(&self, s: &str) -> Option<StringId> {
        if s.len() > INTERN_MAX_LEN {
            return None;
        }
        let strings = &self.strings;
        self.intern_table
            .find(text_hash(s), |&id| {
                strings.try_get(id.raw()).is_some_and(|o| &*o.text == s)
            })
            .copied()
    }

    /// Allocate `s` and index it in the intern table (unless it is longer
    /// than [`INTERN_MAX_LEN`]). The caller must have missed
    /// [`interned`](Self::interned) first — this always allocates.
    fn insert_interned(&mut self, text: Text) -> StringId {
        self.tick_alloc(AllocKind::String, text.len() as u64);
        let interned = text.len() <= INTERN_MAX_LEN;
        let hash = if interned { text_hash(&text) } else { 0 };
        let id = StringId::from_raw(self.strings.alloc(StrObj::new(text)));
        if interned {
            let Self {
                strings,
                intern_table,
                ..
            } = self;
            intern_table.insert_unique(hash, id, |&e| text_hash(slot_text(strings, e)));
        }
        id
    }

    /// Intern an owned string. Prefer [`intern_str`](Self::intern_str) when the
    /// content is borrowed: this signature forces the allocation before the
    /// intern table can say whether it was needed.
    pub fn alloc_string(&mut self, s: String) -> StringId {
        match self.interned(&s) {
            Some(id) => id,
            None => self.insert_interned(Text::from_string(s)),
        }
    }

    /// Intern a borrowed string, allocating only on a miss.
    ///
    /// Every `LoadConst` of a string literal, and every builtin that returns
    /// text it already has in hand, goes through here. On a hot loop over
    /// string literals, [`alloc_string`](Self::alloc_string) is a malloc and a
    /// free per instruction for a value the heap already holds; taking `&str`
    /// moves the allocation to the miss path.
    pub fn intern_str(&mut self, s: &str) -> StringId {
        match self.interned(s) {
            Some(id) => id,
            None => self.insert_interned(Text::from_str(s)),
        }
    }

    /// Intern the byte range `start..end` of an existing heap string without
    /// materializing it first. `slice()` over text is the motivating caller:
    /// a scanner walking a string one character at a time asks for substrings
    /// that are, almost without exception, already interned — so the common
    /// case here is a hash lookup with no allocation at all.
    ///
    /// The caller must pass char-boundary offsets (as `slice()` does); an
    /// interior byte offset panics exactly as `&str` indexing would.
    pub fn intern_substring(&mut self, id: StringId, start: usize, end: usize) -> StringId {
        let sub = &self.strings.get(id.raw()).text[start..end];
        match self.interned(sub) {
            Some(existing) => existing,
            // Miss: take ownership, which ends the borrow of `strings`.
            None => {
                let owned = Text::from_str(sub);
                self.insert_interned(owned)
            }
        }
    }

    pub fn get_string(&self, id: StringId) -> &str {
        &self.strings.get(id.raw()).text
    }

    // --- Code-point indexing ---
    //
    // The script-facing string operations (`len`, `slice`, `s[i]`, `index_of`)
    // count code points. These translate between that unit and the UTF-8 byte
    // offsets the storage uses. All of them are O(1) on an ASCII string.

    /// Length of the string in code points. O(1).
    #[inline]
    pub fn string_char_len(&self, id: StringId) -> usize {
        self.strings.get(id.raw()).chars
    }

    /// Whether every code point is one byte, so that a code-point index is
    /// also the byte offset. O(1).
    #[inline]
    pub fn string_is_ascii(&self, id: StringId) -> bool {
        let s = self.strings.get(id.raw());
        s.chars == s.text.len()
    }

    /// Byte offset of code point `index`; an index at or past the end gives
    /// the byte length. O(1) on ASCII. Otherwise a walk from the nearest of
    /// the string's start, its end, and the previous lookup on this string.
    pub fn string_char_to_byte(&mut self, id: StringId, index: usize) -> usize {
        let raw = id.raw();
        let obj = self.strings.get(raw);
        let (count, len) = (obj.chars, obj.text.len());
        if index >= count {
            return len;
        }
        if count == len {
            return index;
        }
        let bytes = obj.text.as_bytes();
        // Nearest known position: the start, the end, or the cursor.
        let (mut at_char, mut at_byte) = (0usize, 0usize);
        if count - index < index {
            (at_char, at_byte) = (count, len);
        }
        if let Some(c) = self.char_cursor
            && c.id == raw
            && c.chars.abs_diff(index) < at_char.abs_diff(index)
        {
            (at_char, at_byte) = (c.chars, c.bytes);
        }
        while at_char < index {
            at_byte += utf8_seq_len(bytes[at_byte]);
            at_char += 1;
        }
        while at_char > index {
            at_byte -= 1;
            // Step over continuation bytes (0b10xx_xxxx) to the lead byte.
            while bytes[at_byte] & 0xC0 == 0x80 {
                at_byte -= 1;
            }
            at_char -= 1;
        }
        self.char_cursor = Some(CharCursor {
            id: raw,
            chars: at_char,
            bytes: at_byte,
        });
        at_byte
    }

    /// The code-point index of byte offset `byte`, which must lie on a
    /// character boundary. O(1) on ASCII, a count of the prefix otherwise.
    pub fn string_byte_to_char(&self, id: StringId, byte: usize) -> usize {
        let obj = self.strings.get(id.raw());
        if obj.chars == obj.text.len() {
            byte
        } else {
            obj.text[..byte].chars().count()
        }
    }

    /// The byte range of code points `start..end` (already clamped to the
    /// length by the caller; an inverted range comes back empty).
    pub fn string_char_range(&mut self, id: StringId, start: usize, end: usize) -> (usize, usize) {
        let a = self.string_char_to_byte(id, start);
        if end <= start {
            return (a, a);
        }
        // Second, so the cursor is left at `end`: a scanner's next read starts
        // where this one stopped.
        let b = self.string_char_to_byte(id, end);
        (a, b)
    }

    /// The one-character string at code point `index`, or `None` past the end.
    pub fn string_char_at(&mut self, id: StringId, index: usize) -> Option<StringId> {
        if index >= self.string_char_len(id) {
            return None;
        }
        let a = self.string_char_to_byte(id, index);
        let b = a + utf8_seq_len(self.get_string(id).as_bytes()[a]);
        Some(self.intern_substring(id, a, b))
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

impl Default for Heap {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests;

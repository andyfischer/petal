//! The generational slot store behind each kind of heap object (and the
//! closure table).

use super::RawId;
#[cfg(doc)]
use super::Heap;

/// One slab slot: a payload plus its GC bits and generation. `gc_mark` is the
/// mark-and-sweep reachability flag (cleared each sweep); `alive` is false for a
/// reclaimed slot sitting on the free list.
#[derive(Clone)]
pub(crate) struct Slot<T> {
    pub(super) data: T,
    /// Generation of the object currently (or most recently) in this slot. An
    /// id is live iff `alive` and its generation equals this.
    pub(super) generation: u32,
    /// Highest generation ever issued for this slot. Usually equal to
    /// `generation`; it runs ahead when [`Slab::inherit_generations`] merges in
    /// another timeline's history, so the next reuse still issues a generation
    /// neither timeline has handed out.
    pub(super) high_water: u32,
    pub(super) gc_mark: bool,
    pub(super) alive: bool,
    /// A *permanent* object ([`Heap::freeze`]): never swept, and never traced
    /// by the marker (everything it references is permanent too, so a
    /// collection skips the whole frozen graph). Cleared when the slot is
    /// reused, which cannot happen while it is set.
    pub(super) permanent: bool,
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
    pub(super) slots: Vec<Slot<T>>,
    pub(super) free: Vec<u32>,
    /// An index over [`Slot::permanent`]: bit `i % 64` of word `i / 64` is set
    /// iff slot `i` is permanent. The sweep and the budget walk read a word
    /// here before touching its 64 slots and skip the permanent ones without
    /// loading them, which is what makes a collection's cost independent of
    /// how much frozen data the heap holds. May be shorter than
    /// `slots.len() / 64`: a missing word reads as zero.
    pub(super) permanent_bits: Vec<u64>,
    /// How many slots are permanent (the number of set bits above).
    permanent_count: usize,
    /// The speculative call allocations are made under (`speculate`, see
    /// [`Heap::begin_speculation`]); 0 outside one. Stamped onto each new
    /// slot as [`Slot::born`].
    pub(super) epoch: u32,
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
    pub(super) fn visit_for_immutable(&mut self, id: RawId) -> bool {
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
    pub(super) fn finish_immutable(&mut self, id: RawId, immutable: bool) {
        let slot = &mut self.slots[id.index as usize];
        slot.gc_mark = false;
        slot.immutable |= immutable;
    }

    /// Freezing, pass 1: visit `id` unless it is dead, already visited (its
    /// `gc_mark` is borrowed as the visited flag between collections) or
    /// already permanent. Returns true when newly visited.
    pub(super) fn visit_for_freeze(&mut self, id: RawId) -> bool {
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
    pub(super) fn finish_freeze(&mut self, id: RawId, permanent: bool) {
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
    pub(super) fn make_permanent(&mut self, id: RawId) {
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
    pub(super) fn for_each_unfrozen(&self, mut f: impl FnMut(&Slot<T>)) {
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

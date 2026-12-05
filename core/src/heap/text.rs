//! Heap strings: how their text is stored, interning, and code-point
//! indexing.

use crate::stats::AllocKind;

use super::slab::Slab;
use super::{Heap, RawId, StringId};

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
pub(super) struct StrObj {
    pub(super) text: Text,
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
pub(super) const INLINE_TEXT: usize = 22;

/// The UTF-8 text of a heap string. Strings are immutable once allocated, so
/// this needs no spare capacity: short text sits inline, and longer text is
/// one exact-size allocation (a `String` would carry its capacity, and often
/// its slack, for the string's whole life).
#[derive(Clone)]
pub(super) enum Text {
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
    pub(super) fn heap_bytes(&self) -> usize {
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
pub(super) fn text_hash(s: &str) -> u64 {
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
pub(super) struct CharCursor {
    id: RawId,
    chars: usize,
    bytes: usize,
}

impl Heap {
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
}

//! Host → script values: the `pb_builder` API.
//!
//! A builder records a plain Rust tree ([`HostValue`]) rather than allocating
//! on the Petal heap directly. Materializing happens only at the moment the
//! value is handed over (bound, passed as call arguments, or returned from a
//! native), so a built value never sits on the heap unrooted where a GC could
//! collect it, and one builder can be reused across VMs.
//!
//! Records a host builds share their shape: a native that returns
//! `{pos, vel, sleeping}` on every call makes records of one
//! `petal::record::Shape` (a [`ShapeCache`] per thread), as a record literal
//! in a script does, so a record costs its value vector rather than a shape
//! and an allocation per key, and a script's field reads on it hit the VM's
//! inline cache.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_char;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use petal::fxhash::{FxBuildHasher, FxHasher};
use petal::heap::Heap;
use petal::record::{Key, RecordMap, Shape};
use petal::symbol::SymbolId;
use petal::value::Value;

use crate::ffi::{BResult, BridgeError, guard};

/// A host-built value, independent of any heap.
#[derive(Clone, Debug, PartialEq)]
pub enum HostValue {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    Vec2(f64, f64),
    Vec3(f64, f64, f64),
    Str(String),
    Symbol(String),
    List(Vec<HostValue>),
    Map(Vec<(String, HostValue)>),
    /// A `map` (`Map()`): entries keyed by any value, in order.
    Dict(Vec<(HostValue, HostValue)>),
    Enum(String, Vec<HostValue>),
    /// A handle: (class index, slot, serial). A class the VM does not have
    /// makes a handle that is never valid.
    Handle(u16, u32, u32),
}

impl HostValue {
    /// Whether this tree holds a NaN anywhere — the one host value that
    /// cannot be a map key (it is not `==` to itself).
    fn holds_nan(&self) -> bool {
        match self {
            HostValue::Float(f) => f.is_nan(),
            HostValue::Vec2(x, y) => x.is_nan() || y.is_nan(),
            HostValue::Vec3(x, y, z) => x.is_nan() || y.is_nan() || z.is_nan(),
            HostValue::List(items) | HostValue::Enum(_, items) => {
                items.iter().any(HostValue::holds_nan)
            }
            HostValue::Map(fields) => fields.iter().any(|(_, v)| v.holds_nan()),
            HostValue::Dict(entries) => entries.iter().any(|(k, v)| k.holds_nan() || v.holds_nan()),
            _ => false,
        }
    }

    /// Collect every symbol name in the tree (for pre-interning).
    fn symbols<'a>(&'a self, out: &mut Vec<&'a str>) {
        match self {
            HostValue::Symbol(s) => out.push(s),
            HostValue::List(items) | HostValue::Enum(_, items) => {
                items.iter().for_each(|i| i.symbols(out))
            }
            HostValue::Map(fields) => fields.iter().for_each(|(_, v)| v.symbols(out)),
            HostValue::Dict(entries) => entries.iter().for_each(|(k, v)| {
                k.symbols(out);
                v.symbols(out);
            }),
            _ => {}
        }
    }

    /// Allocate this tree on `heap`. `syms` must hold every symbol in it
    /// (see [`materialize`]); record shapes come from `shapes`.
    fn to_value(
        &self,
        heap: &mut Heap,
        syms: &HashMap<&str, SymbolId>,
        shapes: &mut ShapeCache,
    ) -> Value {
        match self {
            HostValue::Nil => Value::Nil,
            HostValue::Bool(b) => Value::Bool(*b),
            HostValue::Int(i) => Value::Int(*i),
            HostValue::Float(f) => Value::Float(*f),
            HostValue::Vec2(x, y) => heap.vec2_value(*x, *y),
            HostValue::Vec3(x, y, z) => heap.vec3_value(*x, *y, *z),
            HostValue::Str(s) => Value::String(heap.alloc_string(s.clone())),
            HostValue::Handle(class, slot, serial) => Value::Handle(petal::HandleVal {
                class: petal::HandleClassId(*class),
                slot: *slot,
                serial: *serial,
            }),
            HostValue::Symbol(s) => syms
                .get(s.as_str())
                .map(|id| Value::Symbol(*id))
                .unwrap_or(Value::Nil),
            HostValue::List(items) => {
                let vals: Vec<Value> = items
                    .iter()
                    .map(|i| i.to_value(heap, syms, shapes))
                    .collect();
                Value::List(heap.alloc_list(vals))
            }
            HostValue::Map(fields) => {
                if let Some(shape) = shapes.shape_of(fields) {
                    let vals: Vec<Value> = fields
                        .iter()
                        .map(|(_, v)| v.to_value(heap, syms, shapes))
                        .collect();
                    return Value::Map(heap.alloc_map(RecordMap::from_shape(shape, vals)));
                }
                // A repeated key (the first position wins, the last value) or
                // a dictionary-sized record: built key by key.
                let mut map = petal::heap::record_map_with_capacity(fields.len());
                for (k, v) in fields {
                    let v = v.to_value(heap, syms, shapes);
                    map.insert(k.as_str(), v);
                }
                Value::Map(heap.alloc_map(map))
            }
            HostValue::Dict(entries) => {
                let pairs: Vec<(Value, Value)> = entries
                    .iter()
                    .map(|(k, v)| {
                        (
                            k.to_value(heap, syms, shapes),
                            v.to_value(heap, syms, shapes),
                        )
                    })
                    .collect();
                // `end("dict")` refused a NaN key, the only host key that
                // cannot be hashed, so this does not fail.
                heap.dict_from_pairs(pairs).map(Value::Dict).unwrap_or(Value::Nil)
            }
            HostValue::Enum(tag, items) => {
                let vals: Vec<Value> = items
                    .iter()
                    .map(|i| i.to_value(heap, syms, shapes))
                    .collect();
                let data = heap.alloc_list(vals);
                let tag = heap.enum_tag_str(tag);
                Value::EnumVariant { tag, data }
            }
        }
    }
}

/// Symbol ids for every symbol in `values`, interned through `intern`.
///
/// Materializing is two-phase because the symbol table and the heap are
/// separate borrows on both the `Env` and a `PetalCxt`: intern first, then
/// allocate with [`materialize`].
pub fn intern_symbols(
    values: &[HostValue],
    mut intern: impl FnMut(&str) -> SymbolId,
) -> HashMap<&str, SymbolId> {
    let mut names = Vec::new();
    values.iter().for_each(|v| v.symbols(&mut names));
    names.into_iter().map(|n| (n, intern(n))).collect()
}

/// Allocate `values` on `heap` (symbols from [`intern_symbols`]). Records
/// with the same keys in the same order share one shape (this thread's
/// [`ShapeCache`]).
pub fn materialize(
    values: &[HostValue],
    heap: &mut Heap,
    syms: &HashMap<&str, SymbolId>,
) -> Vec<Value> {
    SHAPES.with(|cache| match cache.try_borrow_mut() {
        Ok(mut shapes) => values
            .iter()
            .map(|v| v.to_value(heap, syms, &mut shapes))
            .collect(),
        // Not reachable today (nothing materializes from inside a
        // materialize); a private cache keeps it correct if it ever is.
        Err(_) => {
            let mut shapes = ShapeCache::default();
            values
                .iter()
                .map(|v| v.to_value(heap, syms, &mut shapes))
                .collect()
        }
    })
}

/// Records with more keys than this are built key by key, uncached.
const SHAPE_MAX_KEYS: usize = 64;
/// Past this many shapes the cache starts over (records keep their shapes).
const SHAPE_CACHE_MAX: usize = 1024;

thread_local! {
    static SHAPES: RefCell<ShapeCache> = RefCell::new(ShapeCache::default());
}

/// The shapes of host-built records, by key list. Holding a shape keeps it
/// shared, so a script that adds a field to such a record copies the shape
/// (with a fresh id) rather than extending the cached one.
#[derive(Default)]
pub struct ShapeCache {
    /// Hash of the key list → the shapes with that hash.
    by_hash: HashMap<u64, Vec<Arc<Shape>>, FxBuildHasher>,
    len: usize,
}

impl ShapeCache {
    /// The shape for a record with these fields, in this order; `None` when
    /// a key repeats or there are too many to cache.
    pub fn shape_of(&mut self, fields: &[(String, HostValue)]) -> Option<Arc<Shape>> {
        if fields.len() > SHAPE_MAX_KEYS {
            return None;
        }
        let mut h = FxHasher::default();
        for (k, _) in fields {
            k.hash(&mut h);
        }
        let hash = h.finish();
        if let Some(bucket) = self.by_hash.get(&hash) {
            let same = |s: &&Arc<Shape>| {
                s.len() == fields.len()
                    && s.keys()
                        .iter()
                        .zip(fields)
                        .all(|(a, (b, _))| a.as_str() == b)
            };
            if let Some(s) = bucket.iter().find(same) {
                return Some(s.clone());
            }
        }
        let shape = Shape::from_keys(fields.iter().map(|(k, _)| Key::new(k)))?;
        if self.len >= SHAPE_CACHE_MAX {
            self.by_hash.clear();
            self.len = 0;
        }
        self.by_hash.entry(hash).or_default().push(shape.clone());
        self.len += 1;
        Some(shape)
    }
}

/// An open container on the builder stack.
enum Open {
    List(Vec<HostValue>),
    Map(Vec<(String, HostValue)>, Option<String>),
    /// Children alternate key, value.
    Dict(Vec<HostValue>),
    Enum(String, Vec<HostValue>),
}

/// The state behind a `pb_builder*`.
#[derive(Default)]
pub struct Builder {
    roots: Vec<HostValue>,
    stack: Vec<Open>,
    error: Option<String>,
}

impl Builder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.roots.clear();
        self.stack.clear();
        self.error = None;
    }

    fn fail(&mut self, msg: &str) {
        if self.error.is_none() {
            self.error = Some(msg.to_string());
        }
    }

    /// Append a finished value to the innermost open container (or the roots).
    pub fn push(&mut self, v: HostValue) {
        match self.stack.last_mut() {
            None => self.roots.push(v),
            Some(Open::List(items)) | Some(Open::Enum(_, items)) | Some(Open::Dict(items)) => {
                items.push(v)
            }
            Some(Open::Map(fields, key)) => match key.take() {
                Some(k) => fields.push((k, v)),
                None => self.fail("map field value without a preceding pb_builder_key"),
            },
        }
    }

    pub fn key(&mut self, k: String) {
        match self.stack.last_mut() {
            Some(Open::Map(_, key)) => {
                if key.is_some() {
                    self.fail("pb_builder_key called twice without a value");
                } else {
                    *key = Some(k);
                }
            }
            _ => self.fail("pb_builder_key outside a map"),
        }
    }

    fn begin(&mut self, open: Open) {
        self.stack.push(open);
    }

    fn end(&mut self, what: &str) {
        let v = match self.stack.pop() {
            Some(Open::List(items)) if what == "list" => HostValue::List(items),
            Some(Open::Map(fields, None)) if what == "map" => HostValue::Map(fields),
            Some(Open::Map(_, Some(_))) if what == "map" => {
                self.fail("map ended with a key that has no value");
                return;
            }
            Some(Open::Enum(tag, items)) if what == "enum" => HostValue::Enum(tag, items),
            Some(Open::Dict(items)) if what == "dict" => {
                if items.len() % 2 != 0 {
                    self.fail("dict ended with a key that has no value");
                    return;
                }
                let mut entries = Vec::with_capacity(items.len() / 2);
                let mut it = items.into_iter();
                while let (Some(k), Some(v)) = (it.next(), it.next()) {
                    if k.holds_nan() {
                        self.fail("NaN cannot be a map key");
                        return;
                    }
                    entries.push((k, v));
                }
                HostValue::Dict(entries)
            }
            Some(other) => {
                self.stack.push(other);
                self.fail(&format!(
                    "pb_builder_end_{what} does not match the open container"
                ));
                return;
            }
            None => {
                self.fail(&format!("pb_builder_end_{what} with nothing open"));
                return;
            }
        };
        self.push(v);
    }

    /// The finished roots, or the first misuse error.
    pub fn roots(&self) -> BResult<&[HostValue]> {
        if let Some(e) = &self.error {
            return Err(BridgeError::invalid(format!("builder: {e}")));
        }
        if !self.stack.is_empty() {
            return Err(BridgeError::invalid("builder: unclosed container"));
        }
        Ok(&self.roots)
    }

    /// Exactly one root (for bindings).
    pub fn single(&self) -> BResult<&HostValue> {
        match self.roots()? {
            [one] => Ok(one),
            r => Err(BridgeError::invalid(format!(
                "builder: expected exactly one value, found {}",
                r.len()
            ))),
        }
    }

    /// Zero roots = nil, one root = that value (for native results).
    /// [`result`](Self::result), moving the value out instead of cloning it
    /// (the builder is left empty on success).
    pub fn take_result(&mut self) -> BResult<HostValue> {
        self.roots()?;
        match self.roots.len() {
            0 => Ok(HostValue::Nil),
            1 => Ok(self.roots.pop().unwrap_or(HostValue::Nil)),
            n => Err(BridgeError::invalid(format!(
                "native result: expected at most one value, found {n}"
            ))),
        }
    }

    pub fn result(&self) -> BResult<HostValue> {
        match self.roots()? {
            [] => Ok(HostValue::Nil),
            [one] => Ok(one.clone()),
            r => Err(BridgeError::invalid(format!(
                "native result: expected at most one value, found {}",
                r.len()
            ))),
        }
    }
}

// ── C API ─────────────────────────────────────────────────────────────────

/// Opaque `pb_builder`.
pub type PbBuilder = Builder;

fn with<F: FnOnce(&mut Builder)>(b: *mut PbBuilder, f: F) {
    if b.is_null() {
        return;
    }
    // SAFETY: a non-null pb_builder* came from pb_builder_new (or a pb_call).
    let b = unsafe { &mut *b };
    guard((), || f(b));
}

unsafe fn text(p: *const c_char) -> Option<String> {
    if p.is_null() {
        return None;
    }
    Some(
        unsafe { std::ffi::CStr::from_ptr(p) }
            .to_string_lossy()
            .into_owned(),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_builder_new() -> *mut PbBuilder {
    guard(std::ptr::null_mut(), || {
        Box::into_raw(Box::new(Builder::new()))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_builder_free(b: *mut PbBuilder) {
    if !b.is_null() {
        guard((), || drop(unsafe { Box::from_raw(b) }));
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_builder_clear(b: *mut PbBuilder) {
    with(b, |b| b.clear());
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_builder_root_count(b: *const PbBuilder) -> usize {
    if b.is_null() {
        return 0;
    }
    unsafe { &*b }.roots.len()
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_builder_nil(b: *mut PbBuilder) {
    with(b, |b| b.push(HostValue::Nil));
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_builder_bool(b: *mut PbBuilder, v: bool) {
    with(b, |b| b.push(HostValue::Bool(v)));
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_builder_int(b: *mut PbBuilder, v: i64) {
    with(b, |b| b.push(HostValue::Int(v)));
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_builder_float(b: *mut PbBuilder, v: f64) {
    with(b, |b| b.push(HostValue::Float(v)));
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_builder_vec2(b: *mut PbBuilder, x: f64, y: f64) {
    with(b, |b| b.push(HostValue::Vec2(x, y)));
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_builder_vec3(b: *mut PbBuilder, x: f64, y: f64, z: f64) {
    with(b, |b| b.push(HostValue::Vec3(x, y, z)));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_builder_string(b: *mut PbBuilder, utf8: *const c_char, len: usize) {
    with(b, |b| {
        let s = if utf8.is_null() {
            String::new()
        } else {
            // SAFETY: caller passes `len` readable bytes.
            let bytes = unsafe { std::slice::from_raw_parts(utf8 as *const u8, len) };
            String::from_utf8_lossy(bytes).into_owned()
        };
        b.push(HostValue::Str(s));
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_builder_symbol(b: *mut PbBuilder, name: *const c_char) {
    with(b, |b| match unsafe { text(name) } {
        Some(s) => b.push(HostValue::Symbol(s)),
        None => b.fail("pb_builder_symbol: NULL name"),
    });
}

/// A handle of a class from `pb_vm_register_handle_class`. Class indexes are
/// at most 65535 (a larger one is an error on the builder).
#[unsafe(no_mangle)]
pub extern "C" fn pb_builder_handle(b: *mut PbBuilder, class_index: u32, slot: u32, serial: u32) {
    with(b, |b| match u16::try_from(class_index) {
        Ok(c) => b.push(HostValue::Handle(c, slot, serial)),
        Err(_) => b.fail("pb_builder_handle: class index out of range"),
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_builder_floats(b: *mut PbBuilder, values: *const f64, n: usize) {
    with(b, |b| {
        let items = if values.is_null() || n == 0 {
            Vec::new()
        } else {
            // SAFETY: caller passes `n` readable doubles.
            unsafe { std::slice::from_raw_parts(values, n) }
                .iter()
                .map(|f| HostValue::Float(*f))
                .collect()
        };
        b.push(HostValue::List(items));
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_builder_begin_list(b: *mut PbBuilder) {
    with(b, |b| b.begin(Open::List(Vec::new())));
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_builder_end_list(b: *mut PbBuilder) {
    with(b, |b| b.end("list"));
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_builder_begin_map(b: *mut PbBuilder) {
    with(b, |b| b.begin(Open::Map(Vec::new(), None)));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_builder_key(b: *mut PbBuilder, key: *const c_char) {
    with(b, |b| match unsafe { text(key) } {
        Some(k) => b.key(k),
        None => b.fail("pb_builder_key: NULL key"),
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_builder_end_map(b: *mut PbBuilder) {
    with(b, |b| b.end("map"));
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_builder_begin_dict(b: *mut PbBuilder) {
    with(b, |b| b.begin(Open::Dict(Vec::new())));
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_builder_end_dict(b: *mut PbBuilder) {
    with(b, |b| b.end("dict"));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_builder_begin_enum(b: *mut PbBuilder, tag: *const c_char) {
    with(b, |b| match unsafe { text(tag) } {
        Some(t) => b.begin(Open::Enum(t, Vec::new())),
        None => {
            b.fail("pb_builder_begin_enum: NULL tag");
            // Keep begin/end balanced so the error is the one reported.
            b.begin(Open::Enum(String::new(), Vec::new()));
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_builder_end_enum(b: *mut PbBuilder) {
    with(b, |b| b.end("enum"));
}

//! Host natives: C callbacks and emitters callable from Petal by name.
//!
//! Each host native is one boxed Petal native
//! ([`Env::register_native_boxed`]): a closure that owns what the C host
//! registered — the callback, its userdata and the userdata's free function
//! (a [`HostCallback`]), or the buffer and tag of an emitter. The closure
//! belongs to the VM's `Env`, so
//!
//! - dispatch state is per VM (two VMs registering the same name never
//!   share anything, and nothing is global);
//! - the userdata is freed exactly once, when the `Env` drops the closure
//!   ([`HostCallback`]'s `Drop`), i.e. on `pb_vm_destroy`;
//! - there is no fixed cap on how many natives a VM can register.
//!
//! A forked or speculative execution of the same `Env` calls the same
//! closure, as for any boxed native.

use std::cell::RefCell;
use std::ffi::{CString, c_char, c_void};
use std::rc::Rc;

use petal::env::Env;
use petal::native_fn::{
    InputClasses, NativeEffects, NativeFnId, NativeResult, PetalCxt,
};
use petal::symbol::SymbolId;
use petal::value::Value;

use crate::builder::{self, Builder};
use crate::view::{Names, PbValue, ViewArena};

/// `pb_native_fn`.
pub type PbNativeFn = unsafe extern "C" fn(call: *mut PbCall, userdata: *mut c_void) -> i32;
/// `pb_free_fn`.
pub type PbFreeFn = unsafe extern "C" fn(userdata: *mut c_void);

// Effect flag bits — mirror PB_FX_* in petal_bridge.h.
pub const FX_PROBE: u32 = 1 << 0;
pub const FX_EMITS: u32 = 1 << 1;
pub const FX_EFFECT: u32 = 1 << 2;
/// `PB_FX_PENDING_EFFECTFUL`: deprecated, no effect (Petal no longer has
/// pending values). Accepted so existing hosts keep compiling.
pub const FX_PENDING_EFFECTFUL: u32 = 1 << 3;
/// `PB_FX_PENDING_ALLOW`: deprecated, no effect, as `FX_PENDING_EFFECTFUL`.
pub const FX_PENDING_ALLOW: u32 = 1 << 4;
pub const FX_CONST: u32 = 1 << 5;
pub const FX_CONTAINED: u32 = 1 << 6;
pub const FX_NO_FEEDBACK: u32 = 1 << 7;
pub const FX_READS_SHIFT: u32 = 8;
pub const FX_READS_HOST_DATA: u32 = 1 << 12;
pub const FX_READS_PHYSICS: u32 = 1 << 16;
pub const FX_READS_NET: u32 = 1 << 17;
pub const FX_DECLARE: u32 = 1 << 18;
pub const FX_COMMAND: u32 = 1 << 19;
pub const FX_TICKS: u32 = 1 << 20;
/// `PB_FX_READS_CAMERA`: the class bits ran out below `PB_FX_DECLARE`, so
/// this one sits above the others and maps to [`InputClasses::CAMERA`].
pub const FX_READS_CAMERA: u32 = 1 << 22;
/// Bridge-only: an emitter puts the call's implicit key first in what it
/// pushes ([`register_emitter_fx`]). Not part of the effect row.
pub const FX_KEYED: u32 = 1 << 21;
/// Bridge-only: a checked emitter pushes its callback's result instead of
/// the call's arguments ([`register_checked_emitter`]). Not part of the
/// effect row.
pub const FX_EMIT_RESULT: u32 = 1 << 23;
/// The flags a checked emitter may not take: anything that would make its
/// call more than an emit (an effect, a command, a probe, a constant).
pub const FX_NOT_FOR_EMITTERS: u32 =
    FX_PROBE | FX_EFFECT | FX_CONST | FX_CONTAINED | FX_COMMAND | FX_TICKS;
/// The classes a host may watch with a counter ([`ClassWatch`]): the
/// revisioned ones and host data in general.
pub const FX_WATCHABLE: u32 = FX_READS_REVISIONED | FX_READS_HOST_DATA;
/// The read bits, `PB_FX_READS_POINTER` to `PB_FX_READS_NET`: one per input
/// class, in the classes' bit order.
const FX_READS_MASK: u32 = 0x3ff;

/// The input classes a set of `PB_FX_READS_*` bits names.
pub fn classes_from_flags(flags: u32) -> InputClasses {
    let camera = if flags & FX_READS_CAMERA != 0 {
        InputClasses::CAMERA.0
    } else {
        0
    };
    InputClasses(((flags >> FX_READS_SHIFT) & FX_READS_MASK) as u16 | camera)
}

/// The `PB_FX_READS_*` bits of the revisioned classes, each validated by its
/// own revision.
const FX_READS_REVISIONED: u32 = FX_READS_PHYSICS | FX_READS_NET | FX_READS_CAMERA;

/// A host counter watched for a class of host data (`pb_vm_watch_class`):
/// when it moves, the class changed. The bridge compares it around every
/// `PB_FX_EFFECT` / `PB_FX_COMMAND` callback (a change in the call) and
/// before every run (a change between runs).
pub struct ClassWatch {
    /// The `PB_FX_READS_*` bits it stands for (within [`FX_WATCHABLE`]).
    pub flags: u32,
    /// The host's counter. The host keeps it alive while it is watched.
    pub counter: *const u64,
    /// Its value when the bridge last noted it.
    pub last: u64,
}

impl ClassWatch {
    /// The counter's value now.
    pub fn now(&self) -> u64 {
        // SAFETY: the host promised (pb_vm_watch_class) to keep the counter
        // alive while it is watched; it is only read on the VM's thread.
        unsafe { self.counter.read_volatile() }
    }
}

/// A VM's watches, shared with the callbacks that compare them in the call.
pub type Watches = Rc<RefCell<Vec<ClassWatch>>>;

/// Translate `PB_FX_*` flags into Petal's effect row.
///
/// `PB_FX_CONST` is carried over as the row's `constant` bit and nothing
/// else: flags `0` (`PB_FX_PURE`) stay pure-and-dynamic, so a host that never
/// heard of the flag has no native treated as a constant function. A
/// contradictory combination (`PB_FX_CONST | PB_FX_EFFECT`, or with a read)
/// is dynamic — [`NativeEffects::is_const`] decides.
pub fn effects_from_flags(flags: u32) -> NativeEffects {
    NativeEffects {
        reads: classes_from_flags(flags),
        probe: flags & FX_PROBE != 0,
        emits: flags & FX_EMITS != 0 || flags & FX_DECLARE != 0,
        effect: flags & FX_EFFECT != 0,
        constant: flags & FX_CONST != 0,
        contained: flags & FX_CONTAINED != 0,
        no_feedback: flags & FX_NO_FEEDBACK != 0,
        declares: flags & FX_DECLARE != 0,
        command: flags & FX_COMMAND != 0,
        ticks: flags & FX_TICKS != 0,
    }
}

/// A C callback and the userdata it was registered with. Owned by the boxed
/// native's closure; dropping it (with the `Env`) frees the userdata.
pub struct HostCallback {
    name: CString,
    flags: u32,
    func: PbNativeFn,
    userdata: *mut c_void,
    free: Option<PbFreeFn>,
    /// Buffers reused from call to call: the argument list, the decoded
    /// argument views and the result builder. A game calls its natives
    /// thousands of times a frame, and building these fresh each time was
    /// most of the bridge's cost.
    scratch: RefCell<CallScratch>,
    /// The VM's class watches, for a callback that may change host state
    /// (`PB_FX_EFFECT` / `PB_FX_COMMAND`); `None` for every other native.
    watches: Option<Watches>,
}

#[derive(Default)]
struct CallScratch {
    args: Vec<Value>,
    arena: ViewArena,
    result: Builder,
    /// The watched counters before the call (only with `watches`).
    watched: Vec<u64>,
}

impl HostCallback {
    /// Take ownership of `userdata`: from here on it is freed exactly once,
    /// when this value drops.
    pub fn new(
        name: &str,
        flags: u32,
        func: PbNativeFn,
        userdata: *mut c_void,
        free: Option<PbFreeFn>,
    ) -> Self {
        HostCallback {
            name: crate::ffi::cstring_lossy(name),
            flags,
            func,
            userdata,
            free,
            scratch: RefCell::default(),
            watches: None,
        }
    }

    /// Compare the VM's class watches around each call: a callback that is
    /// `PB_FX_EFFECT` or `PB_FX_COMMAND` and moved a watched counter changed
    /// that class in the call ([`PetalCxt::note_class_changed`]). Other
    /// callbacks cannot change host state, so they are left alone.
    pub fn with_watches(mut self, watches: &Watches) -> Self {
        if self.flags & (FX_EFFECT | FX_COMMAND) != 0 {
            self.watches = Some(watches.clone());
        }
        self
    }

    /// Run the callback for one script call and push its result.
    fn call(&self, cxt: &mut PetalCxt) -> NativeResult {
        let value = self.invoke(cxt, true)?;
        cxt.push_value(value);
        Ok(1)
    }

    /// Run the callback for one script call: its result as a script value
    /// (nil when `want_result` is false, without materializing it), or the
    /// error it failed with.
    fn invoke(&self, cxt: &mut PetalCxt, want_result: bool) -> Result<Value, String> {
        if self.flags & FX_READS_HOST_DATA != 0 {
            cxt.note_host_read();
        }
        if self.flags & FX_READS_REVISIONED != 0 {
            cxt.note_class_read(classes_from_flags(self.flags & FX_READS_REVISIONED));
        }
        if self.flags & FX_EFFECT != 0 {
            cxt.note_effect();
        }
        // The scratch is busy only if the host re-entered this same native
        // from inside its callback; that call gets buffers of its own.
        let mut fresh = CallScratch::default();
        let mut guard = self.scratch.try_borrow_mut();
        let scratch = match guard {
            Ok(ref mut s) => &mut **s,
            Err(_) => &mut fresh,
        };
        scratch.args.clear();
        for i in 1..=cxt.arg_count() {
            scratch.args.push(cxt.get_value(i)?);
        }
        scratch.arena.reset();
        let first = scratch.arena.decode(&scratch.args, cxt.heap(), &Names::NONE);
        scratch.arena.finish();
        scratch.result.clear();
        if let Some(w) = &self.watches {
            scratch.watched.clear();
            scratch.watched.extend(w.borrow().iter().map(ClassWatch::now));
        }
        let mut call = PbCall {
            name: self.name.as_ptr(),
            args: scratch.arena.node_ptr(first),
            argc: scratch.args.len(),
            result: std::mem::take(&mut scratch.result),
            error: None,
            // The call outlives neither `cxt` nor this function; the pointer
            // is cleared below before the borrow ends.
            cxt: (cxt as *mut PetalCxt<'_>).cast(),
            location_file: None,
        };
        // SAFETY: the host's callback with the userdata it registered.
        let rc = unsafe { (self.func)(&mut call, self.userdata) };
        call.cxt = std::ptr::null_mut();
        if let Some(w) = &self.watches {
            // A change counts whether the call succeeded or not: the host
            // state moved either way.
            let mut changed = 0;
            for (watch, before) in w.borrow_mut().iter_mut().zip(&scratch.watched) {
                let now = watch.now();
                if now != *before {
                    changed |= watch.flags;
                }
                watch.last = now;
            }
            if changed != 0 {
                cxt.note_class_changed(classes_from_flags(changed));
            }
        }
        let result = call.result.take_result();
        scratch.result = call.result;
        if rc != 0 || call.error.is_some() {
            return Err(call.error.unwrap_or_else(|| {
                format!("host native `{}` failed", self.name.to_string_lossy())
            }));
        }
        let result = result.map_err(|e| e.message)?;
        if !want_result {
            return Ok(Value::Nil);
        }
        let one = [result];
        let syms = builder::intern_symbols(&one, |s| cxt.intern_symbol(s));
        Ok(builder::materialize(&one, cxt.heap_mut(), &syms)
            .pop()
            .unwrap_or(Value::Nil))
    }
}

impl Drop for HostCallback {
    fn drop(&mut self) {
        if let Some(free) = self.free {
            // SAFETY: the host supplied this destructor for this pointer, and
            // a HostCallback is never cloned, so it runs once.
            unsafe { free(self.userdata) };
        }
    }
}

/// Register a C callback as the native `name`. The returned id is the
/// native's; `callback` (and so the userdata) now belongs to `env`.
pub fn register_callback(env: &mut Env, callback: HostCallback) -> NativeFnId {
    let name = callback.name.to_string_lossy().into_owned();
    let effects = effects_from_flags(callback.flags);
    env.register_native_boxed(&name, move |cxt| callback.call(cxt), effects)
}

/// Register an emitter: `name(args...)` pushes `tag(args...)` into `buffer`
/// and returns nil. Declared `Emits`.
pub fn register_emitter(env: &mut Env, name: &str, buffer: SymbolId, tag: &str) -> NativeFnId {
    register_emitter_fx(env, name, buffer, tag, 0)
}

/// [`register_emitter`] with `extra` effect flags on its row (`PB_FX_DECLARE`).
///
/// With [`FX_KEYED`] the pushed payload starts with the call's implicit key
/// ([`PetalCxt::call_key`]) as an int, or nil where the call has none (in a
/// callback with no element part: a `filter` predicate, a `sort`
/// comparator), followed by the call's arguments.
pub fn register_emitter_fx(
    env: &mut Env,
    name: &str,
    buffer: SymbolId,
    tag: &str,
    extra: u32,
) -> NativeFnId {
    let tag: Rc<str> = Rc::from(tag);
    let keyed = extra & FX_KEYED != 0;
    env.register_native_boxed(
        name,
        move |cxt| {
            let mut args = Vec::with_capacity(cxt.arg_count() + keyed as usize);
            if keyed {
                args.push(key_value(cxt.call_key()));
            }
            for i in 1..=cxt.arg_count() {
                args.push(cxt.get_value(i)?);
            }
            cxt.emit(buffer, &tag, args);
            cxt.push_nil();
            Ok(1)
        },
        effects_from_flags(FX_EMITS | (extra & !FX_KEYED)),
    )
}

/// Register a checked emitter: `name(args...)` runs `callback` in the call
/// (an error fails the script call at its own line), then pushes into
/// `buffer` and returns nil:
///
/// - `tag(args...)`, the call's arguments, as an emitter does; or
/// - with [`FX_EMIT_RESULT`], `tag(result)`, what the callback built, and
///   nothing when it built nil (the call checked out but has nothing to put).
///
/// With [`FX_KEYED`] the payload starts with the implicit key, as for
/// [`register_emitter_fx`]. The row is the emitter's (`Emits`, `extra` such as `PB_FX_DECLARE` and `PB_FX_READS_*`), so a memo
/// replay re-emits what the call pushed WITHOUT calling the callback, and a
/// re-executed child's emits are discarded with it. `extra` must not hold
/// [`FX_NOT_FOR_EMITTERS`] (the caller checks).
pub fn register_checked_emitter(
    env: &mut Env,
    callback: HostCallback,
    buffer: SymbolId,
    tag: &str,
    extra: u32,
) -> NativeFnId {
    let name = callback.name.to_string_lossy().into_owned();
    let tag: Rc<str> = Rc::from(tag);
    let keyed = extra & FX_KEYED != 0;
    let emit_result = extra & FX_EMIT_RESULT != 0;
    env.register_native_boxed(
        &name,
        move |cxt| {
            let result = callback.invoke(cxt, emit_result)?;
            let n = if emit_result { 1 } else { cxt.arg_count() };
            let mut payload = Vec::with_capacity(n + keyed as usize);
            if keyed {
                payload.push(key_value(cxt.call_key()));
            }
            if emit_result {
                if matches!(result, Value::Nil) {
                    cxt.push_nil();
                    return Ok(1);
                }
                payload.push(result);
            } else {
                for i in 1..=cxt.arg_count() {
                    payload.push(cxt.get_value(i)?);
                }
            }
            cxt.emit(buffer, &tag, payload);
            cxt.push_nil();
            Ok(1)
        },
        effects_from_flags(
            FX_EMITS | (extra & !(FX_KEYED | FX_EMIT_RESULT)),
        ),
    )
}

/// An implicit key as a script value: its 64 bits as an int, or nil.
fn key_value(key: Option<u64>) -> Value {
    match key {
        Some(k) => Value::Int(k as i64),
        None => Value::Nil,
    }
}

/// The state behind a `pb_call*`: one in-flight host-native invocation.
pub struct PbCall {
    name: *const c_char,
    args: *const PbValue,
    argc: usize,
    result: Builder,
    error: Option<String>,
    /// The `PetalCxt` of the script call, lifetime erased; non-null only
    /// while the callback runs.
    cxt: *mut c_void,
    /// Keeps the string `pb_call_location` handed out alive for the call.
    location_file: Option<CString>,
}

impl PbCall {
    /// The script call's context, while the callback is running.
    fn cxt<'c>(&mut self) -> Option<&'c mut PetalCxt<'c>> {
        // SAFETY: set from a live `&mut PetalCxt` for the duration of the
        // callback (HostCallback::call) and nulled when it returns; the host
        // can only reach it through the `pb_call*` it was handed, on the
        // thread running the callback.
        unsafe { self.cxt.cast::<PetalCxt<'c>>().as_mut() }
    }
}

/// Borrow an optional C string, lossily.
unsafe fn opt_text(p: *const c_char) -> Option<String> {
    if p.is_null() {
        None
    } else {
        Some(unsafe { std::ffi::CStr::from_ptr(p) }.to_string_lossy().into_owned())
    }
}

/// `pb_call_suspend`: ask the test this call runs in to stop after the call
/// returns ([`PetalCxt::suspend`]). 0 on success; nonzero when nothing can
/// resume the call, in which case the call's error is set to the reason (the
/// callback should return nonzero).
#[unsafe(no_mangle)]
pub extern "C" fn pb_call_suspend(call: *mut PbCall) -> i32 {
    crate::ffi::guard(1, || {
        let Some(call) = (unsafe { call.as_mut() }) else {
            return 1;
        };
        let Some(cxt) = call.cxt() else { return 1 };
        match cxt.suspend() {
            Ok(()) => 0,
            Err(e) => {
                call.error = Some(e);
                1
            }
        }
    })
}

/// `pb_call_can_suspend`: whether `pb_call_suspend` would succeed here.
#[unsafe(no_mangle)]
pub extern "C" fn pb_call_can_suspend(call: *mut PbCall) -> bool {
    crate::ffi::guard(false, || {
        unsafe { call.as_mut() }
            .and_then(|c| c.cxt())
            .is_some_and(|cxt| cxt.can_suspend())
    })
}

/// `pb_call_expect`: record an expectation of the host's own, at the
/// position of the script call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_call_expect(
    call: *mut PbCall,
    ok: bool,
    check: *const c_char,
    message: *const c_char,
) {
    let check = unsafe { opt_text(check) };
    let message = unsafe { opt_text(message) };
    crate::ffi::guard((), || {
        let Some(call) = (unsafe { call.as_mut() }) else {
            return;
        };
        let name = unsafe { std::ffi::CStr::from_ptr(call.name) }
            .to_string_lossy()
            .into_owned();
        let Some(cxt) = call.cxt() else { return };
        if ok {
            cxt.pass_expectation();
        } else {
            let check = check.unwrap_or(name);
            let message = message.unwrap_or_else(|| format!("{check} failed"));
            cxt.fail_expectation(&check, message);
        }
    })
}

/// `pb_call_location`: where the script call is written. False when the call
/// has no source position.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_call_location(
    call: *mut PbCall,
    out_file: *mut *const c_char,
    out_line: *mut u32,
    out_column: *mut u32,
) -> bool {
    crate::ffi::guard(false, || {
        let Some(call) = (unsafe { call.as_mut() }) else {
            return false;
        };
        let Some(loc) = call.cxt().and_then(|cxt| cxt.call_location()) else {
            return false;
        };
        let file = call.location_file.insert(crate::ffi::cstring_lossy(&loc.file));
        unsafe {
            if !out_file.is_null() {
                out_file.write(file.as_ptr());
            }
            if !out_line.is_null() {
                out_line.write(loc.line);
            }
            if !out_column.is_null() {
                out_column.write(loc.column);
            }
        }
        true
    })
}

/// `pb_call_key`: the call's implicit key ([`PetalCxt::call_key`]). False
/// (nothing written) where the call has none.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_call_key(call: *mut PbCall, out_key: *mut u64) -> bool {
    crate::ffi::guard(false, || {
        let Some(call) = (unsafe { call.as_mut() }) else {
            return false;
        };
        let Some(key) = call.cxt().and_then(|cxt| cxt.call_key()) else {
            return false;
        };
        if !out_key.is_null() {
            unsafe { out_key.write(key) };
        }
        true
    })
}

/// `pb_call_note_class_changed`: this call changed the host data of the
/// revisioned classes in `reads` ([`PetalCxt::note_class_changed`]). False
/// when the call is not running (nothing noted).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_call_note_class_changed(call: *mut PbCall, reads: u32) -> bool {
    crate::ffi::guard(false, || {
        let Some(call) = (unsafe { call.as_mut() }) else {
            return false;
        };
        let Some(cxt) = call.cxt() else {
            return false;
        };
        cxt.note_class_changed(classes_from_flags(reads));
        true
    })
}

/// `pb_call_set_class_revision`: this call set the revision of the
/// revisioned classes in `reads` to `revision` ([`PetalCxt::set_class_revision`]).
/// Whether it moved; false too when the call is not running (nothing noted).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_call_set_class_revision(call: *mut PbCall, reads: u32, revision: u64) -> bool {
    crate::ffi::guard(false, || {
        let Some(call) = (unsafe { call.as_mut() }) else {
            return false;
        };
        let Some(cxt) = call.cxt() else {
            return false;
        };
        cxt.set_class_revision(classes_from_flags(reads), revision)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_call_name(call: *const PbCall) -> *const c_char {
    if call.is_null() {
        return c"".as_ptr();
    }
    unsafe { &*call }.name
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_call_arg_count(call: *const PbCall) -> usize {
    if call.is_null() {
        return 0;
    }
    unsafe { &*call }.argc
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_call_arg(call: *const PbCall, i: usize) -> *const PbValue {
    if call.is_null() {
        return std::ptr::null();
    }
    let call = unsafe { &*call };
    if i < call.argc {
        // SAFETY: args points at `argc` contiguous nodes.
        unsafe { call.args.add(i) }
    } else {
        std::ptr::null()
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_call_args(call: *const PbCall) -> *const PbValue {
    if call.is_null() {
        return std::ptr::null();
    }
    unsafe { &*call }.args
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_call_result(call: *mut PbCall) -> *mut Builder {
    if call.is_null() {
        return std::ptr::null_mut();
    }
    &mut unsafe { &mut *call }.result
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_call_set_error(call: *mut PbCall, message: *const c_char) {
    if call.is_null() {
        return;
    }
    let msg = if message.is_null() {
        "host native failed".to_string()
    } else {
        unsafe { std::ffi::CStr::from_ptr(message) }
            .to_string_lossy()
            .into_owned()
    };
    unsafe { &mut *call }.error = Some(msg);
}

/// `pb_handle_valid_fn`.
pub type PbHandleValidFn = unsafe extern "C" fn(slot: u32, serial: u32, userdata: *mut c_void) -> bool;
/// `pb_handle_describe_fn`.
pub type PbHandleDescribeFn =
    unsafe extern "C" fn(slot: u32, serial: u32, out: *mut c_char, cap: usize, userdata: *mut c_void);

/// A host handle class's userdata, freed once when the class (both of its
/// closures) is dropped with the Env.
struct ClassUserdata {
    userdata: *mut c_void,
    free: Option<PbFreeFn>,
}

impl Drop for ClassUserdata {
    fn drop(&mut self) {
        if let Some(free) = self.free {
            // SAFETY: the host supplied this destructor for this pointer; the
            // Rc around this value drops it once.
            unsafe { free(self.userdata) };
        }
    }
}

/// A core `HandleClass` whose liveness and description are C callbacks.
/// Methods are not supported through the bridge: a method call fails.
pub fn host_handle_class(
    name: String,
    is_valid: PbHandleValidFn,
    describe: Option<PbHandleDescribeFn>,
    userdata: *mut c_void,
    free: Option<PbFreeFn>,
) -> petal::HandleClass {
    let data = std::rc::Rc::new(ClassUserdata { userdata, free });
    let (d1, d2) = (data.clone(), data);
    let label = name.clone();
    let method_name = name.clone();
    petal::HandleClass {
        name,
        // SAFETY (both): the host promised these callbacks take this userdata
        // and do not call back into the VM (petal_bridge.h).
        is_valid: Box::new(move |slot, serial| unsafe { is_valid(slot, serial, d1.userdata) }),
        describe: Box::new(move |slot, serial| match describe {
            Some(f) => {
                let fallback = format!("{label} {slot}#{serial}");
                let mut buf = [0u8; 256];
                unsafe { f(slot, serial, buf.as_mut_ptr() as *mut c_char, buf.len(), d2.userdata) };
                buf[buf.len() - 1] = 0;
                let end = buf.iter().position(|&b| b == 0).unwrap_or(0);
                let text = String::from_utf8_lossy(&buf[..end]).into_owned();
                if text.is_empty() { fallback } else { text }
            }
            None => format!("{label} {slot}#{serial}"),
        }),
        call_method: Box::new(move |_cxt, method| {
            Err(format!("{method_name} has no methods (called `{method}`): handle methods are not available through the C bridge").into())
        }),
    }
}

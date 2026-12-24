//! The `pb_vm_*` C entry points over [`Vm`](super::Vm): every one goes
//! through `with_vm` (see the module docs of `vm`).

use super::*;

// ── Entry-point plumbing ──────────────────────────────────────────────────

/// Run `f` on the VM behind `ptr` with NULL/re-entrancy/panic protection,
/// recording the outcome as the VM's last error. Returns `f`'s value, or
/// `fallback` on any failure.
fn with_vm<T>(
    ptr: *mut VmHandle,
    fallback: T,
    f: impl FnOnce(&mut Vm) -> BResult<T>,
) -> (Status, T) {
    if ptr.is_null() {
        return (Status::InvalidArg, fallback);
    }
    // SAFETY: a non-null pb_vm* came from pb_vm_create and is not destroyed.
    let handle = unsafe { &*ptr };
    if handle.busy.get() {
        return (Status::Reentrant, fallback);
    }
    handle.busy.set(true);
    // SAFETY: `busy` guarantees this is the only live `&mut Vm`.
    let vm = unsafe { &mut *handle.vm.get() };
    let outcome = catch_unwind(AssertUnwindSafe(|| f(vm)));
    handle.busy.set(false);
    match outcome {
        Ok(Ok(v)) => {
            vm.last_error = None;
            (Status::Ok, v)
        }
        Ok(Err(e)) => {
            let code = e.code;
            vm.last_error = Some(PublishedError::new(e));
            (code, fallback)
        }
        Err(payload) => {
            let msg = format!("petal-bridge internal panic: {}", panic_message(&*payload));
            vm.last_error = Some(PublishedError::new(BridgeError::new(Status::Panic, msg)));
            (Status::Panic, fallback)
        }
    }
}

/// `with_vm` for status-returning entry points.
fn status(ptr: *mut VmHandle, f: impl FnOnce(&mut Vm) -> BResult<()>) -> Status {
    with_vm(ptr, (), f).0
}

/// Write `v` through an optional out-pointer.
fn put<T>(out: *mut T, v: T) {
    if !out.is_null() {
        // SAFETY: caller-provided out-pointer.
        unsafe { out.write(v) };
    }
}

// ── Lifecycle and modules ────────────────────────────────────────────────

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_create() -> *mut VmHandle {
    catch_unwind(|| VmHandle::into_raw(Vm::new())).unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_destroy(ptr: *mut VmHandle) {
    if ptr.is_null() {
        return;
    }
    // SAFETY: from pb_vm_create; ownership returns to us.
    let handle = unsafe { &*ptr };
    if handle.busy.get() {
        // Destroying a VM from inside its own native callback would free the
        // Env under the running VM; refuse (and leak) rather than crash.
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| drop(unsafe { Box::from_raw(ptr) })));
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_last_error(ptr: *const VmHandle) -> *const PbError {
    if ptr.is_null() {
        return std::ptr::null();
    }
    let handle = unsafe { &*ptr };
    if handle.busy.get() {
        return std::ptr::null();
    }
    let vm = unsafe { &*handle.vm.get() };
    vm.last_error.as_ref().map_or(std::ptr::null(), |e| &e.c)
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_set_echo(vm: *mut VmHandle, on: bool) -> Status {
    status(vm, |vm| {
        vm.env.set_echo(on);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_add_module_path(vm: *mut VmHandle, dir: *const c_char) -> Status {
    status(vm, |vm| {
        let dir = unsafe { arg_str(dir, "dir") }?;
        vm.env.add_module_path(PathBuf::from(dir));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_register_module(
    vm: *mut VmHandle,
    name: *const c_char,
    source: *const c_char,
) -> Status {
    status(vm, |vm| {
        let name = unsafe { arg_str(name, "name") }?;
        let source = unsafe { arg_str(source, "source") }?;
        vm.env.register_module(name, source);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_add_package(
    vm: *mut VmHandle,
    root: *const c_char,
    out_name: *mut *const c_char,
) -> Status {
    status(vm, |vm| {
        let root = unsafe { arg_str(root, "root") }?;
        let info = vm.env.add_package(root).map_err(|e| {
            let mut err = BridgeError::from_load(&e, root);
            err.code = Status::NotFound;
            err
        })?;
        vm.package_name = cstring_lossy(&info.name);
        put(out_name, vm.package_name.as_ptr());
        Ok(())
    })
}

/// Compile as if the file at `path` held `source` (`Env::override_file_source`):
/// every later import that resolves to that file reads this text instead of
/// the one on disk, and a reload compiles it again, so edits to the file
/// itself do not reach the program while the override stands. The entry file
/// is not an import: load it with `pb_vm_load_source` / `pb_vm_reload_source`
/// to run other text in its place. For a host that rewrites a script before
/// running it (a `--set NAME=VALUE` that replaces a setting in an
/// imported module) without touching the file.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_override_file(
    vm: *mut VmHandle,
    path: *const c_char,
    source: *const c_char,
) -> Status {
    status(vm, |vm| {
        let path = unsafe { arg_str(path, "path") }?;
        let source = unsafe { arg_str(source, "source") }?;
        vm.env.override_file_source(Path::new(path), source);
        Ok(())
    })
}

/// Register a package from memory: `count` modules, `names[i]` the module's
/// package-relative name and `sources[i]` its source.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_register_package(
    vm: *mut VmHandle,
    name: *const c_char,
    names: *const *const c_char,
    sources: *const *const c_char,
    count: usize,
) -> Status {
    status(vm, |vm| {
        let name = unsafe { arg_str(name, "name") }?;
        if count > 0 && (names.is_null() || sources.is_null()) {
            return Err(BridgeError::invalid("module_names or sources is NULL"));
        }
        let mut modules = Vec::with_capacity(count);
        for i in 0..count {
            // SAFETY: the caller passes `count` entries in each array.
            let (module, source) = unsafe { (*names.add(i), *sources.add(i)) };
            modules.push((
                unsafe { arg_str(module, "module_names[i]") }?,
                unsafe { arg_str(source, "sources[i]") }?,
            ));
        }
        vm.env.register_package(name, modules).map_err(|e| {
            let mut err = BridgeError::from_load(&e, name);
            err.code = Status::InvalidArg;
            err
        })?;
        Ok(())
    })
}

/// Announce that this VM provides the host interface `name` at `version`
/// (`Env::provides`): a package whose `petal.toml` says `[requires] name =
/// ">=…"` loads only in a VM that provides it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_provides(
    vm: *mut VmHandle,
    name: *const c_char,
    version: *const c_char,
) -> Status {
    status(vm, |vm| {
        let name = unsafe { arg_str(name, "name") }?;
        let version = unsafe { arg_str(version, "version") }?;
        vm.env.provides(name, version).map_err(BridgeError::invalid)
    })
}

/// [`pb_vm_provides`] for a package registered in this VM, at the version
/// its manifest gives (`Env::provides_package`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_provides_package(vm: *mut VmHandle, name: *const c_char) -> Status {
    status(vm, |vm| {
        let name = unsafe { arg_str(name, "name") }?;
        vm.env
            .provides_package(name)
            .map_err(|e| BridgeError::new(Status::NotFound, e))
    })
}

/// Check the VM's registered natives against the interface packages that
/// declare them (`Env::verify_interface`). `*out_report` receives an empty
/// string when they agree, else what differs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_verify_interface(
    vm: *mut VmHandle,
    packages: *const *const c_char,
    count: usize,
    out_report: *mut *const c_char,
) -> Status {
    status(vm, |vm| {
        if count > 0 && packages.is_null() {
            return Err(BridgeError::invalid("packages is NULL"));
        }
        let mut names = Vec::with_capacity(count);
        for i in 0..count {
            // SAFETY: the caller passes `count` entries.
            names.push(unsafe { arg_str(*packages.add(i), "packages[i]") }?);
        }
        let result = vm.env.verify_interface(&names);
        let report = result.as_ref().err().map(|m| m.to_string()).unwrap_or_default();
        vm.interface_report = cstring_lossy(&report);
        put(out_report, vm.interface_report.as_ptr());
        match result {
            Ok(()) => Ok(()),
            Err(_) => Err(BridgeError::new(Status::NotFound, report)),
        }
    })
}

/// Check-only mode: programs loaded afterwards compile without being linked
/// against the VM's natives.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_set_check_only(vm: *mut VmHandle, on: bool) -> Status {
    status(vm, |vm| {
        vm.env.set_check_only(on);
        Ok(())
    })
}

/// Where `import ./x` resolves for a program loaded from a string (NULL:
/// against registered modules only).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_set_inline_import_dir(
    vm: *mut VmHandle,
    dir: *const c_char,
) -> Status {
    status(vm, |vm| {
        let dir = if dir.is_null() {
            None
        } else {
            Some(PathBuf::from(unsafe { arg_str(dir, "dir") }?))
        };
        vm.env.set_inline_import_dir(dir);
        Ok(())
    })
}

// ── Host natives ─────────────────────────────────────────────────────────

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_register_native(
    vm: *mut VmHandle,
    name: *const c_char,
    func: Option<PbNativeFn>,
    userdata: *mut c_void,
    free_userdata: Option<PbFreeFn>,
    effects: u32,
) -> Status {
    // Ownership of the userdata passes to the bridge here, whatever happens:
    // on success the Env's boxed native owns it (freed with the VM); on a bad
    // argument the HostCallback made below — or this guard, if we fail before
    // making one — frees it now. A re-entrant call is the one exception: it
    // is rejected before `status` runs the closure, so the host keeps it.
    let mut pending = free_userdata.map(|free| (free, userdata));
    let st = status(vm, |vm| {
        let name = unsafe { arg_str(name, "name") };
        let func = func.ok_or_else(|| BridgeError::invalid("native callback is NULL"));
        let (name, func) = match (name, func) {
            (Ok(n), Ok(f)) => (n, f),
            (Err(e), _) | (_, Err(e)) => return Err(e),
        };
        pending = None;
        let callback = HostCallback::new(name, effects, func, userdata, free_userdata)
            .with_watches(&vm.watches);
        natives::register_callback(&mut vm.env, callback);
        Ok(())
    });
    if st != Status::Reentrant
        && let Some((free, userdata)) = pending
    {
        unsafe { free(userdata) };
    }
    st
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_register_emitter(
    vm: *mut VmHandle,
    name: *const c_char,
    buffer: *const c_char,
    tag: *const c_char,
) -> Status {
    status(vm, |vm| {
        let name = unsafe { arg_str(name, "name") }?;
        let buffer = unsafe { arg_str(buffer, "buffer") }?;
        let tag = if tag.is_null() {
            name
        } else {
            unsafe { arg_str(tag, "tag") }?
        };
        let sym = vm.env.intern_symbol(buffer);
        natives::register_emitter(&mut vm.env, name, sym, tag);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_register_emitter_fx(
    vm: *mut VmHandle,
    name: *const c_char,
    buffer: *const c_char,
    tag: *const c_char,
    effects: u32,
) -> Status {
    status(vm, |vm| {
        let name = unsafe { arg_str(name, "name") }?;
        let buffer = unsafe { arg_str(buffer, "buffer") }?;
        let tag = if tag.is_null() {
            name
        } else {
            unsafe { arg_str(tag, "tag") }?
        };
        let sym = vm.env.intern_symbol(buffer);
        natives::register_emitter_fx(&mut vm.env, name, sym, tag, effects);
        Ok(())
    })
}

/// `pb_vm_register_checked_emitter`: a native that runs `func` in the call
/// and then emits (see [`natives::register_checked_emitter`]). Ownership of
/// `userdata` is as for `pb_vm_register_native`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_register_checked_emitter(
    vm: *mut VmHandle,
    name: *const c_char,
    buffer: *const c_char,
    tag: *const c_char,
    func: Option<PbNativeFn>,
    userdata: *mut c_void,
    free_userdata: Option<PbFreeFn>,
    effects: u32,
) -> Status {
    let mut pending = free_userdata.map(|free| (free, userdata));
    let st = status(vm, |vm| {
        let name = unsafe { arg_str(name, "name") }?;
        let buffer = unsafe { arg_str(buffer, "buffer") }?;
        let tag = if tag.is_null() {
            name
        } else {
            unsafe { arg_str(tag, "tag") }?
        };
        let func = func.ok_or_else(|| BridgeError::invalid("emitter callback is NULL"))?;
        if effects & natives::FX_NOT_FOR_EMITTERS != 0 {
            return Err(BridgeError::invalid(
                "a checked emitter only emits: PB_FX_EFFECT, _COMMAND, _PROBE, _CONST, \
                 _CONTAINED and _TICKS are not allowed",
            ));
        }
        pending = None;
        let callback = HostCallback::new(name, effects, func, userdata, free_userdata);
        let sym = vm.env.intern_symbol(buffer);
        natives::register_checked_emitter(&mut vm.env, callback, sym, tag, effects);
        Ok(())
    });
    if st != Status::Reentrant
        && let Some((free, userdata)) = pending
    {
        unsafe { free(userdata) };
    }
    st
}

/// `pb_vm_watch_class`: compare `counter` for the classes in `reads` around
/// every effect or command callback and before every run.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_watch_class(vm: *mut VmHandle, reads: u32, counter: *const u64) -> Status {
    status(vm, |vm| unsafe { vm.watch_class(reads, counter) })
}

// ── The frame gate ──────────────────────────────────────────────────────

/// `pb_vm_run_needed`: why the next run is needed (`PB_RUN_*`, 0 when it
/// is not), and for `PB_RUN_BINDING` the binding's name.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_run_needed(
    vm: *mut VmHandle,
    out_reason: *mut i32,
    out_binding: *mut *const c_char,
) -> Status {
    put(out_reason, 0);
    put(out_binding, std::ptr::null());
    status(vm, |vm| {
        use petal::run_deps::RunReason;
        let reason = vm.run_needed()?;
        let code = match &reason {
            None => 0,
            Some(RunReason::NoRecord) => 1,
            Some(RunReason::Forced) => 2,
            Some(RunReason::BindingChanged(_)) => 3,
            Some(RunReason::HostDataChanged) => 4,
            Some(RunReason::StateUnsettled) => 5,
            Some(RunReason::RngConsumed) => 6,
            Some(RunReason::Deadline) => 7,
        };
        put(out_reason, code);
        if let Some(RunReason::BindingChanged(sym)) = reason {
            let name = vm.env.symbol_name(sym).unwrap_or("").to_string();
            vm.run_needed_binding = cstring_lossy(&name);
            put(out_binding, vm.run_needed_binding.as_ptr());
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_invalidate_run(vm: *mut VmHandle) -> Status {
    status(vm, |vm| vm.invalidate_run())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_next_deadline(vm: *mut VmHandle, out_has: *mut bool, out_time: *mut f64) -> Status {
    put(out_has, false);
    put(out_time, 0.0);
    status(vm, |vm| {
        if let Some(t) = vm.next_deadline()? {
            put(out_has, true);
            put(out_time, t);
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_last_run_read(vm: *mut VmHandle, binding: *const c_char, out_read: *mut bool) -> Status {
    put(out_read, false);
    status(vm, |vm| {
        let name = unsafe { arg_str(binding, "binding") }?;
        put(out_read, vm.last_run_read(name)?);
        Ok(())
    })
}

/// Why the last run did not settle, or NULL when it did (or nothing is
/// loaded). Valid until the next call on the VM.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_unsettled_report(vm: *mut VmHandle) -> *const c_char {
    with_vm(vm, std::ptr::null(), |vm| {
        Ok(match vm.unsettled_report()? {
            Some(text) => {
                vm.unsettled_report = cstring_lossy(&text);
                vm.unsettled_report.as_ptr()
            }
            None => std::ptr::null(),
        })
    })
    .1
}

/// Register a handle class; `*out_class` is its index (the `number` of a
/// PB_HANDLE of this class, and `pb_builder_handle`'s `class_index`). Names
/// are unique per VM. The userdata belongs to the VM from here on, whatever
/// happens (as for `pb_vm_register_native`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_register_handle_class(
    vm: *mut VmHandle,
    name: *const c_char,
    is_valid: Option<crate::natives::PbHandleValidFn>,
    describe: Option<crate::natives::PbHandleDescribeFn>,
    userdata: *mut c_void,
    free_userdata: Option<PbFreeFn>,
    out_class: *mut u32,
) -> Status {
    let mut pending = free_userdata.map(|free| (free, userdata));
    let st = status(vm, |vm| {
        let name = unsafe { arg_str(name, "name") }?.to_string();
        let is_valid = is_valid.ok_or_else(|| BridgeError::invalid("is_valid callback is NULL"))?;
        if out_class.is_null() {
            return Err(BridgeError::invalid("out_class is NULL"));
        }
        if vm.env.handle_classes().iter().any(|c| c.name == name) {
            return Err(BridgeError::invalid(format!("a handle class `{name}` is already registered")));
        }
        if vm.env.handle_classes().len() > u16::MAX as usize {
            return Err(BridgeError::invalid("too many handle classes"));
        }
        pending = None;
        let class = crate::natives::host_handle_class(name, is_valid, describe, userdata, free_userdata);
        let id = vm.env.register_handle_class(class);
        // SAFETY: checked non-null above; the host passed a writable u32.
        unsafe { *out_class = id.0 as u32 };
        Ok(())
    });
    // A re-entrant call is rejected before the closure runs: the host keeps
    // its userdata (as for pb_vm_register_native).
    if st != Status::Reentrant
        && let Some((free, data)) = pending
    {
        // SAFETY: ownership passed to us and nothing else took it.
        unsafe { free(data) };
    }
    st
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_note_host_data_changed(vm: *mut VmHandle) -> Status {
    status(vm, |vm| {
        let stack = vm.loaded()?.stack_id;
        vm.env.note_host_data_changed(stack);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_note_class_changed(vm: *mut VmHandle, reads: u32) -> Status {
    status(vm, |vm| {
        let stack = vm.loaded()?.stack_id;
        vm.env
            .note_class_changed(stack, natives::classes_from_flags(reads));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_set_class_revision(vm: *mut VmHandle, reads: u32, revision: u64) -> Status {
    status(vm, |vm| {
        let stack = vm.loaded()?.stack_id;
        vm.env
            .set_class_revision(stack, natives::classes_from_flags(reads), revision);
        Ok(())
    })
}

/// The dependency classes and `never-replays` findings of the loaded
/// program, as text.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_dep_classes_report(vm: *mut VmHandle, all_modules: bool) -> *const c_char {
    with_vm(vm, std::ptr::null(), |vm| {
        let pid = vm.loaded()?.program_id;
        let program = vm
            .env
            .get_program(pid)
            .ok_or_else(|| BridgeError::invalid("no program loaded"))?;
        let text = vm.env.dep_classes_report(program, all_modules);
        vm.dep_classes_report = cstring_lossy(&text);
        Ok(vm.dep_classes_report.as_ptr())
    })
    .1
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_declare_native_params(
    vm: *mut VmHandle,
    name: *const c_char,
    params: *const c_char,
) -> Status {
    status(vm, |vm| {
        let name = unsafe { arg_str(name, "name") }?;
        let params = unsafe { arg_str(params, "params") }?;
        vm.env
            .declare_native_params_by_name(name, params)
            .map_err(BridgeError::invalid)
    })
}

// ── Loading ──────────────────────────────────────────────────────────────

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_load_file(vm: *mut VmHandle, path: *const c_char) -> Status {
    status(vm, |vm| {
        let path = unsafe { arg_str(path, "path") }?;
        vm.load_file(Path::new(path))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_load_source(
    vm: *mut VmHandle,
    source: *const c_char,
    name: *const c_char,
) -> Status {
    status(vm, |vm| {
        let source = unsafe { arg_str(source, "source") }?;
        let name = if name.is_null() {
            "<source>".to_string()
        } else {
            unsafe { arg_str(name, "name") }?.to_string()
        };
        vm.load(source, None, name)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_is_loaded(vm: *const VmHandle) -> bool {
    with_vm(vm as *mut VmHandle, false, |vm| Ok(vm.loaded.is_some())).1
}

// ── Bindings ─────────────────────────────────────────────────────────────

fn bind_with(
    vm: *mut VmHandle,
    name: *const c_char,
    make: impl FnOnce(&mut Vm) -> BResult<Value>,
) -> Status {
    status(vm, |vm| {
        let name = unsafe { arg_str(name, "name") }?;
        let v = make(vm)?;
        vm.bind_raw(name, v);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_set_float(vm: *mut VmHandle, name: *const c_char, v: f64) -> Status {
    bind_with(vm, name, |_| Ok(Value::Float(v)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_set_int(vm: *mut VmHandle, name: *const c_char, v: i64) -> Status {
    bind_with(vm, name, |_| Ok(Value::Int(v)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_set_bool(vm: *mut VmHandle, name: *const c_char, v: bool) -> Status {
    bind_with(vm, name, |_| Ok(Value::Bool(v)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_set_string(
    vm: *mut VmHandle,
    name: *const c_char,
    utf8: *const c_char,
) -> Status {
    bind_with(vm, name, |vm| {
        let s = unsafe { arg_str(utf8, "value") }?.to_string();
        Ok(Value::String(vm.env.heap_mut().alloc_string(s)))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_set_vec2(
    vm: *mut VmHandle,
    name: *const c_char,
    x: f64,
    y: f64,
) -> Status {
    bind_with(vm, name, |vm| Ok(vm.env.heap_mut().vec2_value(x, y)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_set_vec3(
    vm: *mut VmHandle,
    name: *const c_char,
    x: f64,
    y: f64,
    z: f64,
) -> Status {
    bind_with(vm, name, |vm| Ok(vm.env.heap_mut().vec3_value(x, y, z)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_set_floats(
    vm: *mut VmHandle,
    name: *const c_char,
    values: *const f64,
    n: usize,
) -> Status {
    bind_with(vm, name, |vm| {
        let items: Vec<Value> = if values.is_null() || n == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(values, n) }
                .iter()
                .map(|f| Value::Float(*f))
                .collect()
        };
        Ok(Value::List(vm.env.heap_mut().alloc_list(items)))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_set_value(
    vm: *mut VmHandle,
    name: *const c_char,
    value: *const Builder,
) -> Status {
    status(vm, |vm| {
        let name = unsafe { arg_str(name, "name") }?;
        if value.is_null() {
            return Err(BridgeError::invalid("value builder is NULL"));
        }
        let v = unsafe { &*value }.single()?.clone();
        vm.bind(name, v);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_clear_binding(vm: *mut VmHandle, name: *const c_char) -> Status {
    status(vm, |vm| {
        let name = unsafe { arg_str(name, "name") }?;
        let sym = vm.env.intern_symbol(name);
        vm.env.clear_binding(sym);
        Ok(())
    })
}

// ── petal-ui input ───────────────────────────────────────────────────────

fn input(vm: *mut VmHandle, ev: impl FnOnce() -> BResult<InputEvent>) -> Status {
    status(vm, |vm| {
        vm.input.event(ev()?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_input_mouse_move(vm: *mut VmHandle, x: i32, y: i32) -> Status {
    input(vm, || Ok(InputEvent::MouseMove { x, y }))
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_input_mouse_motion(vm: *mut VmHandle, dx: i32, dy: i32) -> Status {
    input(vm, || Ok(InputEvent::MouseRelative { dx, dy }))
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_input_mouse_button(vm: *mut VmHandle, button: u8, down: bool) -> Status {
    input(vm, || {
        Ok(if down {
            InputEvent::MouseDown { button }
        } else {
            InputEvent::MouseUp { button }
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_input_scroll(vm: *mut VmHandle, dx: f64, dy: f64) -> Status {
    input(vm, || Ok(InputEvent::Scroll { dx, dy }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_input_key(
    vm: *mut VmHandle,
    key: *const c_char,
    down: bool,
) -> Status {
    input(vm, || {
        let key = unsafe { arg_str(key, "key") }?;
        if !petal_ui::input::is_canonical_key(key) {
            return Err(BridgeError::invalid(
                petal_ui::input::non_canonical_key_error(key),
            ));
        }
        let key = key.to_string();
        Ok(if down {
            InputEvent::KeyDown { key }
        } else {
            InputEvent::KeyUp { key }
        })
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_input_text(vm: *mut VmHandle, utf8: *const c_char) -> Status {
    input(vm, || {
        let text = unsafe { arg_str(utf8, "text") }?.to_string();
        Ok(InputEvent::Text { text })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_input_modifiers(vm: *mut VmHandle, bits: u32) -> Status {
    input(vm, || {
        Ok(InputEvent::Modifiers(Modifiers {
            shift: bits & 1 != 0,
            ctrl: bits & 2 != 0,
            alt: bits & 4 != 0,
            cmd: bits & 8 != 0,
        }))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_key_is_canonical(key: *const c_char) -> bool {
    crate::ffi::guard(false, || match unsafe { arg_str(key, "key") } {
        Ok(k) => petal_ui::input::is_canonical_key(k),
        Err(_) => false,
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_apply_scenario(
    vm: *mut VmHandle,
    scenario: *const PbScenario,
    frame: usize,
    out_applied: *mut usize,
) -> Status {
    let (st, n) = with_vm(vm, 0, |vm| {
        if scenario.is_null() {
            return Err(BridgeError::invalid("scenario is NULL"));
        }
        // SAFETY: a non-null pb_scenario* came from pb_scenario_new.
        Ok(vm.apply_scenario(&unsafe { &*scenario }.scenario, frame))
    });
    put(out_applied, n);
    st
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_begin_frame(
    vm: *mut VmHandle,
    dt: f64,
    frame: i64,
    time_seconds: f64,
) -> Status {
    status(vm, |vm| {
        vm.begin_frame(dt, frame, time_seconds);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_set_dimensions(vm: *mut VmHandle, width: i32, height: i32) -> Status {
    status(vm, |vm| {
        petal_ui::input::bind_dimensions(&mut vm.env, width, height);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_set_seed(vm: *mut VmHandle, seed: u64) -> Status {
    status(vm, |vm| {
        vm.env.set_seed(seed);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_set_text_metrics(vm: *mut VmHandle, advance_ratio: f64) -> Status {
    status(vm, |vm| {
        petal_ui::draw::bind_text_metrics(&mut vm.env, advance_ratio);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_set_text_advances(
    vm: *mut VmHandle,
    advances: *const f64,
    n: usize,
) -> Status {
    status(vm, |vm| {
        let table: &[f64] = if advances.is_null() || n == 0 {
            &[]
        } else {
            // SAFETY: the caller passes `n` readable doubles.
            unsafe { std::slice::from_raw_parts(advances, n) }
        };
        petal_ui::text::bind_text_advance_table(&mut vm.env, table);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_set_text_vertical_metrics(
    vm: *mut VmHandle,
    baseline: f64,
    descent: f64,
    line_height: f64,
    cap_height: f64,
    x_height: f64,
) -> Status {
    status(vm, |vm| {
        let m = petal_ui::draw::VerticalMetrics {
            baseline,
            descent,
            line_height,
            cap_height,
            x_height,
        };
        petal_ui::draw::bind_text_vertical_metrics(&mut vm.env, &m);
        Ok(())
    })
}

// ── Running ──────────────────────────────────────────────────────────────

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_run(vm: *mut VmHandle) -> Status {
    status(vm, |vm| vm.run())
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_restart(vm: *mut VmHandle) -> Status {
    status(vm, |vm| vm.restart())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_call(
    vm: *mut VmHandle,
    function: *const c_char,
    args: *const Builder,
    out_result: *mut *const PbValue,
) -> Status {
    let (st, result) = with_vm(vm, std::ptr::null(), |vm| {
        let function = unsafe { arg_str(function, "function") }?;
        let args: Vec<HostValue> = if args.is_null() {
            Vec::new()
        } else {
            unsafe { &*args }.roots()?.to_vec()
        };
        vm.call(function, &args)
    });
    if st == Status::Ok {
        put(out_result, result);
    }
    st
}

/// Call a top-level function with JSON arguments (see [`Vm::call_json`]).
/// `args_json` may be NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_call_json(
    vm: *mut VmHandle,
    function: *const c_char,
    args_json: *const c_char,
    out_result: *mut *const PbValue,
) -> Status {
    let (st, result) = with_vm(vm, std::ptr::null(), |vm| {
        let function = unsafe { arg_str(function, "function") }?;
        let args = if args_json.is_null() {
            None
        } else {
            Some(unsafe { arg_str(args_json, "args_json") }?)
        };
        vm.call_json(function, args)
    });
    if st == Status::Ok {
        put(out_result, result);
    }
    st
}

/// A function's declared parameters as JSON (see [`Vm::function_json`]);
/// NULL (`PB_ERR_NOT_FOUND`) when the last run defined no such function.
/// Valid until the next call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_function_json(
    vm: *mut VmHandle,
    function: *const c_char,
) -> *const c_char {
    with_vm(vm, std::ptr::null(), |vm| {
        let function = unsafe { arg_str(function, "function") }?;
        vm.loaded()?;
        let json = vm.function_json(function).ok_or_else(|| {
            BridgeError::new(
                Status::NotFound,
                CallError::FunctionNotFound { name: function.to_string() }.to_string(),
            )
        })?;
        vm.function_json = cstring_lossy(&json.to_string());
        Ok(vm.function_json.as_ptr())
    })
    .1
}

/// Direct manipulation (see [`Vm::propose_edit`]). The response is
/// always written to `out_response_json` (valid until the next call); the
/// status is `PB_OK` for a report and the failure's code otherwise, with
/// the same message and phase in `pb_vm_last_error`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_propose_edit(
    vm: *mut VmHandle,
    request_json: *const c_char,
    out_response_json: *mut *const c_char,
) -> Status {
    put(out_response_json, std::ptr::null());
    status(vm, |vm| {
        let outcome = unsafe { arg_str(request_json, "request_json") }.and_then(|r| vm.propose_edit(r));
        let response = match &outcome {
            Ok(r) => r.clone(),
            // The bridge's own refusals (no program, not JSON) in the same shape.
            Err(e) => serde_json::json!({
                "error": true,
                "phase": if e.phase.is_empty() { "request" } else { e.phase.as_str() },
                "message": e.message,
            }),
        };
        vm.propose_json = cstring_lossy(&response.to_string());
        put(out_response_json, vm.propose_json.as_ptr());
        outcome?;
        if response["error"] != serde_json::Value::Bool(true) {
            return Ok(());
        }
        let phase = response["phase"].as_str().unwrap_or("").to_string();
        let code = if phase == "request" { Status::InvalidArg } else { Status::Runtime };
        let mut err = BridgeError::new(code, response["message"].as_str().unwrap_or("propose-edit failed"));
        err.phase = phase;
        Err(err)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_has_function(vm: *mut VmHandle, function: *const c_char) -> bool {
    with_vm(vm, false, |vm| {
        let function = unsafe { arg_str(function, "function") }?;
        Ok(vm.has_function(function))
    })
    .1
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_clear_views(vm: *mut VmHandle) {
    status(vm, |vm| {
        vm.clear_views();
        Ok(())
    });
}

// ── Output buffers ───────────────────────────────────────────────────────

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_drain(
    vm: *mut VmHandle,
    buffer: *const c_char,
    out: *mut PbValues,
) -> Status {
    let (st, values) = with_vm(vm, (std::ptr::null(), 0), |vm| {
        let buffer = unsafe { arg_str(buffer, "buffer") }?;
        let sym = vm.env.intern_symbol(buffer);
        let values = vm.env.take_output_buffer(sym);
        Ok(vm.keep_view(&values))
    });
    put(
        out,
        PbValues {
            items: values.0,
            count: values.1,
        },
    );
    st
}

/// Put `buffer` in segmented mode, or take it out.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_set_segmented(vm: *mut VmHandle, buffer: *const c_char, on: bool) -> Status {
    status(vm, |vm| {
        let buffer = unsafe { arg_str(buffer, "buffer") }?;
        vm.set_segmented(buffer, on);
        Ok(())
    })
}

/// Drain `buffer` as segments (see [`Vm::drain_segments`]).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_drain_segments(
    vm: *mut VmHandle,
    buffer: *const c_char,
    out: *mut PbSegments,
) -> Status {
    let (st, segments) = with_vm(vm, PbSegments::EMPTY, |vm| {
        let buffer = unsafe { arg_str(buffer, "buffer") }?;
        Ok(vm.drain_segments(buffer))
    });
    put(out, segments);
    st
}

/// Tag records of mostly-static literals with their template (the default)
/// or build every record untagged.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_set_record_templates(vm: *mut VmHandle, on: bool) -> Status {
    status(vm, |vm| {
        vm.env_mut().set_record_templates(on);
        Ok(())
    })
}

/// Forget which of `buffer`'s segments the host was given.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_reset_segments(vm: *mut VmHandle, buffer: *const c_char) -> Status {
    status(vm, |vm| {
        let buffer = unsafe { arg_str(buffer, "buffer") }?;
        vm.reset_segments(buffer);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_take_mouse_grab(vm: *mut VmHandle) -> i32 {
    with_vm(vm, -1, |vm| {
        Ok(match petal_ui::input::take_mouse_grab(&mut vm.env) {
            Some(true) => 1,
            Some(false) => 0,
            None => -1,
        })
    })
    .1
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_drain_draw(
    vm: *mut VmHandle,
    out_cmds: *mut *const PbDrawCmd,
    out_count: *mut usize,
) -> Status {
    let (st, (cmds, count)) = with_vm(vm, (std::ptr::null(), 0), |vm| {
        let commands = vm.draw_segments.take_draw_commands(&mut vm.env);
        let env = &vm.env;
        let sym = |s: petal::symbol::SymbolId| env.symbol_name(s).map(str::to_string);
        let names = Names {
            symbol: Some(&sym),
            handle_class: None,
        };
        let mut list = DrawList::default();
        list.cmds.reserve(commands.len());
        for c in &commands {
            list.push(c, env.heap(), &names);
        }
        let out = (list.cmds.as_ptr(), list.cmds.len());
        vm.draws.push(list);
        Ok(out)
    });
    put(out_cmds, cmds);
    put(out_count, count);
    st
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_set_draw_caps(vm: *mut VmHandle, caps: u32) -> Status {
    status(vm, |vm| {
        petal_ui::compose::set_host_caps(
            &mut vm.env,
            petal_ui::compose::HostCaps::from_bits(caps as i64),
        );
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_invalidate_layers(vm: *mut VmHandle) -> Status {
    status(vm, |vm| {
        petal_ui::compose::invalidate_caches(&mut vm.env);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_ui_targets(
    vm: *mut VmHandle,
    out_targets: *mut *const crate::draw::PbUiTarget,
    out_count: *mut usize,
) -> Status {
    let (st, (targets, count)) = with_vm(vm, (std::ptr::null(), 0), |vm| {
        let mut list = crate::draw::TargetList::default();
        for t in petal_ui::hit::targets(&mut vm.env) {
            list.push(&t);
        }
        let out = (list.targets.as_ptr(), list.targets.len());
        vm.ui_targets.push(list);
        Ok(out)
    });
    put(out_targets, targets);
    put(out_count, count);
    st
}

/// # Safety
/// `id` must be NULL or a NUL-terminated string; `out` NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_ui_target(
    vm: *mut VmHandle,
    id: *const c_char,
    out: *mut crate::draw::PbUiTarget,
) -> i32 {
    let (st, found) = with_vm(vm, None, |vm| {
        // SAFETY: the caller's contract on `id`.
        let id = unsafe { arg_str(id, "id") }?;
        Ok(petal_ui::hit::target(&mut vm.env, id).map(|t| {
            let mut list = crate::draw::TargetList::default();
            list.push(&t);
            let one = list.targets[0];
            vm.ui_targets.push(list);
            one
        }))
    });
    match (st, found) {
        (Status::Ok, Some(t)) => {
            put(out, t);
            1
        }
        (Status::Ok, None) => 0,
        _ => -1,
    }
}

// ── Hot reload ───────────────────────────────────────────────────────────

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_source_files(
    vm: *mut VmHandle,
    out_paths: *mut *const *const c_char,
    out_count: *mut usize,
) -> Status {
    let (st, (paths, count)) = with_vm(vm, (std::ptr::null(), 0), |vm| {
        vm.loaded()?;
        let paths: Vec<String> = vm
            .source_paths()
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        vm.source_files.set(paths);
        Ok((vm.source_files.ptrs.as_ptr(), vm.source_files.ptrs.len()))
    });
    put(out_paths, paths);
    put(out_count, count);
    st
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_sources_changed(vm: *mut VmHandle) -> bool {
    with_vm(vm, false, |vm| Ok(vm.sources_changed())).1
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_changed_sources(
    vm: *mut VmHandle,
    out_paths: *mut *const *const c_char,
    out_count: *mut usize,
) -> Status {
    let (st, (paths, count)) = with_vm(vm, (std::ptr::null(), 0), |vm| {
        let paths: Vec<String> = vm
            .changed_sources()
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        vm.changed_files.set(paths);
        Ok((vm.changed_files.ptrs.as_ptr(), vm.changed_files.ptrs.len()))
    });
    put(out_paths, paths);
    put(out_count, count);
    st
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_reload(vm: *mut VmHandle, out: *mut PbReloadResult) -> Status {
    let (st, r) = with_vm(vm, None, |vm| vm.reload().map(Some));
    if let Some(r) = r {
        put(out, r);
    }
    st
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_reload_source(
    vm: *mut VmHandle,
    source: *const c_char,
    out: *mut PbReloadResult,
) -> Status {
    let (st, r) = with_vm(vm, None, |vm| {
        let source = unsafe { arg_str(source, "source") }?;
        vm.reload_with(source).map(Some)
    });
    if let Some(r) = r {
        put(out, r);
    }
    st
}

/// Mirrors `pb_reload_kind`.
fn reload_kind(outcome: ReloadOutcome) -> i32 {
    match outcome {
        ReloadOutcome::Unchanged => 0,
        ReloadOutcome::Relocated => 1,
        ReloadOutcome::Patched => 2,
        ReloadOutcome::Recompiled => 3,
    }
}

/// The JSON `pb_vm_last_reload_json` hands out.
pub(super) fn reload_report_json(report: &ReloadReport) -> serde_json::Value {
    use petal::ast::Literal;
    use petal::source_diff::{ConstructEdit, ConstructKind, SourceChange};
    use serde_json::json;
    let literal = |l: &Literal| match l {
        Literal::Nil => serde_json::Value::Null,
        Literal::Bool(b) => json!(b),
        Literal::Int(n) => json!(n),
        Literal::Float(f) => json!(f),
        Literal::String(s) => json!(s),
    };
    let mut out = json!({
        "outcome": report.outcome.label(),
        "change": report.change.label(),
        "files": report.changed_files,
        "state_preserved": report.state_preserved,
        "state_dropped": report.state_dropped,
    });
    match &report.change {
        SourceChange::Values(values) => {
            out["values"] = values
                .iter()
                .map(|v| {
                    json!({
                        "path": v.path,
                        "tunable": v.config,
                        "config": v.config,
                        "old": literal(&v.old),
                        "new": literal(&v.new),
                        "line": v.new_span.start.line,
                    })
                })
                .collect();
        }
        SourceChange::Constructs(constructs) => {
            out["constructs"] = constructs
                .iter()
                .map(|c| {
                    json!({
                        "kind": match c.kind {
                            ConstructKind::Function => "fn",
                            ConstructKind::Let => "let",
                            ConstructKind::TunableLet => "tunable let",
                            ConstructKind::Const => "const",
                            ConstructKind::Var => "var",
                            ConstructKind::State => "state",
                            ConstructKind::Memo => "memo",
                            ConstructKind::Enum => "enum",
                            ConstructKind::Class => "class",
                            ConstructKind::Import => "import",
                            ConstructKind::Statement => "statement",
                        },
                        "name": c.name,
                        "edit": match c.edit {
                            ConstructEdit::Added => "added",
                            ConstructEdit::Removed => "removed",
                            ConstructEdit::Changed => "changed",
                        },
                        "line": c.span.start.line,
                    })
                })
                .collect();
        }
        SourceChange::Full(why) => out["reason"] = json!(why),
        SourceChange::None => {}
    }
    if let Some(why) = &report.fallback {
        out["fallback"] = json!(why);
    }
    // What became of the static values, and the stale seeds: present when
    // the program runs with the static-value cache.
    if let Some(statics) = &report.statics {
        out["statics"] = statics.to_json();
    }
    out
}

/// Diagnostics as the items of `pb_vm_diagnostics_json`.
pub(super) fn diagnostic_items(
    program: &petal::program::Program,
    diagnostics: &[petal::diagnostic::Diagnostic],
) -> Vec<serde_json::Value> {
    diagnostics
        .iter()
        .map(|d| {
            serde_json::json!({
                "severity": d.severity.label(),
                "message": d.message,
                "file": program.source_map.file_name_for_span(&d.span),
                "line": d.span.start.line,
                "column": d.span.start.column,
            })
        })
        .collect()
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_last_reload_kind(vm: *mut VmHandle) -> i32 {
    with_vm(vm, -1, |vm| {
        Ok(vm.last_reload.as_ref().map_or(-1, |r| reload_kind(r.outcome)))
    })
    .1
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_last_reload_json(vm: *mut VmHandle) -> *const c_char {
    with_vm(vm, std::ptr::null(), |vm| {
        let Some(report) = &vm.last_reload else {
            return Ok(std::ptr::null());
        };
        let mut json = reload_report_json(report);
        // What the edit introduced, as the items of pb_vm_diagnostics_json.
        let program = vm.loaded.as_ref().and_then(|l| vm.env.get_program(l.program_id));
        json["new_diagnostics"] = match program {
            Some(p) => diagnostic_items(p, &report.new_diagnostics).into(),
            None => serde_json::json!([]),
        };
        vm.reload_json = cstring_lossy(&json.to_string());
        Ok(vm.reload_json.as_ptr())
    })
    .1
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_set_tunable(
    vm: *mut VmHandle,
    file: *const c_char,
    path: *const c_char,
    value_json: *const c_char,
) -> Status {
    with_vm(vm, (), |vm| {
        let file = if file.is_null() {
            None
        } else {
            Some(PathBuf::from(unsafe { arg_str(file, "file") }?))
        };
        let path = unsafe { arg_str(path, "path") }?;
        let json = unsafe { arg_str(value_json, "value_json") }?;
        let value = petal::static_json::from_json(json)
            .map_err(|e| BridgeError::invalid(format!("value_json: {e}")))?;
        vm.set_tunable(file.as_deref(), path, &value)
    })
    .0
}

/// The old name of `pb_vm_set_tunable`, kept for hosts that still call it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_set_config(
    vm: *mut VmHandle,
    file: *const c_char,
    path: *const c_char,
    value_json: *const c_char,
) -> Status {
    unsafe { pb_vm_set_tunable(vm, file, path, value_json) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_source_text(vm: *mut VmHandle, file: *const c_char) -> *const c_char {
    with_vm(vm, std::ptr::null(), |vm| {
        vm.loaded()?;
        let file = if file.is_null() {
            None
        } else {
            Some(PathBuf::from(unsafe { arg_str(file, "file") }?))
        };
        let text = vm
            .source_text(file.as_deref())
            .ok_or_else(|| {
                BridgeError::new(Status::NotFound, "not a source file of the loaded program")
            })?
            .to_string();
        vm.source_text = cstring_lossy(&text);
        Ok(vm.source_text.as_ptr())
    })
    .1
}

// ── State and output tooling ─────────────────────────────────────────────

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_state_json(vm: *mut VmHandle) -> *const c_char {
    with_vm(vm, std::ptr::null(), |vm| {
        let l = vm.loaded()?;
        let map = vm.env.get_state_json(l.program_id, l.stack_id);
        let text = serde_json::Value::Object(map).to_string();
        vm.state_json = cstring_lossy(&text);
        Ok(vm.state_json.as_ptr())
    })
    .1
}

/// The whole state as a document `pb_vm_load_state` reads (see
/// [`Vm::save_state`]); NULL with no program loaded. Valid until the next
/// call.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_save_state(vm: *mut VmHandle) -> *const c_char {
    with_vm(vm, std::ptr::null(), |vm| {
        let text = vm.save_state()?;
        vm.saved_state = cstring_lossy(&text);
        Ok(vm.saved_state.as_ptr())
    })
    .1
}

/// What the entry script declares, as JSON (see [`Vm::declarations`]); NULL
/// with no program loaded. Valid until the next call to this function.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_declarations_json(vm: *mut VmHandle) -> *const c_char {
    with_vm(vm, std::ptr::null(), |vm| {
        let json = vm.declarations()?;
        vm.declarations_json = cstring_lossy(&json.to_string());
        Ok(vm.declarations_json.as_ptr())
    })
    .1
}

/// One top-level state variable in the storage encoding (see
/// [`Vm::state_slot`]). `*out` is NULL, with `PB_OK`, while the variable has
/// no value yet. Valid until the next call to this function.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_state_slot_json(
    vm: *mut VmHandle,
    name: *const c_char,
    out: *mut *const c_char,
) -> Status {
    put(out, std::ptr::null());
    status(vm, |vm| {
        let name = unsafe { arg_str(name, "name") }?;
        if let Some(text) = vm.state_slot(name)? {
            vm.state_slot_json = cstring_lossy(&text);
            put(out, vm.state_slot_json.as_ptr());
        }
        Ok(())
    })
}

/// Set one top-level state variable from the storage encoding (see
/// [`Vm::set_state_slot`]).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_set_state_slot_json(
    vm: *mut VmHandle,
    name: *const c_char,
    value_json: *const c_char,
) -> Status {
    status(vm, |vm| {
        let name = unsafe { arg_str(name, "name") }?;
        let value = unsafe { arg_str(value_json, "value_json") }?;
        vm.set_state_slot(name, value)
    })
}

/// Replace the state with a saved document (see [`Vm::load_state`]).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_load_state(vm: *mut VmHandle, document: *const c_char) -> Status {
    status(vm, |vm| {
        let document = unsafe { arg_str(document, "document") }?;
        vm.load_state(document)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_save_state_file(vm: *mut VmHandle, path: *const c_char) -> Status {
    status(vm, |vm| {
        let path = unsafe { arg_str(path, "path") }?;
        vm.save_state_file(Path::new(path))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_load_state_file(vm: *mut VmHandle, path: *const c_char) -> Status {
    status(vm, |vm| {
        let path = unsafe { arg_str(path, "path") }?;
        vm.load_state_file(Path::new(path))
    })
}

/// What the last save or load of state did, as JSON (see
/// [`Vm::state_report`]); "" before the first. Valid until the next save or
/// load. Unlike the other entry points this one leaves `pb_vm_last_error`
/// alone, so it can be read after a load that failed.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_state_report_json(vm: *const VmHandle) -> *const c_char {
    if vm.is_null() {
        return std::ptr::null();
    }
    // SAFETY: as in pb_vm_last_error.
    let handle = unsafe { &*vm };
    if handle.busy.get() {
        return std::ptr::null();
    }
    unsafe { &*handle.vm.get() }.state_report.as_ptr()
}

/// Turn call memoization on or off for this VM's runs (the
/// [`RunPolicy::memo`](petal::policy::RunPolicy::memo) switch; on by
/// default, or as `PETAL_POLICY` says). Memo pays off for UI-like programs
/// whose inputs mostly repeat frame to frame; a game whose inputs change
/// every frame runs faster without the bookkeeping. Output is the same
/// either way. Takes effect at the next run; the first run without memo
/// drops the records it leaves unvisited.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_set_memo(vm: *mut VmHandle, on: bool) -> Status {
    with_vm(vm, (), |vm| {
        let policy = vm.env.policy().with_memo(on);
        vm.env.set_policy(policy);
        Ok(())
    })
    .0
}

/// Whether call memoization is on (see [`pb_vm_set_memo`]).
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_memo(vm: *mut VmHandle) -> bool {
    with_vm(vm, false, |vm| Ok(vm.env.policy().memo)).1
}

/// Turn the static-value cache on or off for this VM's runs (the
/// [`OptFlags::static_cache`](petal::backend::OptFlags) switch; on by
/// default, or as `PETAL_POLICY` says). With it on, a top-level value that
/// depends on no dynamic data is built by the first run after a load or a
/// reload and kept for the runs after it. Output is the same either way.
/// Takes effect at the next run, which lowers the program again.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_set_static_cache(vm: *mut VmHandle, on: bool) -> Status {
    with_vm(vm, (), |vm| {
        vm.env.set_static_cache(on);
        Ok(())
    })
    .0
}

/// Whether runs keep static values right now (see
/// [`pb_vm_set_static_cache`]): the switch is on and nothing that reads
/// per-instruction results is.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_static_cache(vm: *mut VmHandle) -> bool {
    with_vm(vm, false, |vm| Ok(vm.env.static_cache_enabled())).1
}

/// Drop every static value the loaded program's stack keeps; the next run
/// builds them again. A reload drops only the ones the edit reaches. This is
/// for a host that changed something a native it registered `PB_FX_CONST`
/// answers from, which is the one thing the cache cannot see.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_clear_static_values(vm: *mut VmHandle) -> Status {
    with_vm(vm, (), |vm| {
        let stack = vm.loaded()?.stack_id;
        vm.env.clear_static_values(stack);
        Ok(())
    })
    .0
}

/// Whether a reload keeps the static values the edit cannot have changed
/// (`true`, the default) or rebuilds every one (`Env::set_static_follow`).
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_set_static_follow(vm: *mut VmHandle, on: bool) -> Status {
    with_vm(vm, (), |vm| {
        vm.env.set_static_follow(on);
        Ok(())
    })
    .0
}

/// How a slow static rebuild waits while `pb_vm_set_tunable` is driven
/// continuously (`Env::set_static_debounce`): a value whose last build took
/// at least `threshold_ms` keeps its old value for every tick after the
/// first of a drag, and is rebuilt by the first run that starts `quiet_ms`
/// after the last tick. A negative `threshold_ms` rebuilds on every tick.
/// The default is 4 and 150.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_set_static_debounce(
    vm: *mut VmHandle,
    threshold_ms: f64,
    quiet_ms: f64,
) -> Status {
    with_vm(vm, (), |vm| {
        let ms = |v: f64| std::time::Duration::from_secs_f64(v.max(0.0) / 1000.0);
        vm.env.set_static_debounce((threshold_ms >= 0.0).then(|| {
            petal::static_cache::StaticDebounce {
                threshold: ms(threshold_ms),
                quiet: ms(quiet_ms),
            }
        }));
        Ok(())
    })
    .0
}

/// Rebuild on the next run what a drag put off, without waiting for it to
/// pause (`Env::flush_static_rebuilds`): for a host that knows the drag
/// ended. Returns how many values were waiting; -1 with no program loaded.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_flush_static_rebuilds(vm: *mut VmHandle) -> i32 {
    with_vm(vm, -1, |vm| {
        let stack = vm.loaded()?.stack_id;
        Ok(vm.env.flush_static_rebuilds(stack) as i32)
    })
    .1
}

/// What the static-value cache holds for the loaded program, as JSON:
///
/// ```json
/// {"enabled": true, "slots": 12, "filled": 11, "runs": 4,
///  "skips": 96, "skipped_instructions": 4810, "clears": 1,
///  "rejected": [{"name": "ICONS", "at": "ui.ptl:12", "const": true,
///                "holds": "a function"}],
///  "warnings": ["const ICONS (ui.ptl:12) holds a function, ..."]}
/// ```
///
/// `rejected` lists every value that could not be kept and is therefore
/// built on every run; `warnings` is the same in words, and only what was
/// not handed out by an earlier call since the last load or reload, so a
/// host can log it after each frame and say each thing once. The counters
/// are since the stack was created. Valid until the next call.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_static_values_json(vm: *mut VmHandle) -> *const c_char {
    with_vm(vm, std::ptr::null(), |vm| {
        let stack = vm.loaded()?.stack_id;
        let warnings = vm.env.take_static_warnings(stack);
        let values = vm.env.static_values(stack).unwrap_or_default();
        let filled = values
            .slots
            .iter()
            .filter(|(_, s)| matches!(s, petal::env::StaticSlotState::Filled(_)))
            .count();
        let rejected: Vec<serde_json::Value> = values
            .slots
            .iter()
            .filter_map(|(info, state)| match state {
                petal::env::StaticSlotState::Rejected(what) => Some(serde_json::json!({
                    "name": info.name,
                    "at": info.at,
                    "const": info.is_const,
                    "holds": what,
                })),
                _ => None,
            })
            .collect();
        let text = serde_json::json!({
            "enabled": vm.env.static_cache_enabled(),
            "slots": values.slots.len(),
            "filled": filled,
            "runs": values.runs,
            "skips": values.stats.skips,
            "skipped_instructions": values.stats.skipped_instructions,
            "clears": values.stats.clears,
            "rejected": rejected,
            "warnings": warnings,
        })
        .to_string();
        vm.static_values_json = cstring_lossy(&text);
        Ok(vm.static_values_json.as_ptr())
    })
    .1
}

/// What the compile of the loaded program found and did not stop for,
/// rendered as `petal lint` prints it: "" when there is nothing, NULL with
/// no program loaded. `errors_only` leaves the warnings out. The finding a
/// host should always print is a `const` that is not constant: the program
/// loads and runs, with that binding built on every run as a `let` is. It
/// is judged against the natives this VM has registered, so only the host
/// can report it. Valid until the next call.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_diagnostics_text(vm: *mut VmHandle, errors_only: bool) -> *const c_char {
    with_vm(vm, std::ptr::null(), |vm| {
        let pid = vm.loaded()?.program_id;
        let text = if errors_only {
            vm.env.error_diagnostics_text(pid)
        } else {
            vm.env.diagnostics_text(pid)
        };
        vm.diagnostics_text = cstring_lossy(&text);
        Ok(vm.diagnostics_text.as_ptr())
    })
    .1
}

/// The same findings as [`pb_vm_diagnostics_text`], as JSON (see
/// [`Vm::diagnostics_json`]); NULL with no program loaded. Valid until the
/// next call.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_diagnostics_json(vm: *mut VmHandle) -> *const c_char {
    with_vm(vm, std::ptr::null(), |vm| {
        vm.loaded()?;
        let json = vm.diagnostics_json().unwrap_or(serde_json::Value::Null);
        vm.diagnostics_json = cstring_lossy(&json.to_string());
        Ok(vm.diagnostics_json.as_ptr())
    })
    .1
}

/// What the last reload introduced, as text (see
/// [`Vm::new_diagnostics_text`]); "" when nothing. Valid until the next
/// call.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_new_diagnostics_text(vm: *mut VmHandle, errors_only: bool) -> *const c_char {
    with_vm(vm, std::ptr::null(), |vm| {
        vm.loaded()?;
        vm.new_diagnostics_text = cstring_lossy(&vm.new_diagnostics_text(errors_only));
        Ok(vm.new_diagnostics_text.as_ptr())
    })
    .1
}

/// Turn the VM profiler on or off. Turning it on clears earlier counts.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_set_profiling(vm: *mut VmHandle, on: bool) -> Status {
    with_vm(vm, (), |vm| {
        vm.env.profile_mut().set_enabled(on);
        vm.profile_memo_start = vm.loaded.as_ref().and_then(|l| vm.env.memo_stats(l.stack_id));
        Ok(())
    })
    .0
}

/// The time at or above which a native call counts as slow in the profile
/// report's "native calls of N µs or longer" section. Kept across
/// pb_vm_set_profiling.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_set_profile_slow_native_us(vm: *mut VmHandle, microseconds: f64) -> Status {
    status(vm, |vm| {
        if !microseconds.is_finite() || microseconds < 0.0 {
            return Err(BridgeError::invalid("microseconds must be a finite number >= 0"));
        }
        vm.env.profile_mut().slow_native = std::time::Duration::from_secs_f64(microseconds / 1e6);
        Ok(())
    })
}

// ── Tests ────────────────────────────────────────────────────────────────

/// See [`Vm::tests_json`]. NULL with no program loaded. Valid until the next
/// call.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_tests_json(vm: *mut VmHandle) -> *const c_char {
    with_vm(vm, std::ptr::null(), |vm| {
        vm.tests_json = cstring_lossy(&vm.tests_json()?.to_string());
        Ok(vm.tests_json.as_ptr())
    })
    .1
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_test_begin(vm: *mut VmHandle, function: *const c_char) -> Status {
    status(vm, |vm| {
        let function = unsafe { arg_str(function, "function") }?;
        vm.test_begin(function)
    })
}

/// Returns a `pb_test_step` (0 finished, 1 suspended, 2 out of steps), or -1
/// on failure (no test in progress, no program).
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_test_resume(vm: *mut VmHandle, max_steps: u64) -> i32 {
    with_vm(vm, -1, |vm| {
        Ok(match vm.test_resume(max_steps)? {
            petal::env::TestStep::Finished(_) => 0,
            petal::env::TestStep::Suspended => 1,
            petal::env::TestStep::OutOfSteps => 2,
        })
    })
    .1
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_test_abort(vm: *mut VmHandle, why: *const c_char) -> Status {
    status(vm, |vm| {
        let why = if why.is_null() { "aborted by the host" } else { unsafe { arg_str(why, "why") }? };
        vm.test_abort(why)
    })
}

/// The result JSON, or NULL on failure. Valid until the next test finishes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_run_test(vm: *mut VmHandle, function: *const c_char) -> *const c_char {
    with_vm(vm, std::ptr::null(), |vm| {
        let function = unsafe { arg_str(function, "function") }?;
        vm.run_test(function)?;
        Ok(vm.test_result_json.as_ptr())
    })
    .1
}

/// "" before the first finished test. Does not touch `pb_vm_last_error`.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_test_result_json(vm: *const VmHandle) -> *const c_char {
    // SAFETY: as pb_vm_state_report_json — a read of a buffer no call in
    // progress can be replacing, since a busy VM is refused.
    match unsafe { vm.as_ref() } {
        Some(handle) if !handle.busy.get() => unsafe { &*handle.vm.get() }.test_result_json.as_ptr(),
        _ => c"".as_ptr(),
    }
}

/// The function of the test in progress, or NULL when there is none. Valid
/// until the next call.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_test_in_progress(vm: *mut VmHandle) -> *const c_char {
    with_vm(vm, std::ptr::null(), |vm| {
        Ok(match vm.test_in_progress().map(str::to_string) {
            Some(f) => {
                vm.test_in_progress = cstring_lossy(&f);
                vm.test_in_progress.as_ptr()
            }
            None => std::ptr::null(),
        })
    })
    .1
}

/// See [`Vm::take_expect_failures`]. NULL with no program loaded. Valid
/// until the next call.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_take_expect_failures_json(vm: *mut VmHandle) -> *const c_char {
    with_vm(vm, std::ptr::null(), |vm| {
        vm.expect_failures_json = cstring_lossy(&vm.take_expect_failures()?.to_string());
        Ok(vm.expect_failures_json.as_ptr())
    })
    .1
}

/// The profiler's report for the loaded program since profiling was turned on.
#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_profile_report(vm: *mut VmHandle, top_n: usize) -> *const c_char {
    with_vm(vm, std::ptr::null(), |vm| {
        let (pid, stack) = (vm.loaded()?.program_id, vm.loaded()?.stack_id);
        let mut text = vm.env.profile_report(pid, None, top_n);
        if let Some(now) = vm.env.memo_stats(stack) {
            let was = vm.profile_memo_start.unwrap_or_default();
            let d = |a: u64, b: u64| a.saturating_sub(b);
            text.push_str(&format!(
                "\n  memo (call memoization, over the measured runs):\n    \
                 hits {}  misses {}  records {}  inlined {}  effectful {}  cold {}  tiny {}  evicted {}\n    \
                 static skips {}  static args {}  commands re-issued {}\n",
                d(now.hits, was.hits),
                d(now.misses, was.misses),
                d(now.records, was.records),
                d(now.inlined, was.inlined),
                d(now.effectful, was.effectful),
                d(now.cold, was.cold),
                d(now.tiny, was.tiny),
                d(now.evicted, was.evicted),
                d(now.static_skips, was.static_skips),
                d(now.static_args, was.static_args),
                d(now.commands, was.commands),
            ));
        }
        vm.profile_report = cstring_lossy(&text);
        Ok(vm.profile_report.as_ptr())
    })
    .1
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_vm_get_state(
    vm: *mut VmHandle,
    name: *const c_char,
    out: *mut *const PbValue,
) -> Status {
    let (st, v) = with_vm(vm, std::ptr::null(), |vm| {
        let name = unsafe { arg_str(name, "name") }?;
        let l = vm.loaded()?;
        let (pid, stack) = (l.program_id, l.stack_id);
        let key = vm
            .env
            .state_key_names(pid)
            .into_iter()
            .find_map(|(k, n)| (n == name).then_some(k))
            .ok_or_else(|| {
                BridgeError::new(Status::NotFound, format!("no state variable `{name}`"))
            })?;
        let value = vm.env.get_state(stack, key).ok_or_else(|| {
            BridgeError::new(
                Status::NotFound,
                format!("state variable `{name}` has no value yet"),
            )
        })?;
        // A `state var` is stored as a cell: hand out what it holds.
        let value = match value {
            Value::Cell(id) => vm.env.heap().cell_read(id),
            v => v,
        };
        Ok(vm.keep_view(&[value]).0)
    });
    put(out, v);
    st
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_vm_take_output(
    vm: *mut VmHandle,
    out_lines: *mut *const *const c_char,
    out_count: *mut usize,
) -> Status {
    let (st, (lines, count)) = with_vm(vm, (std::ptr::null(), 0), |vm| {
        let lines = vm.env.take_output();
        vm.output_lines.set(lines);
        Ok((vm.output_lines.ptrs.as_ptr(), vm.output_lines.ptrs.len()))
    });
    put(out_lines, lines);
    put(out_count, count);
    st
}

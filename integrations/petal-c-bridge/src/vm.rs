//! `pb_vm`: one Petal `Env` with one loaded program and its stack, plus the
//! petal-ui input state and every buffer the bridge hands out to C.
//!
//! Every `pb_vm_*` entry point goes through [`with_vm`], which
//! - rejects NULL,
//! - rejects re-entry (a host native calling back into its own VM mid-run),
//! - catches panics and reports them as `PB_ERR_PANIC`,
//! - and publishes failures as the VM's `pb_vm_last_error`.

use std::cell::{Cell, UnsafeCell};
use std::ffi::{CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use petal::env::{ConfigSetError, Env, ReloadOutcome, ReloadReport};
use petal::static_value::StaticValue;
use petal::error::CallError;
use petal::program::ProgramId;
use petal::source_watch::SourceWatch;
use petal::stack::StackKey;
use petal::value::Value;
use petal_ui::input::{InputEvent, InputState, Modifiers};

use crate::builder::{self, Builder, HostValue};
use crate::draw::{DrawList, PbDrawCmd};
use crate::ffi::{
    BResult, BridgeError, PbError, PublishedError, Status, arg_str, cstring_lossy, panic_message,
};
use crate::natives::{self, HostCallback, PbFreeFn, PbNativeFn};
use crate::scenario::PbScenario;
use crate::view::{Names, PbValue, ViewArena};
use crate::watch::BrokenWatch;

/// The loaded program.
struct Loaded {
    program_id: ProgramId,
    stack_id: StackKey,
    /// Entry file path, when loaded from a file (drives `pb_vm_reload`).
    entry_path: Option<PathBuf>,
    /// The entry source as last compiled (what `declarations` reads).
    entry_source: String,
    /// Label for errors in the entry file (its path, or the source name).
    entry_name: String,
    /// Stamps of every source file at the last (re)load attempt.
    watch: SourceWatch,
}

/// Mirrors `pb_values`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PbValues {
    pub items: *const PbValue,
    pub count: usize,
}

/// Mirrors `pb_seg_entry`: a fresh value (`segment` 0) or a segment
/// reference (its serial).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PbSegEntry {
    pub segment: u64,
    pub value: *const PbValue,
}

/// Mirrors `pb_segment`: one definition.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PbSegment {
    pub scope: u64,
    pub serial: u64,
    pub entries: *const PbSegEntry,
    pub count: usize,
}

/// Mirrors `pb_segments`: one drain of a segmented buffer.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PbSegments {
    pub entries: *const PbSegEntry,
    pub count: usize,
    pub defined: *const PbSegment,
    pub defined_count: usize,
    pub dropped: *const u64,
    pub dropped_count: usize,
}

impl PbSegments {
    const EMPTY: PbSegments = PbSegments {
        entries: std::ptr::null(),
        count: 0,
        defined: std::ptr::null(),
        defined_count: 0,
        dropped: std::ptr::null(),
        dropped_count: 0,
    };
}

/// The arrays behind one `PbSegments`, kept until the views are cleared.
/// Pointers target the heap buffers, so moving this is fine.
#[derive(Default)]
struct SegmentsView {
    entries: Vec<PbSegEntry>,
    defined: Vec<PbSegment>,
    def_entries: Vec<Vec<PbSegEntry>>,
    dropped: Vec<u64>,
}

/// Mirrors `pb_reload_result`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PbReloadResult {
    pub state_preserved: u32,
    pub state_dropped: u32,
}

/// A list of C strings handed out to the host, kept alive until replaced.
#[derive(Default)]
struct CStrList {
    owned: Vec<CString>,
    ptrs: Vec<*const c_char>,
}

impl CStrList {
    fn set<I: IntoIterator<Item = String>>(&mut self, items: I) {
        self.owned = items.into_iter().map(|s| cstring_lossy(&s)).collect();
        self.ptrs = self.owned.iter().map(|c| c.as_ptr()).collect();
    }
}

/// One Petal `Env` with one loaded program and its stack: what a `pb_vm*`
/// points at. Rust hosts (a crate linking this one as an rlib) can drive it
/// directly through its `pub` methods instead of the C entry points.
pub struct Vm {
    env: Env,
    loaded: Option<Loaded>,
    /// Set by a failed `load_file` or a failed reload of a file-loaded
    /// program, cleared by the next successful one: while it is set, it is
    /// what `sources_changed` / `changed_sources` poll (see `watch.rs`).
    broken: Option<BrokenWatch>,
    input: InputState,
    last_error: Option<Box<PublishedError>>,
    // Everything below is handed out to C and lives until the documented
    // invalidation point. C pointers target the heap buffers *inside* these
    // values, so moving the values themselves (e.g. as the Vecs grow) is fine.
    views: Vec<ViewArena>,
    /// The decoded record templates the drains share (`view::TemplateCache`):
    /// a template's static fields are decoded once for the life of the VM,
    /// not once per drain. Trimmed only when the views are cleared.
    templates: crate::view::TemplateCache,
    segment_views: Vec<SegmentsView>,
    draws: Vec<DrawList>,
    ui_targets: Vec<crate::draw::TargetList>,
    source_files: CStrList,
    changed_files: CStrList,
    output_lines: CStrList,
    state_json: CString,
    /// How the last successful reload or `set_tunable` was carried out.
    last_reload: Option<ReloadReport>,
    reload_json: CString,
    source_text: CString,
    profile_report: CString,
    dep_classes_report: CString,
    static_values_json: CString,
    diagnostics_text: CString,
    diagnostics_json: CString,
    new_diagnostics_text: CString,
    saved_state: CString,
    /// What the last `save_state` / `load_state` did (`pb_vm_state_report_json`).
    state_report: CString,
    function_json: CString,
    /// `pb_vm_declarations_json` / `pb_vm_state_slot_json`.
    declarations_json: CString,
    state_slot_json: CString,
    /// The last `pb_vm_propose_edit` response.
    propose_json: CString,
    tests_json: CString,
    test_result_json: CString,
    test_in_progress: CString,
    expect_failures_json: CString,
    /// The binding `pb_vm_run_needed` last named, and `pb_vm_unsettled_report`'s text.
    run_needed_binding: CString,
    unsettled_report: CString,
    /// The memo counters when profiling was last turned on: the report shows
    /// what the measured runs added.
    profile_memo_start: Option<petal::memo::MemoStats>,
    package_name: CString,
    /// The last `pb_vm_verify_interface` report.
    interface_report: CString,
    /// Host counters watched per class (`pb_vm_watch_class`), shared with
    /// the effect and command callbacks that compare them in the call.
    watches: natives::Watches,
    /// Decoded draw commands per memo segment, for `pb_vm_drain_draw` on a
    /// segmented `draw_commands` buffer (a flat drain otherwise).
    draw_segments: petal_ui::draw_segments::DrawSegments,
}

/// The allocation behind `pb_vm*`. The busy flag lives outside the
/// `UnsafeCell` so a re-entrant call can be detected without creating a
/// second `&mut Vm`.
pub struct VmHandle {
    busy: Cell<bool>,
    vm: UnsafeCell<Vm>,
}

impl Default for Vm {
    fn default() -> Self {
        Self::new()
    }
}

impl Vm {
    /// A VM with the petal-ui natives and the `ui` package registered; a
    /// script reaches them with `import ui`.
    pub fn new() -> Vm {
        // Echo is off (an `Env`'s default): scripts print through
        // take_output, and the host decides where it goes.
        let mut env = Env::new();
        petal_ui::register_all(&mut env);
        Vm {
            env,
            loaded: None,
            broken: None,
            input: InputState::new(),
            last_error: None,
            views: Vec::new(),
            templates: Default::default(),
            segment_views: Vec::new(),
            draws: Vec::new(),
            ui_targets: Vec::new(),
            source_files: CStrList::default(),
            changed_files: CStrList::default(),
            output_lines: CStrList::default(),
            state_json: CString::default(),
            last_reload: None,
            reload_json: CString::default(),
            source_text: CString::default(),
            profile_report: CString::default(),
            dep_classes_report: CString::default(),
            static_values_json: CString::default(),
            diagnostics_text: CString::default(),
            diagnostics_json: CString::default(),
            new_diagnostics_text: CString::default(),
            saved_state: CString::default(),
            state_report: CString::default(),
            function_json: CString::default(),
            declarations_json: CString::default(),
            state_slot_json: CString::default(),
            propose_json: CString::default(),
            tests_json: CString::default(),
            test_result_json: CString::default(),
            test_in_progress: CString::default(),
            expect_failures_json: CString::default(),
            run_needed_binding: CString::default(),
            unsettled_report: CString::default(),
            profile_memo_start: None,
            package_name: CString::default(),
            interface_report: CString::default(),
            watches: Default::default(),
            draw_segments: Default::default(),
        }
    }

    /// The VM's `Env`, for anything the bridge does not wrap.
    pub fn env(&self) -> &Env {
        &self.env
    }

    pub fn env_mut(&mut self) -> &mut Env {
        &mut self.env
    }

    /// petal-ui input state; events fed here are promoted by `begin_frame`.
    pub fn input_mut(&mut self) -> &mut InputState {
        &mut self.input
    }

    /// The loaded program and its stack, if any.
    pub fn program(&self) -> Option<(ProgramId, StackKey)> {
        self.loaded.as_ref().map(|l| (l.program_id, l.stack_id))
    }

    fn loaded(&self) -> BResult<&Loaded> {
        self.loaded
            .as_ref()
            .ok_or_else(|| BridgeError::new(Status::NotLoaded, "no program is loaded"))
    }

    fn clear_views(&mut self) {
        self.views.clear();
        // Nothing points into the template cache now.
        self.templates.trim();
        self.segment_views.clear();
        self.draws.clear();
        self.ui_targets.clear();
    }

    /// Decode `values` into a new arena kept until the next clear.
    fn keep_view(&mut self, values: &[Value]) -> (*const PbValue, usize) {
        let env = &self.env;
        let sym = |s: petal::symbol::SymbolId| env.symbol_name(s).map(str::to_string);
        let class = |c: u16| env.handle_classes().get(c as usize).map(|h| h.name.clone());
        let names = Names {
            symbol: Some(&sym),
            handle_class: Some(&class),
        };
        let mut arena = ViewArena::with_templates(self.templates.clone());
        let first = arena.decode(values, env.heap(), &names);
        arena.finish();
        let p = arena.node_ptr(first);
        self.views.push(arena);
        (p, values.len())
    }

    /// Put output buffer `buffer` in segmented mode, or take it out (see
    /// `petal::output_segments`).
    pub fn set_segmented(&mut self, buffer: &str, on: bool) {
        if buffer == petal_ui::draw::DRAW_COMMANDS_SYMBOL {
            // petal-ui's draw buffer: `pb_vm_drain_draw` keeps its segments.
            match on {
                true => self.draw_segments.enable(&mut self.env),
                false => self.draw_segments.disable(&mut self.env),
            }
            return;
        }
        let sym = self.env.intern_symbol(buffer);
        self.env.set_output_segmented(sym, on);
    }

    /// Forget which segments of `buffer` the host was given: the next drain
    /// defines every segment it references again.
    pub fn reset_segments(&mut self, buffer: &str) {
        if buffer == petal_ui::draw::DRAW_COMMANDS_SYMBOL {
            self.draw_segments.reset(&mut self.env);
            return;
        }
        let sym = self.env.intern_symbol(buffer);
        self.env.reset_output_segments(sym);
    }

    /// Drain `buffer` as segments, decoded: the frame's entries, the
    /// definitions the host has not been given (children first), and the
    /// serials it may forget. Valid until the views are cleared.
    pub fn drain_segments(&mut self, buffer: &str) -> PbSegments {
        let sym = self.env.intern_symbol(buffer);
        let frame = self.env.take_output_segments(sym);
        // Every fresh value, top level first and then each definition's, is
        // decoded into one arena; entries point at its roots in that order.
        use petal::output_segments::SegItem;
        fn fresh(items: &[SegItem]) -> impl Iterator<Item = Value> + '_ {
            items.iter().filter_map(|i| match i {
                SegItem::Value(v) => Some(*v),
                SegItem::Segment(_) => None,
            })
        }
        let values: Vec<Value> = fresh(&frame.items)
            .chain(frame.defined.iter().flat_map(|d| fresh(&d.items)))
            .collect();
        let (roots, _) = self.keep_view(&values);
        let mut next = 0usize;
        let mut entries = |items: &[SegItem]| -> Vec<PbSegEntry> {
            items
                .iter()
                .map(|i| match i {
                    SegItem::Value(_) => {
                        // SAFETY: `roots` holds `values.len()` contiguous
                        // nodes, one per fresh value, in this order.
                        let value = unsafe { roots.add(next) };
                        next += 1;
                        PbSegEntry { segment: 0, value }
                    }
                    SegItem::Segment(serial) => PbSegEntry {
                        segment: *serial,
                        value: std::ptr::null(),
                    },
                })
                .collect()
        };
        let mut view = SegmentsView {
            entries: entries(&frame.items),
            ..Default::default()
        };
        view.def_entries = frame.defined.iter().map(|d| entries(&d.items)).collect();
        view.defined = frame
            .defined
            .iter()
            .zip(&view.def_entries)
            .map(|(d, e)| PbSegment {
                scope: d.id,
                serial: d.serial,
                entries: e.as_ptr(),
                count: e.len(),
            })
            .collect();
        view.dropped = frame.dropped;
        let out = PbSegments {
            entries: view.entries.as_ptr(),
            count: view.entries.len(),
            defined: view.defined.as_ptr(),
            defined_count: view.defined.len(),
            dropped: view.dropped.as_ptr(),
            dropped_count: view.dropped.len(),
        };
        self.segment_views.push(view);
        out
    }

    /// Materialize host values onto the default heap.
    fn host_values(&mut self, values: &[HostValue]) -> Vec<Value> {
        let syms = builder::intern_symbols(values, |s| self.env.intern_symbol(s));
        builder::materialize(values, self.env.heap_mut(), &syms)
    }

    fn bind(&mut self, name: &str, value: HostValue) {
        let v = self
            .host_values(std::slice::from_ref(&value))
            .pop()
            .unwrap_or(Value::Nil);
        let sym = self.env.intern_symbol(name);
        self.env.set_binding(sym, v);
    }

    fn bind_raw(&mut self, name: &str, v: Value) {
        let sym = self.env.intern_symbol(name);
        self.env.set_binding(sym, v);
    }

    // ── Loading ─────────────────────────────────────────────────────────

    /// Compile `source` and make it the program, with a fresh stack.
    /// `origin` is the entry file (imports resolve next to it, and it is
    /// watched for hot reload); `entry_name` labels its errors.
    pub fn load(&mut self, source: &str, origin: Option<&Path>, entry_name: String) -> BResult<()> {
        let program_id = self
            .env
            .load_program_diag(source, origin)
            .map_err(|e| BridgeError::from_load(&e, &entry_name))?;
        let stack_id = self
            .env
            .create_stack(program_id)
            .map_err(|e| BridgeError::runtime(e, &entry_name))?;
        self.clear_views();
        self.loaded = Some(Loaded {
            program_id,
            stack_id,
            entry_path: origin.map(Path::to_path_buf),
            entry_source: source.to_string(),
            entry_name,
            watch: self.env.watch_program_sources(program_id, origin),
        });
        self.broken = None;
        self.last_reload = None;
        Ok(())
    }

    /// Read `path` and [`load`](Self::load) it. On failure (unreadable file
    /// or compile error) the VM watches for a fix: `sources_changed()`
    /// reports an edit to the entry file or to any `.ptl` file under its
    /// directory, and [`reload`](Self::reload) retries this load.
    pub fn load_file(&mut self, path: &Path) -> BResult<()> {
        // Through the Env's file layer (a session installed for the
        // process, say), as its imports are and as its watch stamps.
        let result = match self.env.source_fs().read_text(path) {
            Ok(source) => self.load(&source, Some(path), path.display().to_string()),
            Err(e) => Err(BridgeError::new(
                Status::Io,
                format!("cannot read {}: {e}", path.display()),
            )),
        };
        if result.is_err() {
            self.broken = Some(BrokenWatch::new(path, Vec::new(), true));
        }
        result
    }

    /// A reload of the file-loaded program failed: watch for a fix beyond
    /// the program's own files (see `watch.rs`).
    fn mark_reload_broken(&mut self) {
        let entry = self.loaded.as_ref().and_then(|l| l.entry_path.clone());
        if let Some(entry) = entry {
            self.broken = Some(BrokenWatch::new(&entry, self.source_paths(), false));
        }
    }

    /// Every source file of the loaded program: the entry file, then each
    /// module with a filesystem origin, without duplicates.
    pub fn source_paths(&self) -> Vec<PathBuf> {
        match &self.loaded {
            Some(l) => self
                .env
                .program_source_paths(l.program_id, l.entry_path.as_deref()),
            None => Vec::new(),
        }
    }

    /// Re-stamp the source files as of now (a (re)load attempt looked at them).
    fn refresh_watch(&mut self) {
        if let Some(l) = &mut self.loaded {
            l.watch = self
                .env
                .watch_program_sources(l.program_id, l.entry_path.as_deref());
        }
    }

    /// Whether any source file changed (modification time or length),
    /// appeared or disappeared since the last load or reload attempt. After
    /// a failed `load_file` or a failed reload of a file-loaded program, the
    /// watched set also covers every `.ptl` file under the entry file's
    /// directory, including new ones, until a load or reload succeeds.
    pub fn sources_changed(&self) -> bool {
        match &self.broken {
            Some(b) => b.changed(),
            None => self.loaded.as_ref().is_some_and(|l| l.watch.changed()),
        }
    }

    /// The source files [`sources_changed`](Self::sources_changed) would
    /// report, in [`source_paths`](Self::source_paths) order: what a host
    /// names in its "reloaded ..." message, or uses to decide which of its
    /// own caches a reload invalidates. While broken (see
    /// [`sources_changed`](Self::sources_changed)): the entry file first,
    /// then any other watched file, then new `.ptl` files. Empty when
    /// nothing changed or nothing is watched.
    pub fn changed_sources(&self) -> Vec<PathBuf> {
        match &self.broken {
            Some(b) => b.changed_paths(),
            None => self
                .loaded
                .as_ref()
                .map(|l| l.watch.changed_paths())
                .unwrap_or_default(),
        }
    }

    /// Bring the program up to date with `source` as its entry file's text
    /// (keeping the file origin) and with its module files as they are now.
    /// Only the work the edit calls for is done (`Env::reload_program`): a
    /// layout or comment edit moves source positions, a value edit writes
    /// constants in place, anything else recompiles and swaps the program in
    /// with `transfer_state`. [`last_reload`](Self::last_reload) says which.
    /// On a compile error the old program stays loaded.
    pub fn reload_with(&mut self, source: &str) -> BResult<PbReloadResult> {
        let l = self.loaded()?;
        let (stack, origin, name) = (l.stack_id, l.entry_path.clone(), l.entry_name.clone());
        let report = match self.env.reload_program(stack, source, origin.as_deref()) {
            Ok(report) => report,
            Err(e) => {
                // This version of the files has been looked at: don't report
                // it as changed again until it is edited.
                self.refresh_watch();
                self.mark_reload_broken();
                return Err(BridgeError::from_load(&e, &name));
            }
        };
        self.clear_views();
        if let Some(l) = &mut self.loaded {
            l.entry_source = source.to_string();
        }
        // The new program may import a different set of files.
        self.refresh_watch();
        self.broken = None;
        let result = PbReloadResult {
            state_preserved: report.state_preserved as u32,
            state_dropped: report.state_dropped as u32,
        };
        self.last_reload = Some(report);
        Ok(result)
    }

    /// What the last successful [`reload`](Self::reload) /
    /// [`reload_with`](Self::reload_with) / [`set_tunable`](Self::set_tunable)
    /// did. `None` before the first one.
    pub fn last_reload(&self) -> Option<&ReloadReport> {
        self.last_reload.as_ref()
    }

    /// Set one value of a top-level binding in the running program, without
    /// touching the file (`Env::set_config_value`): `path` is a binding path
    /// (`POST.effects[2].amount`), `value` what it should read, `file` the
    /// source file holding the binding (`None` finds it). The running text
    /// of that file ([`source_text`](Self::source_text)) takes the edit, so
    /// writing it to disk later is a reload with nothing to do.
    ///
    /// For `let SPEED = tunable(4.0, 0, 10)`, `SPEED` sets the 4.0. The value
    /// is not clamped to the bounds.
    pub fn set_tunable(
        &mut self,
        file: Option<&Path>,
        path: &str,
        value: &StaticValue,
    ) -> BResult<()> {
        let stack = self.loaded()?.stack_id;
        let report = self
            .env
            .set_config_value(stack, file, path, value)
            .map_err(|e| {
                let code = match &e {
                    ConfigSetError::NotFound(_) => Status::NotFound,
                    ConfigSetError::Invalid(_) => Status::InvalidArg,
                    ConfigSetError::NeedsReload(_) => Status::NeedsReload,
                };
                BridgeError::new(code, e.to_string())
            })?;
        if report.outcome != ReloadOutcome::Unchanged {
            self.clear_views();
        }
        self.last_reload = Some(report);
        Ok(())
    }

    /// The old name of [`set_tunable`](Self::set_tunable), kept for hosts
    /// that still call it.
    pub fn set_config(
        &mut self,
        file: Option<&Path>,
        path: &str,
        value: &StaticValue,
    ) -> BResult<()> {
        self.set_tunable(file, path, value)
    }

    /// The text the running program holds for a source file (`None`: the
    /// entry file): what it was compiled from, plus every
    /// [`set_tunable`](Self::set_tunable) since.
    pub fn source_text(&self, file: Option<&Path>) -> Option<&str> {
        let l = self.loaded.as_ref()?;
        // The entry file can be named by its path too.
        let entry = l.entry_path.as_deref();
        let file = file.filter(|f| {
            entry.is_none_or(|e| {
                petal::module::canonical_path(e) != petal::module::canonical_path(f)
            })
        });
        self.env.program_source(l.program_id, file)
    }

    /// Re-read the entry file and [`reload_with`](Self::reload_with) it.
    /// After a failed [`load_file`](Self::load_file) there is no program to
    /// carry state from: this retries that load (fresh state; the result
    /// counts nothing preserved or dropped).
    pub fn reload(&mut self) -> BResult<PbReloadResult> {
        if let Some(entry) = self.broken.as_ref().filter(|b| b.retry_load).map(|b| b.entry.clone()) {
            self.load_file(&entry)?;
            return Ok(PbReloadResult {
                state_preserved: 0,
                state_dropped: 0,
            });
        }
        let path = self.loaded()?.entry_path.clone().ok_or_else(|| {
            BridgeError::invalid("pb_vm_reload needs a program loaded with pb_vm_load_file")
        })?;
        let source = match self.env.source_fs().read_text(&path) {
            Ok(s) => s,
            Err(e) => {
                self.refresh_watch();
                self.mark_reload_broken();
                return Err(BridgeError::new(
                    Status::Io,
                    format!("cannot read {}: {e}", path.display()),
                ));
            }
        };
        self.reload_with(&source)
    }

    // ── Running ─────────────────────────────────────────────────────────

    /// Run one frame: clear output buffers and canvas ids, reset the stack
    /// and run the whole program.
    pub fn run(&mut self) -> BResult<()> {
        let l = self.loaded()?;
        let (stack, name) = (l.stack_id, l.entry_name.clone());
        self.clear_views();
        // A fresh frame: nothing left over from the last run (or a run that
        // errored half way) may be mistaken for this frame's output.
        for sym in self.env.output_channels() {
            self.env.clear_output_buffer(sym);
        }
        petal_ui::draw::reset_canvas_ids(&mut self.env);
        self.note_watched_changes(stack);
        self.env
            .reset_stack(stack)
            .map_err(|e| BridgeError::runtime(e, &name))?;
        if let Err(e) = self.env.run(stack) {
            // A run that fails stops with its frames still pushed. The next
            // run resets them, but a function called before that (a hook, an
            // agent tool) would run on top of them and list them in the
            // trace of its own failure.
            let _ = self.env.reset_stack(stack);
            return Err(BridgeError::runtime(e, &name));
        }
        Ok(())
    }

    // ── The frame gate ──────────────────────────────────────────────────

    /// Whether running now could produce a different result from the last
    /// run, and why (`None`: running again would reproduce it, so a host may
    /// skip the frame and keep the last run's output). Ask after binding the
    /// frame's inputs and before `run`. Watched class counters are applied
    /// first, as `run` applies them, so a watched class that moved is seen.
    pub fn run_needed(&mut self) -> BResult<Option<petal::run_deps::RunReason>> {
        let stack = self.loaded()?.stack_id;
        self.note_watched_changes(stack);
        Ok(self.env.run_needed_reason(stack))
    }

    /// Make the next `run_needed` answer yes (cleared by the next run).
    pub fn invalidate_run(&mut self) -> BResult<()> {
        let stack = self.loaded()?.stack_id;
        self.env.invalidate_run(stack);
        Ok(())
    }

    /// When the last run's answers to clock questions (`before(t)`,
    /// `phase(p)`) stop holding, on the clock the script reads; `None` when
    /// it asked none.
    pub fn next_deadline(&self) -> BResult<Option<f64>> {
        Ok(self.env.next_deadline(self.loaded()?.stack_id))
    }

    /// Whether the last completed run read the binding `name`. A host that
    /// changes a binding every frame (a tick count, a clock) asks this: a
    /// run that read it is needed again next frame.
    pub fn last_run_read(&mut self, name: &str) -> BResult<bool> {
        let stack = self.loaded()?.stack_id;
        let sym = self.env.intern_symbol(name);
        Ok(self.env.last_run_read(stack, sym))
    }

    /// Why the last run did not settle (the `state` write that left its slot
    /// different), for a person; `None` when it settled.
    pub fn unsettled_report(&self) -> BResult<Option<String>> {
        Ok(self.env.unsettled_report(self.loaded()?.stack_id))
    }

    fn call(&mut self, function: &str, args: &[HostValue]) -> BResult<*const PbValue> {
        let l = self.loaded()?;
        let (stack, name) = (l.stack_id, l.entry_name.clone());
        self.clear_views();
        self.note_watched_changes(stack);
        let args = self.host_values(args);
        let result = self
            .env
            .call_function_diag(stack, function, &args)
            .map_err(|e| Self::call_error(e, &name))?;
        Ok(self.keep_view(&[result]).0)
    }

    /// Call a top-level function with its arguments given as JSON text: an
    /// array is positional arguments, an object is arguments by parameter
    /// name (a parameter with a default may be left out), `None` is none.
    /// Values are spelled as in a state document ([`save_state`](Self::save_state)),
    /// and a whole number sent for a `float` parameter, or a fraction-less
    /// float for an `int` one, becomes what the parameter declares (see
    /// `call_json.rs` for the whole table). An argument of the wrong kind
    /// for a declared `int`/`float`/`num`/`string`/`bool`/`list`/`record` is
    /// `PB_ERR_INVALID_ARG`, and the function does not run.
    pub fn call_json(&mut self, function: &str, args_json: Option<&str>) -> BResult<*const PbValue> {
        let l = self.loaded()?;
        let (stack, name) = (l.stack_id, l.entry_name.clone());
        let mut args = crate::call_json::parse_args(args_json).map_err(BridgeError::invalid)?;
        if !self.env.has_function(stack, function) {
            return Err(Self::call_error(
                CallError::FunctionNotFound { name: function.to_string() },
                &name,
            ));
        }
        // An overload set has no one declaration to go by: its arguments
        // pass as sent.
        if let Some(params) = self.env.function_params(stack, function) {
            crate::call_json::coerce(function, &params, &mut args).map_err(BridgeError::invalid)?;
        }
        self.clear_views();
        let mut values = Vec::with_capacity(args.values.len());
        for (i, json) in args.values.iter().enumerate() {
            let v = self.env.value_from_storage_json(stack, json).map_err(|e| {
                let which = match args.names.get(i).and_then(Option::as_deref) {
                    Some(n) => format!("argument '{n}'"),
                    None => format!("argument {}", i + 1),
                };
                BridgeError::invalid(format!("{function}(): {which}: {e}"))
            })?;
            values.push(v);
        }
        let names: Vec<Option<&str>> = args.names.iter().map(Option::as_deref).collect();
        self.note_watched_changes(stack);
        let result = self
            .env
            .call_function_named(stack, function, &values, &names)
            .map_err(|e| Self::call_error(e, &name))?;
        Ok(self.keep_view(&[result]).0)
    }

    /// Watch the host counter `counter` for the classes in `flags`
    /// (`pb_vm_watch_class`); a NULL counter stops watching them.
    ///
    /// # Safety
    /// A non-null `counter` must stay valid, and be written only on the VM's
    /// thread, until it is unwatched or the VM is destroyed.
    pub unsafe fn watch_class(&mut self, flags: u32, counter: *const u64) -> BResult<()> {
        if flags == 0 || flags & !natives::FX_WATCHABLE != 0 {
            return Err(BridgeError::invalid(
                "pb_vm_watch_class takes PB_FX_READS_PHYSICS, _NET, _CAMERA or _HOST_DATA",
            ));
        }
        let mut watches = self.watches.borrow_mut();
        // Each class has at most one counter: a new one replaces the old.
        for w in watches.iter_mut() {
            w.flags &= !flags;
        }
        watches.retain(|w| w.flags != 0);
        if !counter.is_null() {
            let mut watch = natives::ClassWatch { flags, counter, last: 0 };
            watch.last = watch.now();
            watches.push(watch);
        }
        Ok(())
    }

    /// Before a run or call: a watched counter that moved since the bridge
    /// last noted it is a change between runs, as
    /// `pb_vm_note_class_changed` / `pb_vm_note_host_data_changed` say.
    fn note_watched_changes(&mut self, stack: StackKey) {
        let mut changed = 0;
        for w in self.watches.borrow_mut().iter_mut() {
            let now = w.now();
            if now != w.last {
                changed |= w.flags;
                w.last = now;
            }
        }
        if changed == 0 {
            return;
        }
        if changed & natives::FX_READS_HOST_DATA != 0 {
            self.env.note_host_data_changed(stack);
        }
        self.env
            .note_class_changed(stack, natives::classes_from_flags(changed));
    }

    fn call_error(e: CallError, entry_name: &str) -> BridgeError {
        match e {
            CallError::FunctionNotFound { .. } => BridgeError::new(Status::NotFound, e.to_string()),
            CallError::StackNotFound => BridgeError::new(Status::NotLoaded, e.to_string()),
            CallError::Runtime(msg) => BridgeError::runtime(msg, entry_name),
        }
    }

    /// The declared parameters of a top-level function, as JSON:
    /// `{"name": "toll", "params": [{"name": "cents", "type": "int",
    /// "has_default": true, "default_source": "25"}]}`. `"type"` and
    /// `"default_source"` are `null` where the source has none. `None` when
    /// the last run defined no such function; `"params": null` for one with
    /// no single declaration (an overload set).
    pub fn function_json(&self, function: &str) -> Option<serde_json::Value> {
        let stack = self.loaded.as_ref()?.stack_id;
        if !self.env.has_function(stack, function) {
            return None;
        }
        Some(match self.env.function_params(stack, function) {
            Some(params) => crate::call_json::params_json(function, &params),
            None => serde_json::json!({ "name": function, "params": null }),
        })
    }

    // ── Tests ───────────────────────────────────────────────────────────

    /// The loaded program's `test "title" do … end` blocks (the entry
    /// file's and every module's), as a JSON array in declaration order:
    /// `[{"name": "the door opens", "function": "__test_0", "module": null,
    /// "file": "game.ptl", "path": "/…/game.ptl", "line": 12}]`. `"module"`
    /// is `null` for the entry file; `"function"` is what the `test_*` calls
    /// take.
    pub fn tests_json(&self) -> BResult<serde_json::Value> {
        let l = self.loaded()?;
        Ok(serde_json::Value::Array(
            self.env
                .tests(l.program_id)
                .iter()
                .map(|t| {
                    serde_json::json!({
                        "name": t.name,
                        "function": t.function,
                        "module": t.module,
                        "file": t.file,
                        "path": t.path.as_ref().map(|p| p.display().to_string()),
                        "line": t.line,
                    })
                })
                .collect(),
        ))
    }

    fn test_result_value(&self, result: &petal::env::TestResult) -> serde_json::Value {
        let title = self
            .loaded
            .as_ref()
            .and_then(|l| self.env.get_program(l.program_id))
            .and_then(|p| p.test_of_function(&result.function))
            .map(|t| t.name.clone());
        serde_json::json!({
            "function": result.function,
            "name": title,
            "passed": result.passed,
            "checks": result.checks,
            "failed": result.failed,
            "error": result.error,
            "failures": result.failures,
        })
    }

    /// Start the test compiled as `function` (the `"function"` of a
    /// [`tests_json`](Self::tests_json) entry; any top-level function of no
    /// parameters works). Nothing of its body runs until
    /// [`test_resume`](Self::test_resume). The program must have run once
    /// and no other test may be in progress.
    pub fn test_begin(&mut self, function: &str) -> BResult<()> {
        let l = self.loaded()?;
        let (stack, name) = (l.stack_id, l.entry_name.clone());
        self.env
            .test_begin(stack, function)
            .map_err(|e| Self::call_error(e, &name))
    }

    /// Run the test in progress until it finishes, a native suspends it
    /// (`pb_call_suspend`), or about `max_steps` instructions have run
    /// (0 = no bound). When it finishes, the result is kept for
    /// [`test_result`](Self::test_result).
    pub fn test_resume(&mut self, max_steps: u64) -> BResult<petal::env::TestStep> {
        let stack = self.loaded()?.stack_id;
        if self.env.test_in_progress(stack).is_none() {
            return Err(BridgeError::invalid("no test is in progress (pb_vm_test_begin first)"));
        }
        self.clear_views();
        self.note_watched_changes(stack);
        let bound = if max_steps == 0 { u64::MAX } else { max_steps };
        let step = self.env.test_resume_bounded(stack, bound);
        if let petal::env::TestStep::Finished(result) = &step {
            self.test_result_json = cstring_lossy(&self.test_result_value(result).to_string());
        }
        Ok(step)
    }

    /// Give up on the test in progress: what it recorded so far becomes its
    /// result, failed, with `why` as the error.
    pub fn test_abort(&mut self, why: &str) -> BResult<()> {
        let stack = self.loaded()?.stack_id;
        let result = self
            .env
            .test_abort(stack, why)
            .ok_or_else(|| BridgeError::invalid("no test is in progress"))?;
        self.test_result_json = cstring_lossy(&self.test_result_value(&result).to_string());
        Ok(())
    }

    /// Begin and resume in one call, for a test with nothing to wait for; a
    /// test that suspends is aborted with an error saying so. The result is
    /// also what [`test_result`](Self::test_result) returns afterwards.
    pub fn run_test(&mut self, function: &str) -> BResult<&str> {
        let stack = self.loaded()?.stack_id;
        self.clear_views();
        let result = self.env.run_test(stack, function);
        self.test_result_json = cstring_lossy(&self.test_result_value(&result).to_string());
        Ok(self.test_result())
    }

    /// The result of the test that last finished or was aborted, as JSON:
    /// `{"function": "__test_0", "name": "the door opens", "passed": false,
    /// "checks": 3, "failed": 1, "error": null, "failures": [{"check":
    /// "expect_eq", "file": "game.ptl", "line": 14, "column": 3, "message":
    /// "expected 3, got 4", "actual": "4", "expected": "3"}]}`. `"error"` is
    /// the runtime error that ended the test, if one did. Empty before the
    /// first.
    pub fn test_result(&self) -> &str {
        self.test_result_json.to_str().unwrap_or("")
    }

    /// The function of the test in progress (begun and not finished), if any.
    pub fn test_in_progress(&self) -> Option<&str> {
        self.env.test_in_progress(self.loaded.as_ref()?.stack_id)
    }

    /// Take the expectation failures recorded outside tests (by the
    /// program's ordinary runs and the host's own calls) since the last
    /// take: `{"checked": 120, "failed": 2, "failures": [...]}`, the
    /// failures as in [`test_result`](Self::test_result). `checked` and
    /// `failed` count since the program was loaded (or restarted); the log
    /// holds at most 1000 failures between takes and only counts the rest.
    pub fn take_expect_failures(&mut self) -> BResult<serde_json::Value> {
        let stack = self.loaded()?.stack_id;
        let failures = self.env.take_expect_failures(stack);
        let (checked, failed) = self.env.expect_counts(stack);
        Ok(serde_json::json!({ "checked": checked, "failed": failed, "failures": failures }))
    }

    // ── State snapshots ─────────────────────────────────────────────────

    /// Every `state` slot of the program as one JSON document: the format
    /// `petal run --state-storage` writes (`petal::env` `state_storage`).
    /// Top-level and module state, and the slots a declaration inside a
    /// function, a loop or a `state(key)` group owns. [`load_state`](Self::load_state)
    /// puts it back, into this VM or another one running the same program.
    ///
    /// A value that cannot be rebuilt elsewhere — a function, a host handle,
    /// a UI element — is not written; the slot holding it
    /// is named in [`state_report`](Self::state_report) and starts from its
    /// initial value after a load.
    pub fn save_state(&mut self) -> BResult<String> {
        let l = self.loaded()?;
        let save = self.env.save_state_storage(l.program_id, l.stack_id);
        let skipped: Vec<serde_json::Value> = save
            .skipped
            .iter()
            .map(|(name, holds)| serde_json::json!({ "name": name, "holds": holds }))
            .collect();
        self.set_state_report(serde_json::json!({
            "op": "save",
            "slots": save.saved,
            "skipped": skipped,
        }));
        Ok(save.document.to_string())
    }

    /// Make the program's state what `document` ([`save_state`](Self::save_state))
    /// holds. The whole state is replaced: a slot the document does not have
    /// starts from its initial value on the next run. Slots are matched by
    /// the ids a hot reload uses, so a document saved before a code edit
    /// loads after it; state the program no longer declares is left out and
    /// named in [`state_report`](Self::state_report).
    ///
    /// `PB_ERR_INVALID_ARG`, with nothing changed, when the text is not a
    /// state document this build reads, or none of its slots is declared by
    /// the loaded program.
    ///
    /// The next run sees the loaded state. A function called before that run
    /// still reads the top-level state its closure captured at the last one.
    pub fn load_state(&mut self, document: &str) -> BResult<()> {
        let l = self.loaded()?;
        let (pid, stack) = (l.program_id, l.stack_id);
        let json: serde_json::Value = serde_json::from_str(document)
            .map_err(|e| BridgeError::invalid(format!("cannot load state: it is not valid JSON ({e})")))?;
        let load = self
            .env
            .restore_state_storage(pid, stack, &json)
            .map_err(|e| BridgeError::invalid(format!("cannot load state: {e}")))?;
        self.clear_views();
        let report = serde_json::json!({
            "op": "load",
            "slots": load.restored,
            "dropped": load.dropped,
        });
        self.set_state_report(report);
        Ok(())
    }

    /// What the entry script declares, as `petal doc --json --private` gives
    /// one module (`docs/schemas/petal-doc.schema.json`, a module object): its
    /// `items` in source order, each with `kind` (`state`, `state_var`, `fn`,
    /// `class`, `enum`, `let`, ...), `name`, `type` (the annotation as
    /// written), `value` (a short initializer as written), `line`, and `doc`
    /// with the `@doc` annotation's `body` and `extra` fields. Read from the
    /// source as last compiled, so it follows a hot reload. For a host that
    /// keeps a script's state itself and needs to know what there is to
    /// keep: each variable's name, type and whatever its `extra` says of it.
    pub fn declarations(&self) -> BResult<serde_json::Value> {
        let l = self.loaded()?;
        let api = petal::api_doc::document_source(
            &l.entry_name,
            &l.entry_name,
            &l.entry_source,
            petal::api_doc::DocOptions { private: true },
        );
        serde_json::to_value(&api)
            .map_err(|e| BridgeError::invalid(format!("cannot describe the script: {e}")))
    }

    /// One top-level state variable as a storage document spells its value
    /// ([`save_state`](Self::save_state)'s encoding, lossless); `None` while
    /// it has no value yet.
    pub fn state_slot(&self, name: &str) -> BResult<Option<String>> {
        let l = self.loaded()?;
        self.env
            .state_slot_storage_json(l.program_id, l.stack_id, name)
            .map(|v| v.map(|j| j.to_string()))
            .map_err(|e| {
                let status = if e.starts_with("no state variable") { Status::NotFound } else { Status::InvalidArg };
                BridgeError::new(status, e)
            })
    }

    /// Set one top-level state variable from that encoding. The next run
    /// sees it; a function called before that run reads it too when the
    /// variable is a `state var` that has run (it is written through its
    /// cell), and otherwise what its closure captured at the last run.
    pub fn set_state_slot(&mut self, name: &str, value_json: &str) -> BResult<()> {
        let l = self.loaded()?;
        let (pid, stack) = (l.program_id, l.stack_id);
        let json: serde_json::Value = serde_json::from_str(value_json).map_err(|e| {
            BridgeError::invalid(format!("cannot set state variable `{name}`: it is not valid JSON ({e})"))
        })?;
        self.env
            .set_state_slot_from_storage_json(pid, stack, name, &json)
            .map_err(|e| {
                let status = if e.starts_with("no state variable") { Status::NotFound } else { Status::InvalidArg };
                BridgeError::new(status, e)
            })?;
        self.clear_views();
        Ok(())
    }

    /// [`save_state`](Self::save_state) to a file (`PB_ERR_IO` if it cannot
    /// be written).
    pub fn save_state_file(&mut self, path: &Path) -> BResult<()> {
        let mut text = self.save_state()?;
        text.push('\n');
        std::fs::write(path, text).map_err(|e| {
            BridgeError::new(Status::Io, format!("cannot write {}: {e}", path.display()))
        })
    }

    /// [`load_state`](Self::load_state) from a file (`PB_ERR_IO` if it
    /// cannot be read).
    pub fn load_state_file(&mut self, path: &Path) -> BResult<()> {
        let text = std::fs::read_to_string(path).map_err(|e| {
            BridgeError::new(Status::Io, format!("cannot read {}: {e}", path.display()))
        })?;
        self.load_state(&text)
    }

    fn set_state_report(&mut self, report: serde_json::Value) {
        self.state_report = cstring_lossy(&report.to_string());
    }

    /// What the last [`save_state`](Self::save_state) /
    /// [`load_state`](Self::load_state) did, as JSON: `{"op": "save",
    /// "slots": 12, "skipped": [{"name": "on_done", "holds": "a function"}]}`
    /// or `{"op": "load", "slots": 11, "dropped": ["old_name"]}`. Empty
    /// before the first one.
    pub fn state_report(&self) -> &str {
        self.state_report.to_str().unwrap_or("")
    }

    /// The findings of the loaded program's compile that did not stop it
    /// (what [`pb_vm_diagnostics_text`] renders), as JSON: `{"errors": 1,
    /// "warnings": 2, "items": [{"severity": "warning", "message": "...",
    /// "file": "game.ptl", "line": 3, "column": 5}]}`. `"file"` is `null`
    /// for a program loaded from a string with no name.
    pub fn diagnostics_json(&self) -> Option<serde_json::Value> {
        let program = self.env.get_program(self.loaded.as_ref()?.program_id)?;
        let items = diagnostic_items(program, &program.warnings);
        let errors = program.warnings.iter().filter(|d| d.is_error()).count();
        Some(serde_json::json!({
            "errors": errors,
            "warnings": items.len() - errors,
            "items": items,
        }))
    }

    /// What the last reload's compile found that the program before the edit
    /// did not have (`ReloadReport::new_diagnostics`), rendered as `petal
    /// check` prints findings: what a host prints after a reload, where
    /// printing every standing warning again on every save would bury the
    /// one the edit introduced. `errors_only` leaves the warnings out. Empty
    /// when the edit introduced nothing, when the reload did not recompile
    /// (a layout or value edit is not checked again), and before the first
    /// reload.
    pub fn new_diagnostics_text(&self, errors_only: bool) -> String {
        let (Some(l), Some(report)) = (&self.loaded, &self.last_reload) else {
            return String::new();
        };
        if errors_only {
            let errors: Vec<_> =
                report.new_diagnostics.iter().filter(|d| d.is_error()).cloned().collect();
            self.env.render_diagnostics(l.program_id, &errors)
        } else {
            self.env.render_diagnostics(l.program_id, &report.new_diagnostics)
        }
    }

    /// Start the loaded program over with fresh `state`, without
    /// recompiling: a new stack on the same program. What a host wants when
    /// it re-enters a screen it already has loaded, or between two test cases
    /// of one script.
    pub fn restart(&mut self) -> BResult<()> {
        let l = self.loaded()?;
        let (program_id, name) = (l.program_id, l.entry_name.clone());
        let stack_id = self
            .env
            .create_stack(program_id)
            .map_err(|e| BridgeError::runtime(e, &name))?;
        self.clear_views();
        if let Some(l) = &mut self.loaded {
            l.stack_id = stack_id;
        }
        Ok(())
    }

    /// Start a frame: promote the input edges by `dt` seconds and bind
    /// `dt()`, `frame_count()` and the absolute clock `time()` (monotonic
    /// seconds, not a sum of `dt`). What `pb_vm_begin_frame` does.
    pub fn begin_frame(&mut self, dt: f64, frame: i64, time_seconds: f64) {
        self.input.begin_frame(dt);
        petal_ui::input::bind_input(&mut self.env, &self.input);
        petal_ui::input::bind_frame_info(&mut self.env, dt, frame);
        petal_ui::input::bind_time(&mut self.env, time_seconds);
    }

    /// Direct manipulation on the loaded program: what
    /// `pb_vm_propose_edit` does. `request_json` has the fields of the
    /// `petal propose-edit` flags (see `petal::propose_edit::opts_from_json`);
    /// the answer is the `propose-edit --json` document, the report or the
    /// error object (`{"error": true, "phase", "message", …}`).
    ///
    /// The checkpoint is the frame after the last run: the stack is reset
    /// (state as the last run left it, bindings and input as last bound) and
    /// the speculative runs fork it, calling this VM's natives under their
    /// declared effects: one whose effect escapes the run (`PB_FX_EFFECT`
    /// without `PB_FX_CONTAINED`) is not called and answers nil, and a
    /// literal that reaches a goal only through the arguments of a
    /// `PB_FX_NO_FEEDBACK` native is not moved. The live stack's state is
    /// untouched. With `"apply": true` the
    /// chosen alternative is written to the files it edits; the next
    /// `sources_changed` / `reload` takes it up.
    pub fn propose_edit(&mut self, request_json: &str) -> BResult<serde_json::Value> {
        let l = self.loaded()?;
        let (pid, stack, entry, name) = (l.program_id, l.stack_id, l.entry_path.clone(), l.entry_name.clone());
        let request: serde_json::Value = serde_json::from_str(request_json)
            .map_err(|e| BridgeError::invalid(format!("request_json: {e}")))?;
        self.env
            .reset_stack(stack)
            .map_err(|e| BridgeError::runtime(e, &name))?;
        Ok(petal::propose_edit::propose_json(
            &mut self.env,
            &mut petal::dm::NoHost,
            pid,
            stack,
            &request,
            entry,
        ))
    }

    /// Replace the error `pb_vm_last_error` reports (`None` clears it).
    ///
    /// For a Rust crate that layers its own C entry points over a `pb_vm`
    /// (see [`VmHandle::into_raw`]): its failures then reach the host through
    /// the same structured `pb_error` as the bridge's own.
    pub fn set_last_error(&mut self, err: Option<BridgeError>) {
        self.last_error = err.map(PublishedError::new);
    }

    /// Whether the last run defined a top-level function `name`.
    pub fn has_function(&self, name: &str) -> bool {
        self.loaded
            .as_ref()
            .is_some_and(|l| self.env.has_function(l.stack_id, name))
    }

    /// Apply every event `scenario` schedules for `frame` to the input
    /// state; returns how many. Call before `begin_frame` for that frame.
    pub fn apply_scenario(
        &mut self,
        scenario: &petal_ui_headless::scenario::Scenario,
        frame: usize,
    ) -> usize {
        // Named-target clicks resolve against what the last run registered.
        let left_down = self.input.button_down(petal_ui::input::buttons::LEFT);
        let env = &mut self.env;
        let (events, _missing) = scenario.events_at(frame, left_down, |id| {
            petal_ui::hit::target(env, id).map(|t| t.center())
        });
        let n = events.len();
        for ev in events {
            self.input.event(ev);
        }
        n
    }
}

#[cfg(test)]
impl Vm {
    fn into_handle_for_test() -> *mut VmHandle {
        VmHandle::into_raw(Vm::new())
    }
}

impl VmHandle {
    /// Box `vm` behind a `pb_vm*`, for a Rust crate that configures a [`Vm`]
    /// itself (registers its own natives, loads its own program) and then
    /// hands the host a `pb_vm*` for everything generic: input, draw
    /// commands, errors, bindings. Free it with `pb_vm_destroy`.
    pub fn into_raw(vm: Vm) -> *mut VmHandle {
        Box::into_raw(Box::new(VmHandle {
            busy: Cell::new(false),
            vm: UnsafeCell::new(vm),
        }))
    }

    /// The [`Vm`] behind `ptr`, for the crate that owns the handle. `None`
    /// when `ptr` is NULL or the VM is mid-call (a native running inside it),
    /// where a second `&mut Vm` would alias the one in use.
    ///
    /// # Safety
    /// `ptr` must come from [`VmHandle::into_raw`] or `pb_vm_create` and not
    /// be destroyed, and the returned reference must be dropped before any
    /// `pb_vm_*` call on the same handle.
    pub unsafe fn vm_mut<'a>(ptr: *mut VmHandle) -> Option<&'a mut Vm> {
        let handle = unsafe { ptr.as_ref() }?;
        if handle.busy.get() {
            return None;
        }
        Some(unsafe { &mut *handle.vm.get() })
    }
}

// The `extern "C"` entry points, grouped by what they cover. Re-exported
// so every `pb_vm_*` keeps its `petal_bridge::vm::` path.
mod abi;
pub use abi::*;

#[cfg(test)]
mod tests;

//! Host-side I/O: draining print output, interning symbols, buffered output,
//! host→script bindings, and per-run counters.
//!
//! These are thin delegators over the owned registries of an
//! [`ExecutionContext`] — the default context for the plain accessors, and a
//! specific stack's context for the `*_for` variants.
//!
//! Split out of `env/mod.rs`; see that module for the `Env` struct and core
//! accessors.

use crate::cold_sort::ColdSort;
use super::*;

use crate::symbol::SymbolId;

impl Env {
    /// Get the output buffer contents and clear it.
    pub fn take_output(&mut self) -> Vec<String> {
        let ck = self.default_context;
        self.ctx_mut(ck).take_output()
    }

    /// [`take_output`](Self::take_output) as a JSON array of strings, for a
    /// host behind a string-only boundary (wasm).
    pub fn take_output_json(&mut self) -> String {
        serde_json::to_string(&self.take_output()).unwrap_or_else(|_| "[]".to_string())
    }

    /// Drain the print output of a specific stack's context. A fork accumulates
    /// its `print` output in its own (fresh) sink; this is how a host reads it
    /// before [`drop_fork`](Self::drop_fork). Empty `Vec` for an unknown stack.
    pub fn take_output_for(&mut self, stack_id: StackKey) -> Vec<String> {
        self.ctx_for(stack_id)
            .map(|ck| self.ctx_mut(ck).take_output())
            .unwrap_or_default()
    }

    /// Drop everything a run of `stack_id` left for the host: its `print`
    /// output and every output buffer. What a host that re-runs a script to
    /// completion does between runs, so it reads only the last run's. `Err`
    /// for an unknown stack.
    pub fn clear_run_output(&mut self, stack_id: StackKey) -> Result<(), String> {
        let ck = self.ctx_for(stack_id).ok_or("Stack not found")?;
        self.ctx_mut(ck).clear_run_output();
        Ok(())
    }

    // ── Symbols & buffered output (host side) ────────────────────

    /// Intern a symbol name, returning its stable id. Idempotent — the host and
    /// the script share an id by interning the same name. Use the returned id to
    /// address an output buffer with `take_output_buffer`.
    pub fn intern_symbol(&mut self, name: &str) -> SymbolId {
        self.symbols.intern(name)
    }

    /// Resolve a symbol id back to its name.
    pub fn symbol_name(&self, sym: SymbolId) -> Option<&str> {
        self.symbols.name(sym)
    }

    /// Drain and return everything pushed into the buffer bound to `sym` since
    /// the last drain. The buffer is left empty.
    pub fn take_output_buffer(&mut self, sym: SymbolId) -> Vec<Value> {
        let ck = self.default_context;
        self.ctx_mut(ck).take_output_buffer(sym)
    }

    /// Peek at the buffer bound to `sym` without draining it. For a
    /// segmented buffer this is only the values held outside segments: a
    /// recorded or replayed scope's are behind a mark, and only a drain
    /// (`take_output_buffer`, `take_output_segments`) includes them.
    pub fn output_buffer(&self, sym: SymbolId) -> &[Value] {
        self.ctx(self.default_context).output_buffer(sym)
    }

    /// Drain the call-site attribution of `sym`'s buffer: element `i` is the
    /// term that emitted element `i` of the matching
    /// [`take_output_buffer`](Self::take_output_buffer). Empty unless
    /// [`enable_emit_trace`](Self::enable_emit_trace) is on.
    ///
    /// Resolve a term to source with [`crate::provenance`]. Drain this in the
    /// same breath as the values, or what's left over gets misattributed to the
    /// next frame's emits.
    pub fn take_output_origins(
        &mut self,
        sym: SymbolId,
    ) -> Vec<crate::execution_context::EmitSite> {
        let ck = self.default_context;
        self.ctx_mut(ck).take_output_origins(sym)
    }

    /// [`take_output_buffer`](Self::take_output_buffer) for a specific stack's
    /// context. The drained `Value`s reference *that* context's heap — decode
    /// them with [`heap_for`](Self::heap_for), not [`heap`](Self::heap). This is
    /// how a host drains a fork's draw-command (or other) buffer.
    pub fn take_output_buffer_for(&mut self, stack_id: StackKey, sym: SymbolId) -> Vec<Value> {
        self.ctx_for(stack_id)
            .map(|ck| self.ctx_mut(ck).take_output_buffer(sym))
            .unwrap_or_default()
    }

    /// Peek at a specific stack's context buffer without draining it.
    pub fn output_buffer_for(&self, stack_id: StackKey, sym: SymbolId) -> &[Value] {
        self.ctx_for(stack_id)
            .map(|ck| self.ctx(ck).output_buffer(sym))
            .unwrap_or(&[])
    }

    /// Every symbol with a non-empty output buffer, sorted by name — the
    /// channels a run actually emitted into. This is how a generic host (the
    /// CLI's `--report emits`, a debugger) discovers what to drain without
    /// knowing an embedding's channel names in advance.
    pub fn output_channels(&self) -> Vec<SymbolId> {
        let ctx = self.ctx(self.default_context);
        let mut syms: Vec<SymbolId> = ctx
            .output_buffers
            .iter()
            .filter(|(_, buf)| !buf.is_empty())
            .map(|(&sym, _)| sym)
            .chain(
                ctx.segments
                    .iter()
                    .filter(|(sym, ch)| {
                        !ch.marks.is_empty()
                            && ctx.output_buffers.get(sym).is_none_or(|b| b.is_empty())
                    })
                    .map(|(&sym, _)| sym),
            )
            .collect();
        syms.cold_sort_by_key(|&s| self.symbol_name(s).map(str::to_string));
        syms
    }

    /// Peek at the call-site attribution of `sym`'s buffer without draining it
    /// — index-aligned with [`output_buffer`](Self::output_buffer). Empty
    /// unless [`enable_emit_trace`](Self::enable_emit_trace) was on during the
    /// run.
    pub fn output_origins(&self, sym: SymbolId) -> &[crate::execution_context::EmitSite] {
        self.ctx(self.default_context)
            .emit_origins
            .get(&sym)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Clear the buffer bound to `sym` (e.g. at the top of a frame).
    pub fn clear_output_buffer(&mut self, sym: SymbolId) {
        let ck = self.default_context;
        self.ctx_mut(ck).clear_output_buffer(sym);
    }

    // ── Segmented output (see `crate::output_segments`) ──────────

    /// Put the buffer bound to `sym` in segmented mode, or take it out: a
    /// memo scope that replays reaches the host as one segment reference
    /// instead of the values it emitted, and a host that keeps what it made
    /// of each segment pays O(scopes) per frame instead of O(values). Drain
    /// it with [`take_output_segments`](Self::take_output_segments);
    /// [`take_output_buffer`](Self::take_output_buffer) still returns it
    /// flat. Off by default. Applies to every stack of the default context.
    pub fn set_output_segmented(&mut self, sym: SymbolId, on: bool) {
        let ck = self.default_context;
        self.ctx_mut(ck).set_output_segmented(sym, on);
    }

    /// Whether `sym`'s buffer is in segmented mode.
    pub fn output_segmented(&self, sym: SymbolId) -> bool {
        self.ctx(self.default_context).output_segmented(sym)
    }

    /// Drain the buffer bound to `sym` as segments: this frame's fresh values
    /// and segment references in order, the definitions the host has not
    /// been given (children first) and the serials it may forget. See
    /// [`crate::output_segments::SegmentedFrame`]. An unsegmented buffer
    /// drains as fresh values only.
    pub fn take_output_segments(
        &mut self,
        sym: SymbolId,
    ) -> crate::output_segments::SegmentedFrame {
        let ck = self.default_context;
        self.ctx_mut(ck).take_output_segments(sym)
    }

    /// Forget which of `sym`'s segments the host was given (a host that lost
    /// its cache): the next drain defines every segment it references.
    pub fn reset_output_segments(&mut self, sym: SymbolId) {
        let ck = self.default_context;
        self.ctx_mut(ck).reset_output_segments(sym);
    }

    // ── Bindings (host→script uniforms) ──────────────────────────

    /// Bind a `Value` to `sym`, readable by native fns/scripts (`binding`).
    /// Any heap `Value` passed must already live on this Env's heap.
    pub fn set_binding(&mut self, sym: SymbolId, value: Value) {
        let ck = self.default_context;
        self.ctx_mut(ck).set_binding(sym, value);
    }

    /// [`set_binding`](Self::set_binding) for a specific stack's context, e.g.
    /// to feed a fork different host inputs than its source. Any heap `Value`
    /// must already live on that stack's context heap
    /// ([`heap_for_mut`](Self::heap_for_mut)). No-op for an unknown stack.
    pub fn set_binding_for(&mut self, stack_id: StackKey, sym: SymbolId, value: Value) {
        if let Some(ck) = self.ctx_for(stack_id) {
            self.ctx_mut(ck).set_binding(sym, value);
        }
    }

    /// Read the value bound to `sym`, if any.
    pub fn binding(&self, sym: SymbolId) -> Option<Value> {
        self.ctx(self.default_context).binding(sym)
    }

    /// [`binding`](Self::binding) read from a specific stack's context.
    pub fn binding_for(&self, stack_id: StackKey, sym: SymbolId) -> Option<Value> {
        self.ctx_for(stack_id)
            .and_then(|ck| self.ctx(ck).binding(sym))
    }

    /// Remove the binding for `sym`.
    pub fn clear_binding(&mut self, sym: SymbolId) {
        let ck = self.default_context;
        self.ctx_mut(ck).clear_binding(sym);
    }

    // ── Counters (per-run sequence allocation) ───────────────────

    /// Reset the counter for `sym` to `start` (call at frame start so
    /// `next_counter` hands out stable ids across the per-frame re-run model).
    pub fn reset_counter(&mut self, sym: SymbolId, start: u64) {
        let ck = self.default_context;
        self.ctx_mut(ck).reset_counter(sym, start);
    }

    /// Return the current counter value for `sym`, then increment it.
    /// An unset counter starts at 0.
    pub fn next_counter(&mut self, sym: SymbolId) -> u64 {
        let ck = self.default_context;
        self.ctx_mut(ck).next_counter(sym)
    }
}

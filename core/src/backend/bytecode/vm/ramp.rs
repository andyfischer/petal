//! The VM half of clock values (`crate::ramp`): where a [`Value::Ramp`] is
//! kept, asked about, or consumed.
//!
//! A ramp may sit in a register, be passed to a user function, be returned
//! from one and be captured by a closure. Everything else *consumes* it
//! ([`Vm::flat`]): the instruction gets the plain float and the clock becomes
//! a dependency of the run, and of any memoized scope that is recording. The
//! exceptions are the questions `crate::ramp` can answer with an expiry
//! (arithmetic with a number, an ordering comparison, the builtins of
//! [`RampOp`](crate::ramp::RampOp)): those leave the clock alone and give
//! the frame gate a deadline instead.

use super::*;

use crate::backend::ops;
use crate::memo::Dep;
use crate::program::TermOp;
use crate::ramp::{self, Answer};

impl<'a> Vm<'a> {
    /// `v` as an instruction that does not follow ramps sees it. A ramp is
    /// consumed: the result is its float, and the run now depends on the
    /// clock.
    #[inline(always)]
    pub(super) fn flat(&mut self, v: Value) -> Value {
        match v {
            Value::Ramp(r) => {
                self.ramp_consumed();
                Value::Float(r.value())
            }
            v => v,
        }
    }

    /// The register `r`, consumed if it holds a ramp. What every
    /// instruction but a move, a call, a return and the ramp-aware
    /// arithmetic reads its operands with.
    #[inline(always)]
    pub(super) fn val(&mut self, fi: usize, r: Reg) -> Value {
        let v = self.reg(fi, r);
        if v.is_ramp() { self.flat(v) } else { v }
    }

    /// The clock ramps are on and what it reads now.
    fn clock_now(&self) -> Option<(SymbolId, f64)> {
        let sym = self.stack.run_deps.clock()?;
        match self.bindings.get(&sym) {
            Some(Value::Float(f)) => Some((sym, *f)),
            Some(Value::Int(n)) => Some((sym, *n as f64)),
            _ => None,
        }
    }

    /// A moving value was used as a plain float: the run read the clock.
    #[cold]
    #[inline(never)]
    pub(super) fn ramp_consumed(&mut self) {
        let Some((sym, now)) = self.clock_now() else {
            // A ramp with no clock behind it cannot be validated by anything.
            self.stack.run_deps.note_state_unsettled();
            self.memo_note_effect();
            return;
        };
        self.stack.run_deps.note_binding_read(sym);
        if let Some(s) = self.memo_recording_scope()
            && !matches!(s.deps.last(), Some(Dep::Clock { .. }))
        {
            s.note(|| Dep::Clock { sym, at: now.to_bits() });
        }
    }

    /// An answer about a ramp holds for `wait` more seconds of the clock:
    /// give the frame gate the deadline, and the recording scope too.
    #[cold]
    #[inline(never)]
    fn ramp_deadline(&mut self, wait: f64) {
        let Some((sym, now)) = self.clock_now() else {
            self.stack.run_deps.note_state_unsettled();
            self.memo_note_effect();
            return;
        };
        let until = if wait.is_finite() {
            now + wait - ramp::margin(now, wait)
        } else {
            f64::INFINITY
        };
        self.stack.run_deps.note_deadline(sym, until);
        if let Some(s) = self.memo_recording_scope() {
            // One entry for a run of questions: the earliest expiry.
            if let Some(Dep::Deadline { until: u, asked, .. }) = s.deps.last_mut()
                && *asked == now
            {
                *u = (*u).min(until);
            } else {
                s.note(|| Dep::Deadline { sym, asked: now, until });
            }
        }
    }

    /// Take the [`Answer`] to a question (a comparison, a rounding):
    /// register its expiry and hand back its value. An answer that the
    /// clock moving forward never changes still depends on the clock not
    /// going back, so it is registered too, with no expiry.
    #[inline]
    fn ramp_answer(&mut self, a: Answer) -> Value {
        self.ramp_deadline(a.holds_for.unwrap_or(f64::INFINITY));
        a.value
    }

    /// `a op b` with a ramp on at least one side.
    #[cold]
    #[inline(never)]
    pub(super) fn ramp_binop(&mut self, op: TermOp, a: Value, b: Value) -> Result<Value, String> {
        match ramp::arithmetic(&op, a, b, self.heap)? {
            // Still a ramp: nothing was asked, unless it is a sawtooth.
            Some(answer) => {
                if let Some(wait) = answer.holds_for {
                    self.ramp_deadline(wait);
                }
                Ok(answer.value)
            }
            None => {
                let (a, b) = (self.flat(a), self.flat(b));
                ops::arithmetic(&op, a, b, self.heap)
            }
        }
    }

    /// An ordering comparison with a ramp on at least one side.
    #[cold]
    #[inline(never)]
    pub(super) fn ramp_cmp(&mut self, op: TermOp, a: Value, b: Value) -> Result<Value, String> {
        match ramp::comparison(&op, a, b, self.heap)? {
            Some(answer) => Ok(self.ramp_answer(answer)),
            None => {
                let (a, b) = (self.flat(a), self.flat(b));
                ops::comparison(&op, a, b, self.heap)
            }
        }
    }

    /// A native called with a ramp among `args`. The native always sees
    /// plain floats. A builtin `crate::ramp` follows gets its result back
    /// as a ramp or with an expiry; any other consumes the ramps.
    #[cold]
    #[inline(never)]
    pub(super) fn call_native_ramped(
        &mut self,
        nid: NativeFnId,
        args: &[Value],
        in_place: bool,
        origin: Option<TermId>,
    ) -> Result<Value, String> {
        let flat: SmallVec<[Value; 4]> = args.iter().map(|v| v.flat()).collect();
        let op = self.native_fns.ramp_op(nid);
        if op.is_none() {
            self.ramp_consumed();
        }
        let result = if in_place {
            self.call_native_fn(nid, &flat, true, origin)?
        } else {
            self.call_native_or_intrinsic(nid, &flat, origin)?
        };
        let Some(op) = op else { return Ok(result) };
        match ramp::builtin(op, args, result) {
            Some(answer) => Ok(self.ramp_answer(answer)),
            None => {
                self.ramp_consumed();
                Ok(result)
            }
        }
    }

    /// A scope is about to hand a clock value out as its result: the record
    /// can only be replayed at this reading of the clock.
    pub(super) fn memo_note_ramp_result(&mut self) {
        let Some((sym, now)) = self.clock_now() else {
            self.memo_note_effect();
            return;
        };
        if let Some(s) = self.memo_recording_scope() {
            s.note(|| Dep::Clock { sym, at: now.to_bits() });
        }
    }

    /// A memoized scope's record says it read the clock at `at`: still true
    /// only at that very reading. Asking is itself the read, for the gate.
    pub(super) fn memo_clock_holds(&mut self, sym: SymbolId, at: u64) -> bool {
        self.stack.run_deps.note_clock(sym);
        self.stack.run_deps.note_binding_read(sym);
        self.clock_now().is_some_and(|(_, now)| now.to_bits() == at)
    }

    /// A memoized scope's record holds answers given at `asked` that expire
    /// at `until`. While they hold, the run replaying them inherits the
    /// expiry.
    pub(super) fn memo_deadline_holds(&mut self, sym: SymbolId, asked: f64, until: f64) -> bool {
        self.stack.run_deps.note_clock(sym);
        let Some((_, now)) = self.clock_now() else { return false };
        let holds = now == asked || (now > asked && now < until);
        if holds {
            self.stack.run_deps.note_deadline(sym, until);
        }
        holds
    }
}

//! Clock values: floats that know they are moving.
//!
//! A script that reads the clock almost never wants the clock. It wants the
//! answer to a question about it: *is the toast still up* (`time() - shown <
//! 2.2`), *which half-second is it* (`int(time() * 2) % 2`), *how far through
//! this fade* (`clamp((time() - start) / 0.3, 0.0, 1.0)`). Each of those
//! answers holds until a moment that can be computed when the question is
//! asked. A run that only asked such questions does not need to happen again
//! until the earliest of those moments, however many frames pass.
//!
//! So the clock is read as a [`Ramp`]: the float plain arithmetic would have
//! produced, plus its rate of change per second of the clock. Arithmetic with
//! plain numbers keeps a ramp a ramp (`time() - shown` moves at 1 per second,
//! `time() * 2` at 2). A question about one — a comparison, a rounding, a
//! clamp — is answered from the value, exactly as it would be for a float,
//! and says for how long the answer holds; the VM turns that into a deadline
//! for the frame gate ([`crate::run_deps::RunDeps::note_deadline`]). Anywhere
//! else a ramp goes (a draw command, a string, `sin`, a record, `state`) it is
//! *consumed*: it becomes its plain float and the clock becomes a dependency
//! of the run, as a `time()` read always used to be.
//!
//! Three properties make this safe to do behind a script's back:
//!
//! - **Values are exact.** A ramp's value is computed by the very float
//!   operation the plain program performs, so every answer and every consumed
//!   value is bit-for-bit what running without ramps gives. The rate never
//!   touches a value.
//! - **Deadlines are early, never late.** The rate is only used to estimate
//!   when an answer flips, and the estimate is shortened by a margin that
//!   covers its error. A run that wakes a hair early asks again and gets a
//!   tiny remaining wait.
//! - **Anything not understood is consumed.** Two ramps meeting, a division
//!   *by* a ramp, any native that is not listed in [`RampOp`]: the ramp is
//!   handed over as a float and the run depends on the clock.
//!
//! This module is the arithmetic. The VM half is
//! `backend/bytecode/vm/ramp.rs`; the design is in docs/internals/clock-values.md.

use crate::backend::ops;
use crate::heap::Heap;
use crate::program::TermOp;
use crate::value::{Ramp, Value};

/// What a question about a ramp answered, and for how long that holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Answer {
    pub value: Value,
    /// Seconds of the clock until the answer may change; `None` when it
    /// never will through the clock alone. `Some(0.0)` is "on the next tick".
    pub holds_for: Option<f64>,
}

impl Answer {
    fn forever(value: Value) -> Answer {
        Answer { value, holds_for: None }
    }
}

/// The builtins that take a ramp as a ramp instead of consuming it. Each is
/// computed by calling the builtin itself on the plain float, so its result
/// is the builtin's own; [`builtin`] only adds the rate and the deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RampOp {
    Floor,
    Ceil,
    /// `int(x)`: truncation toward zero.
    Int,
    /// `round(x)`, one argument.
    Round,
    Fract,
    Abs,
    Float,
    Min,
    Max,
    Clamp,
}

impl RampOp {
    /// The builtin names, as registered in the core table.
    pub const NAMED: [(&'static str, RampOp); 10] = [
        ("floor", RampOp::Floor),
        ("ceil", RampOp::Ceil),
        ("int", RampOp::Int),
        ("round", RampOp::Round),
        ("fract", RampOp::Fract),
        ("abs", RampOp::Abs),
        ("float", RampOp::Float),
        ("min", RampOp::Min),
        ("max", RampOp::Max),
        ("clamp", RampOp::Clamp),
    ];
}

/// A plain number as a float.
#[inline]
fn num(v: Value) -> Option<f64> {
    match v {
        Value::Float(f) => Some(f),
        Value::Int(n) => Some(n as f64),
        _ => None,
    }
}

/// Seconds until a value at `v` moving at `rate` reaches `target`: `None`
/// when it is moving away (or not at all), `Some(0.0)` when it is there.
#[inline]
fn reach(v: f64, rate: f64, target: f64) -> Option<f64> {
    let dt = (target - v) / rate;
    (dt >= 0.0 && dt.is_finite()).then_some(dt)
}

/// Seconds until `v`, moving at `rate`, reaches the next multiple of `step`
/// in its direction of travel (`0.0` when it is on one).
#[inline]
fn next_multiple(v: f64, rate: f64, step: f64) -> Option<f64> {
    let step = step.abs();
    // `!(step > 0.0)` is meant: it also turns away a NaN step.
    #[allow(clippy::neg_cmp_op_on_partial_ord)]
    if !(step > 0.0) || !v.is_finite() {
        return None;
    }
    let cell = v / step;
    let edge = if rate > 0.0 { cell.ceil() } else { cell.floor() } * step;
    // Rounding can put the edge a hair behind `v`; that is "on it".
    Some(reach(v, rate, edge).unwrap_or(0.0))
}

/// `a op b` where at least one side is a ramp. `Ok(None)` means this pairing
/// is not kept as a ramp and the caller must consume the ramps and use plain
/// arithmetic. An `Err` is the plain operation's own error.
pub fn arithmetic(op: &TermOp, a: Value, b: Value, heap: &mut Heap) -> Result<Option<Answer>, String> {
    let (rate, holds_for) = match (a, b) {
        (Value::Ramp(x), other) => {
            let Some(n) = num(other) else { return Ok(None) };
            let r = x.rate();
            match op {
                TermOp::Add | TermOp::Sub => (r, None),
                TermOp::Mul => (r * n, None),
                TermOp::Div => (r / n, None),
                // A sawtooth: linear until the next multiple of `n`.
                TermOp::Mod => (r, next_multiple(x.value(), r, n)),
                _ => return Ok(None),
            }
        }
        (other, Value::Ramp(x)) => {
            let Some(n) = num(other) else { return Ok(None) };
            let r = x.rate();
            match op {
                TermOp::Add => (r, None),
                TermOp::Sub => (-r, None),
                TermOp::Mul => (r * n, None),
                _ => return Ok(None),
            }
        }
        _ => return Ok(None),
    };
    let value = match ops::arithmetic(op, a.flat(), b.flat(), heap)? {
        Value::Float(f) => Ramp::or_float(f, rate),
        other => other,
    };
    // A product with zero is a constant, whatever the clock does.
    let holds_for = if value.is_ramp() { holds_for } else { None };
    Ok(Some(Answer { value, holds_for }))
}

/// `-a` for a ramp.
pub fn negate(a: Ramp) -> Value {
    Ramp::or_float(-a.value(), -a.rate())
}

/// `a op b` for an ordering comparison where exactly one side is a ramp and
/// the other a plain number. `Ok(None)` as for [`arithmetic`].
pub fn comparison(op: &TermOp, a: Value, b: Value, heap: &Heap) -> Result<Option<Answer>, String> {
    let (ramp, other) = match (a, b) {
        (Value::Ramp(x), other) | (other, Value::Ramp(x)) => (x, other),
        _ => return Ok(None),
    };
    let Some(k) = num(other) else { return Ok(None) };
    let value = ops::comparison(op, a.flat(), b.flat(), heap)?;
    // The answer can only change where the two meet. At the meeting point
    // itself, whether it changes depends on the operator and the direction;
    // "on the next tick" covers every case.
    Ok(Some(Answer {
        value,
        holds_for: reach(ramp.value(), ramp.rate(), k),
    }))
}

/// A ramp-aware builtin, given the arguments it was called with (at least
/// one a ramp) and `result`, what the builtin itself returned for them as
/// plain floats. `None`: not a shape this module follows, so the caller
/// consumes the ramps and keeps `result`.
pub fn builtin(op: RampOp, args: &[Value], result: Value) -> Option<Answer> {
    match op {
        RampOp::Floor | RampOp::Ceil | RampOp::Int | RampOp::Round | RampOp::Fract => {
            let [Value::Ramp(x)] = args else { return None };
            let (v, r) = (x.value(), x.rate());
            // Rounding to nearest steps at the half-integers.
            let shift = if op == RampOp::Round { 0.5 } else { 0.0 };
            let holds_for = next_multiple(v - shift, r, 1.0);
            let value = match (op, result) {
                (RampOp::Fract, Value::Float(f)) => Ramp::or_float(f, r),
                _ => result,
            };
            Some(Answer { value, holds_for })
        }
        RampOp::Abs => {
            let [Value::Ramp(x)] = args else { return None };
            let (v, r) = (x.value(), x.rate());
            let Value::Float(f) = result else { return None };
            if v == 0.0 {
                return Some(Answer { value: result, holds_for: Some(0.0) });
            }
            Some(Answer {
                value: Ramp::or_float(f, if v < 0.0 { -r } else { r }),
                holds_for: reach(v, r, 0.0),
            })
        }
        RampOp::Float => {
            let [Value::Ramp(x)] = args else { return None };
            let Value::Float(f) = result else { return None };
            Some(Answer::forever(Ramp::or_float(f, x.rate())))
        }
        RampOp::Min | RampOp::Max => {
            let (x, k) = match args {
                [Value::Ramp(x), other] | [other, Value::Ramp(x)] => (*x, num(*other)?),
                _ => return None,
            };
            let (v, r) = (x.value(), x.rate());
            if v.is_nan() || k.is_nan() {
                return None;
            }
            let holds_for = reach(v, r, k);
            let ramp_wins = if op == RampOp::Min { v < k } else { v > k };
            let value = match result {
                Value::Float(f) if ramp_wins => Ramp::or_float(f, r),
                _ => result,
            };
            Some(Answer { value, holds_for })
        }
        RampOp::Clamp => {
            let [Value::Ramp(x), lo, hi] = args else { return None };
            let (v, r) = (x.value(), x.rate());
            let (lo, hi) = (num(*lo)?, num(*hi)?);
            let Value::Float(f) = result else { return None };
            if v.is_nan() || lo.is_nan() || hi.is_nan() {
                return None;
            }
            if lo < v && v < hi {
                // Moving between the bounds: still a ramp, until it lands.
                let edge = if r > 0.0 { hi } else { lo };
                return Some(Answer {
                    value: Ramp::or_float(f, r),
                    holds_for: reach(v, r, edge),
                });
            }
            // Pinned at a bound: a constant until the ramp comes back in.
            let edge = if v <= lo { lo } else { hi };
            Some(Answer {
                value: result,
                holds_for: reach(v, r, edge),
            })
        }
    }
}

/// How much earlier than the estimate a deadline is set: the single-precision
/// rate is good to about 6e-8 of the wait, and a value a few operations from
/// the clock to a few ulps of the time it was read at.
#[inline]
pub fn margin(now: f64, wait: f64) -> f64 {
    wait * 1e-6 + now.abs() * 1e-12 + 1e-9
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(v: f64, r: f64) -> Value {
        Value::Ramp(Ramp::new(v, r))
    }

    fn rate(v: Value) -> f64 {
        match v {
            Value::Ramp(r) => r.rate(),
            _ => 0.0,
        }
    }

    #[test]
    fn a_ramp_stays_a_ramp_through_arithmetic_with_numbers() {
        let mut heap = Heap::new();
        let t = ramp(10.0, 1.0);
        let a = arithmetic(&TermOp::Sub, t, Value::Float(4.0), &mut heap).unwrap().unwrap();
        assert_eq!(a.value.flat(), Value::Float(6.0));
        assert_eq!(rate(a.value), 1.0);
        let b = arithmetic(&TermOp::Sub, Value::Int(4), t, &mut heap).unwrap().unwrap();
        assert_eq!(b.value.flat(), Value::Float(-6.0));
        assert_eq!(rate(b.value), -1.0);
        let c = arithmetic(&TermOp::Mul, t, Value::Float(2.0), &mut heap).unwrap().unwrap();
        assert_eq!(rate(c.value), 2.0);
        let d = arithmetic(&TermOp::Div, t, Value::Int(4), &mut heap).unwrap().unwrap();
        assert_eq!(rate(d.value), 0.25);
        // Times zero is a constant.
        let z = arithmetic(&TermOp::Mul, t, Value::Float(0.0), &mut heap).unwrap().unwrap();
        assert_eq!(z.value, Value::Float(0.0));
    }

    #[test]
    fn two_ramps_and_division_by_a_ramp_are_not_followed() {
        let mut heap = Heap::new();
        let t = ramp(10.0, 1.0);
        assert!(arithmetic(&TermOp::Sub, t, t, &mut heap).unwrap().is_none());
        assert!(arithmetic(&TermOp::Div, Value::Float(1.0), t, &mut heap).unwrap().is_none());
        assert!(comparison(&TermOp::Lt, t, t, &heap).unwrap().is_none());
    }

    #[test]
    fn a_comparison_holds_until_the_two_meet() {
        let heap = Heap::new();
        let age = ramp(0.5, 1.0);
        let a = comparison(&TermOp::Lt, age, Value::Float(2.0), &heap).unwrap().unwrap();
        assert_eq!(a.value, Value::Bool(true));
        assert_eq!(a.holds_for, Some(1.5));
        // Past the threshold and moving away: it never changes again.
        let old = ramp(3.0, 1.0);
        let b = comparison(&TermOp::Lt, old, Value::Float(2.0), &heap).unwrap().unwrap();
        assert_eq!(b.value, Value::Bool(false));
        assert_eq!(b.holds_for, None);
        // The ramp on the right.
        let c = comparison(&TermOp::Gt, Value::Float(2.0), age, &heap).unwrap().unwrap();
        assert_eq!(c.value, Value::Bool(true));
        assert_eq!(c.holds_for, Some(1.5));
    }

    #[test]
    fn rounding_holds_until_the_next_step() {
        let x = Ramp::new(3.25, 0.5);
        let a = builtin(RampOp::Floor, &[Value::Ramp(x)], Value::Float(3.0)).unwrap();
        assert_eq!(a.value, Value::Float(3.0));
        assert_eq!(a.holds_for, Some(1.5));
        let down = Ramp::new(3.25, -0.5);
        let b = builtin(RampOp::Int, &[Value::Ramp(down)], Value::Int(3)).unwrap();
        assert_eq!(b.holds_for, Some(0.5));
        let c = builtin(RampOp::Round, &[Value::Ramp(x)], Value::Float(3.0)).unwrap();
        assert_eq!(c.holds_for, Some(0.5));
        // On a step: the next tick.
        let on = Ramp::new(4.0, 1.0);
        let d = builtin(RampOp::Floor, &[Value::Ramp(on)], Value::Float(4.0)).unwrap();
        assert_eq!(d.holds_for, Some(0.0));
    }

    #[test]
    fn a_clamp_is_a_ramp_only_between_its_bounds() {
        let args = |v: f64| [ramp(v, 2.0), Value::Float(0.0), Value::Float(1.0)];
        let before = builtin(RampOp::Clamp, &args(-1.0), Value::Float(0.0)).unwrap();
        assert_eq!(before.value, Value::Float(0.0));
        assert_eq!(before.holds_for, Some(0.5));
        let during = builtin(RampOp::Clamp, &args(0.5), Value::Float(0.5)).unwrap();
        assert!(during.value.is_ramp());
        assert_eq!(during.holds_for, Some(0.25));
        let after = builtin(RampOp::Clamp, &args(3.0), Value::Float(1.0)).unwrap();
        assert_eq!(after.value, Value::Float(1.0));
        assert_eq!(after.holds_for, None);
    }

    #[test]
    fn min_and_max_follow_whichever_side_wins() {
        let x = ramp(0.25, 1.0);
        let a = builtin(RampOp::Min, &[x, Value::Float(1.0)], Value::Float(0.25)).unwrap();
        assert!(a.value.is_ramp());
        assert_eq!(a.holds_for, Some(0.75));
        let b = builtin(RampOp::Max, &[x, Value::Float(1.0)], Value::Float(1.0)).unwrap();
        assert_eq!(b.value, Value::Float(1.0));
        assert_eq!(b.holds_for, Some(0.75));
        let c = builtin(RampOp::Max, &[x, Value::Int(0)], Value::Float(0.25)).unwrap();
        assert!(c.value.is_ramp());
        assert_eq!(c.holds_for, None);
    }

    #[test]
    fn a_modulus_is_a_sawtooth() {
        let mut heap = Heap::new();
        let a = arithmetic(&TermOp::Mod, ramp(2.5, 1.0), Value::Float(2.0), &mut heap).unwrap().unwrap();
        assert_eq!(a.value.flat(), Value::Float(0.5));
        assert!(a.value.is_ramp());
        assert_eq!(a.holds_for, Some(1.5));
    }
}

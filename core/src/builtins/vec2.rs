//! Vector builtins: vec2, vec3, normalize, dot, cross, limit, rotate.

// `vec2` and `vec3` are heap-allocated (`Value::Vec2` / `Value::Vec3`), so
// that a `Value` stays 16 bytes — see docs/internals/Architecture.md, "Value". The shared
// natives (`normalize`, `dot`, `limit`, and `distance`/`mag`/`lerp` in
// `creative_coding`) take either kind and answer in the kind they were given.

use crate::native_fn::PetalCxt;
use crate::value::Value;

use super::require_args;

pub(super) fn native_vec2(state: &mut PetalCxt) -> Result<u32, String> {
    // `vec2(s)` is `vec2(s, s)`, as in GLSL.
    if state.arg_count() == 1 {
        let s = state.get_float(1)?;
        state.push_vec2(s, s);
        return Ok(1);
    }
    require_args(state, 2, "vec2")?;
    let x = state.get_float(1)?;
    let y = state.get_float(2)?;
    state.push_vec2(x, y);
    Ok(1)
}

pub(super) fn native_vec3(state: &mut PetalCxt) -> Result<u32, String> {
    // The GLSL forms besides three numbers: `vec3(s)` is `vec3(s, s, s)`,
    // and a `vec2` with a number on either side fills the three in order.
    let xyz = match state.arg_count() {
        1 => {
            let s = state.get_float(1)?;
            [s, s, s]
        }
        2 => match (state.get_value(1)?, state.get_value(2)?) {
            (Value::Vec2(id), _) => {
                let (x, y) = state.heap().get_vec2(id);
                [x, y, state.get_float(2)?]
            }
            (_, Value::Vec2(id)) => {
                let (y, z) = state.heap().get_vec2(id);
                [state.get_float(1)?, y, z]
            }
            _ => return Err("vec3() with two arguments takes a vec2 and a number".into()),
        },
        _ => {
            require_args(state, 3, "vec3")?;
            [state.get_float(1)?, state.get_float(2)?, state.get_float(3)?]
        }
    };
    push_vec3(state, xyz);
    Ok(1)
}

/// The components of a `vec3` argument, if `v` is one.
pub(super) fn vec3_parts(state: &PetalCxt, v: Value) -> Option<[f64; 3]> {
    match v {
        Value::Vec3(id) => Some(state.heap().get_vec3(id)),
        _ => None,
    }
}

/// Push a fresh `vec3`.
pub(super) fn push_vec3(state: &mut PetalCxt, [x, y, z]: [f64; 3]) {
    let v = state.heap_mut().vec3_value(x, y, z);
    state.push_value(v);
}

/// The component-wise form of a math builtin, as GLSL has it: when any of
/// the first `K` arguments is a vector, apply `f` to each component and
/// answer a vector of that kind, with a number argument standing for every
/// component (`clamp(v, 0.0, 1.0)`, `pow(v, 2.2)`, `min(v, w)`).
///
/// `Ok(None)` when no argument is a vector: the caller goes on to its scalar
/// form. A vec2 meeting a vec3, or an argument that is neither a number nor
/// a vector, is an error. The caller has checked the argument count.
pub(super) fn componentwise<const K: usize>(
    state: &mut PetalCxt,
    who: &str,
    f: impl Fn([f64; K]) -> f64,
) -> Result<Option<u32>, String> {
    let mut dim = 0usize;
    let mut parts = [None::<[f64; 3]>; K];
    for (i, slot) in parts.iter_mut().enumerate() {
        let (d, p) = match state.get_value(i + 1)? {
            Value::Vec2(id) => {
                let (x, y) = state.heap().get_vec2(id);
                (2, [x, y, 0.0])
            }
            Value::Vec3(id) => (3, state.heap().get_vec3(id)),
            _ => continue,
        };
        if dim != 0 && dim != d {
            return Err(format!(
                "{who}() got a vec{dim} and a vec{d}: the vectors must be the same kind"
            ));
        }
        dim = d;
        *slot = Some(p);
    }
    if dim == 0 {
        return Ok(None);
    }
    let mut comps = [[0.0f64; 3]; K];
    for (i, part) in parts.iter().enumerate() {
        comps[i] = match part {
            Some(p) => *p,
            None => match state.get_value(i + 1)? {
                Value::Int(n) => [n as f64; 3],
                Value::Float(x) => [x; 3],
                other => {
                    return Err(format!(
                        "{who}() expects numbers or vectors, got {} as argument {}",
                        other.type_name(),
                        i + 1
                    ));
                }
            },
        };
    }
    let at = |c: usize| f(std::array::from_fn(|i| comps[i][c]));
    if dim == 2 {
        state.push_vec2(at(0), at(1));
    } else {
        push_vec3(state, [at(0), at(1), at(2)]);
    }
    Ok(Some(1))
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn scale3(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

pub(super) fn native_normalize(state: &mut PetalCxt) -> Result<u32, String> {
    require_args(state, 1, "normalize")?;
    let v = state.get_value(1)?;
    match v {
        Value::Vec2(id) => {
            let (x, y) = state.heap().get_vec2(id);
            let m = (x * x + y * y).sqrt();
            if m < f64::EPSILON {
                state.push_vec2(0.0, 0.0);
            } else {
                state.push_vec2(x / m, y / m);
            }
            Ok(1)
        }
        Value::Vec3(_) => {
            let a = vec3_parts(state, v).unwrap();
            let m = dot3(a, a).sqrt();
            // The zero vector stays zero, as for vec2.
            let out = if m < f64::EPSILON {
                [0.0; 3]
            } else {
                [a[0] / m, a[1] / m, a[2] / m]
            };
            push_vec3(state, out);
            Ok(1)
        }
        _ => Err("normalize() expects a vec2 or vec3".into()),
    }
}

pub(super) fn native_dot(state: &mut PetalCxt) -> Result<u32, String> {
    require_args(state, 2, "dot")?;
    let (a, b) = (state.get_value(1)?, state.get_value(2)?);
    match (a, b) {
        (Value::Vec2(a), Value::Vec2(b)) => {
            let ((ax, ay), (bx, by)) = (state.heap().get_vec2(a), state.heap().get_vec2(b));
            state.push_float(ax * bx + ay * by);
            Ok(1)
        }
        (Value::Vec3(_), Value::Vec3(_)) => {
            let d = dot3(vec3_parts(state, a).unwrap(), vec3_parts(state, b).unwrap());
            state.push_float(d);
            Ok(1)
        }
        _ => Err("dot() expects two vec2 or two vec3 values".into()),
    }
}

/// `cross(a, b)`: the cross product of two vec3s — perpendicular to both, in
/// the right-handed sense (`cross(vec3(1, 0, 0), vec3(0, 1, 0))` is
/// `vec3(0, 0, 1)`).
pub(super) fn native_cross(state: &mut PetalCxt) -> Result<u32, String> {
    require_args(state, 2, "cross")?;
    let (a, b) = (state.get_value(1)?, state.get_value(2)?);
    match (vec3_parts(state, a), vec3_parts(state, b)) {
        (Some([ax, ay, az]), Some([bx, by, bz])) => {
            push_vec3(
                state,
                [ay * bz - az * by, az * bx - ax * bz, ax * by - ay * bx],
            );
            Ok(1)
        }
        _ => Err("cross() expects two vec3 values".into()),
    }
}

pub(super) fn native_limit(state: &mut PetalCxt) -> Result<u32, String> {
    require_args(state, 2, "limit")?;
    let v = state.get_value(1)?;
    match v {
        Value::Vec2(id) => {
            let max_mag = state.get_float(2)?;
            let (x, y) = state.heap().get_vec2(id);
            let m = (x * x + y * y).sqrt();
            if m > max_mag && m > f64::EPSILON {
                let scale = max_mag / m;
                state.push_vec2(x * scale, y * scale);
            } else {
                // Already short enough: hand back the same (immutable) vec2.
                state.push_value(v);
            }
            Ok(1)
        }
        Value::Vec3(_) => {
            let max_mag = state.get_float(2)?;
            let a = vec3_parts(state, v).unwrap();
            let m = dot3(a, a).sqrt();
            if m > max_mag && m > f64::EPSILON {
                push_vec3(state, scale3(a, max_mag / m));
            } else {
                // Already short enough: hand back the same (immutable) vec3.
                state.push_value(v);
            }
            Ok(1)
        }
        _ => Err("limit() expects a vec2 or vec3 as first argument".into()),
    }
}

/// `rotate(v, angle)`: `v` turned by `angle` radians, the same sense as
/// `vec2(cos(a), sin(a))` — so `rotate(vec2(1, 0), a)` is that vector.
pub(super) fn native_rotate(state: &mut PetalCxt) -> Result<u32, String> {
    require_args(state, 2, "rotate")?;
    match state.get_value(1)? {
        Value::Vec2(id) => {
            let a = state.get_float(2)?;
            let (x, y) = state.heap().get_vec2(id);
            let (s, c) = libm::sincos(a);
            state.push_vec2(x * c - y * s, x * s + y * c);
            Ok(1)
        }
        _ => Err("rotate() expects a vec2 as first argument".into()),
    }
}

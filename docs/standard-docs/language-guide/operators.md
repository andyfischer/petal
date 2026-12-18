# Operators

## Arithmetic

```petal
let a = 10 + 3    # 13
let b = 10 - 3    # 7
let c = 10 * 3    # 30
let d = 10 / 3    # 3
let e = 10 % 3    # 1
let f = -a        # -13
```

Float arithmetic works the same way. Mixed int/float operations promote to float.

Integer arithmetic is checked: a result outside the 64-bit range
(`9223372036854775807 + 1`, `-x` or `abs(x)` for the smallest integer) is a
runtime error, never a silent wraparound. Division and `%` truncate toward
zero (`-7 % 3` is `-1`), and dividing by zero is an error.

There are no bit operators; the bit operations are builtins on ints:
`bit_and`, `bit_or`, `bit_xor`, `bit_not`, `bit_shl` and `bit_shr`
(`bit_and(mask, bit_shl(1, 3)) != 0` tests bit 3). A shift drops the bits
it pushes out rather than raising an overflow error.

Float results are the same on every platform: `+ - * /` and `sqrt` are
exact by IEEE 754, and the transcendental builtins (`sin`, `exp`, `pow`,
...) use one portable implementation rather than the platform's math
library, so a replay or a state hash agrees between a native host and a
WASM one.

### Vectors

`vec2(x, y)` and `vec3(x, y, z)` are built-in vector values with float
components. The arithmetic operators work on them directly: `+ - * /` between
two vectors of the same kind is component-wise, a number on either side of
`+ - *` (or on the right of `/`) applies to every component, and `-v` negates.
Components read as fields.

```petal
import vec2
let p = vec3(1.0, 2.0, 3.0)
let v = vec3(0.5, 0.0, -1.0)
print(p + v * 2)     # vec3(2.0, 2.0, 1.0)
print(-p)            # vec3(-1.0, -2.0, -3.0)
print(p.x + p.z)     # 4.0
print(p == vec3(1.0, 2.0, 3.0))   # true
```

`mag`, `distance`, `normalize`, `dot`, `limit` and `lerp` take either kind;
`cross` is 3D and `rotate` 2D. A number divides a vector too (`1.0 / v`).
The math builtins that GLSL applies per component do the same on a vector,
with a number standing for every component: `floor(v)`, `pow(v, 2.2)`,
`min(v, w)`, `clamp(v, 0.0, 1.0)`, `smoothstep(0.0, 1.0, v)`, and `abs`,
`sign`, `ceil`, `round`, `fract`, `sqrt`, `exp`, `log` and the trigonometry.
`vec2(s)` and `vec3(s)` repeat one number, and `vec3(v, z)` extends a
`vec2`. See [vec2 builtins](../builtins/vec2.md).
A `vec2` is stored inline, while a `vec3` is a small immutable heap object —
three f64s do not fit in a value slot — so it costs an allocation to make but
otherwise behaves as a plain value. The one visible difference: a zero `vec2`
is falsy, whereas every `vec3` is truthy (like a record).

### Compound Assignment

```petal
let x = 10
x += 5   # x is now 15
x -= 3   # x is now 12
x *= 2   # x is now 24
x /= 4   # x is now 6
x %= 4   # x is now 2

let s = "pe"
s ++= "tal"       # "petal" — also works on lists: xs ++= [4]
let port = nil
port ??= 8080     # 8080 — assigns only when the value is nil
```

Each `x op= e` is exactly `x = x op e`: a rebind of a `let`, or with `set`, a
write to a `var` (`set count += 1`).

## Comparison and Logical Operators

```petal
# Comparisons (return bool)
x == y    x != y
x < y     x <= y
x > y     x >= y

# Logical operators (short-circuit)
a && b    # true if both true
a || b    # true if either true
!a        # negation
```

`==` compares by value. Lists, records and enum variants are equal when their
contents are (`{a: 1, b: 2} == {b: 2, a: 1}` is `true`; a class instance only
equals an instance of the same class), and functions are equal only to
themselves. Numbers compare exactly across int and float: `2 == 2.0` is `true`,
but a large integer is never equal to a float it merely rounds to
(`9007199254740993 == 9007199254740992.0` is `false`). NaN is unordered: every comparison with it,
including `NaN == NaN`, is `false` (and `sort` puts NaNs last).

Values that are `==` are the same key everywhere keys matter — a
[map](maps.md) and `memo(key)` included — so `memo({id: 1})` finds the same entry
each run, and `m[2]` and `m[2.0]` read one map entry.

## See also

- [core/math builtins](../builtins/math/index.md)
- [vec2 builtins](../builtins/vec2.md)

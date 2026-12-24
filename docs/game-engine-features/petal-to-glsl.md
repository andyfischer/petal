# Petal to GLSL (experimental)

`glsl` is a library, written in Petal, that turns a Petal function into GLSL
text. A host that draws with shaders can then take a shader hook as a Petal
lambda instead of GLSL inside a string:

```petal ignore
import glsl

let duotone = fn(fx: Fx, dark = :1b1040, light = :ffd9a0, amount = 0.6)
  let two = lerp(linear_to_srgb(dark), linear_to_srgb(light), fx_luma(fx.color))
  lerp(fx.color, two, amount)

let g = glsl.glsl_function(duotone, ENV)
# g.code:
#   vec3 two = mix(linear_to_srgb(params.dark), linear_to_srgb(params.light), fx_luma(fx.color));
#   fx.color = mix(fx.color, two, params.amount);
# g.params:  {dark: :1b1040, light: :ffd9a0, amount: 0.6}
```

**Experimental.** The library, its result record and the environment record
may change. It lives in [`core-stdlib/glsl`](../../core-stdlib/glsl/) and is
built on the [function introspection](../standard-docs/language-guide/function-introspection.md) builtins
`fn_info` and `fn_ast`, which are experimental too.

It reads the function; it never runs it. The function only has to be in the
subset below, and code outside it is refused with the line and column of the
construct.

- [Using it](#using-it)
- [The environment](#the-environment)
- [Hooks and plain functions](#hooks-and-plain-functions)
- [The subset](#the-subset)
- [Captures](#captures)
- [Caching](#caching)
- [Errors](#errors)
- [Limits](#limits)

## Using it

The `glsl` package is bundled in the runtime, so `import glsl` works in the
`petal` CLI and in every host with nothing registered (see
[core-stdlib](../../core-stdlib/README.md)). Then:

| | |
|---|---|
| `glsl.to_glsl(f, env?, opts?)` | the GLSL of `f` as one string: the functions it calls, then `f` itself. A refusal comes back as `#error to_glsl: <message> [line L, column C]`, which fails where the shader is compiled |
| `glsl.glsl_function(f, env?, opts?)` | the same as parts, for a host: `{error, kind, code, common, name, signature, params, param_types, uniforms, uniform_names, uniform_types, taps, taps_in_loop, code_hash}` |
| `glsl.glsl_error_text(err)` | `"message [line L, column C]"` for the `error` of a result |

The result of `glsl_function`:

| Field | |
|---|---|
| `error` | `nil`, or `{message, line, column}` |
| `kind` | `"hook"` or `"function"` ([below](#hooks-and-plain-functions)) |
| `code` | a hook: the statements of its body, one per line. A function: its whole definition |
| `common` | the GLSL functions `code` calls, `""` when there are none |
| `name` | a function: its GLSL name. A hook: `env.entry` |
| `signature` | a hook: `void <entry>(inout <Struct> <self>)` |
| `params`, `param_types` | a hook: `{name: default}` and `{name: glsl type}` for each parameter after the first |
| `uniforms`, `uniform_types` | `{name: current value}` and `{name: glsl type}` for each captured float, vector or color the code reads |
| `uniform_names` | the list of those names |
| `taps`, `taps_in_loop` | how many times the functions named in `env.count` are called, with constant-bound loops multiplied out (`nil` when a loop's bounds are not constant), and whether any call sits in a loop |
| `code_hash` | the function's [`code_hash`](../standard-docs/language-guide/function-introspection.md#code_hash) |

`opts`:

| | |
|---|---|
| `name` | a prefix for the GLSL functions emitted (`{name: "streak"}` names a helper `streak_weight`), and the name of a translated lambda |
| `inline_captures` | `true` writes captured floats, vectors and colors into the text as constants instead of making them uniforms ([Captures](#captures)) |

## The environment

The library knows Petal and GLSL and nothing about any engine. What the
shader side provides is the `env` record:

```petal ignore
let ENV = {
  # The structs a function may take as its first parameter, with field types.
  structs: {Fx: {color: "vec3", uv: "vec2", time: "float", resolution: "vec2"}},
  # Functions the shader has that Petal does not: argument and return types.
  functions: {
    src: {args: ["vec2"], returns: "vec3"},
    fx_luma: {args: ["vec3"], returns: "float"},
  },
  self: "fx",           # the struct's name in the shader (default: the parameter's name)
  result: "color",      # the field the body's value is assigned to
  uniforms: "params",   # uniforms are read as params.<name> ("" for bare names)
  count: "src",         # calls to count into `taps` (a name or a list)
  entry: "effect",      # the hook's function name in `signature` and `to_glsl`
}
```

A call of a name in `functions` is emitted as written, with its arguments
checked against the signature. Petal's checker does not know these names
unless something declares them, so the host declares them as `native fn`s in
a package the script imports; a file of shader lambdas that is only ever
translated, never run, is checked with `petal lint --lenient`, which reports
the unknown names without failing.

## Hooks and plain functions

**A hook** is a function whose first parameter is annotated with a struct of
the environment (`fx: Fx`). That parameter is the shader's `inout` struct.
Every other parameter is a uniform and needs a default, which is its default
value; its type is its annotation, or what the default implies (a number is
`float`, a color is `vec3`, `vec2(...)` / `vec3(...)` are themselves). The
value of the body is assigned to `<self>.<result>`, and `return e` becomes
that assignment followed by `return;`.

**A plain function** is anything else. Every parameter needs an annotation
(`float`, `int`, `bool`, `vec2`, `vec3`, or a struct), the return type is the
declared one or what the body implies, and the result is one GLSL function:

```petal ignore
fn weight(i: int, n: int) -> float
  1.0 - abs(i) / (n + 1.0)
print(glsl.to_glsl(weight))
# float weight(int i, int n) {
#     return 1.0 - float(abs(i)) / (float(n) + 1.0);
# }
```

A function called from translated code is translated the same way, once, and
lands in `common`. It has to be a named `fn` or a lambda the code captures.

## The subset

| Petal | GLSL |
|---|---|
| `float`, `int`, `bool`, `vec2`, `vec3` | the same |
| a color literal `:1a2a6c` in a body | a linear `vec3` constant |
| `+ - * /` | the same. An int meeting a float or a vector is converted: a literal is re-printed (`1` becomes `1.0`), anything else is wrapped in `float(...)`. GLSL ES has no implicit conversion |
| `%` | `%` on ints, `mod(a, b)` on floats |
| `< <= > >= == !=`, `&& \|\| !`, unary `-` | the same; conditions must be real bools |
| `v.x`, `v.xy`, `fx.color` | the same |
| `floor ceil fract round sin cos tan asin acos atan exp log sqrt radians degrees normalize abs sign min max clamp smoothstep pow dot cross distance` | the same name |
| `lerp`, `mag(v)`, `mag(x, y)`, `atan2`, `hypot`, `pi()` | `mix`, `length(v)`, `length(vec2(x, y))`, `atan(y, x)`, `length(vec2(x, y))`, the constant |
| `vec2(...)`, `vec3(...)`, `float(x)`, `int(x)` | the same, arguments converted to float |
| `bit_and`, `bit_or`, `bit_xor`, `bit_shl`, `bit_shr`, `bit_not` on ints | `&`, `\|`, `^`, `<<`, `>>`, `~` |
| `step`, `mod` | passed through (GLSL has them; Petal does not, so such a function cannot also run on the CPU) |
| `let`, `var`, `set`, `set x += e` | a typed declaration, an assignment. A second `let x` gets a new name (`x_1`); a name that is a GLSL keyword or function gets a trailing `_` |
| `if` as a statement, `else if`, `else` | `if (...) { ... } else { ... }` |
| `if` as a value | `c ? a : b`, or a temporary assigned in both arms when an arm has statements |
| `for i in range(a, b)` (and a literal step) | `for (int i = a; i < b; i++)` |
| `while`, `break`, `continue`, `return` | the same |

Refused: strings, lists, records (other than a color literal), `match`,
`state`, `for` over a list or used as a value, lambdas as values, named
arguments, method calls, recursion, assigning to a parameter, and any
function that is neither in the table, in the environment, nor a translatable
Petal function.

Where the two languages differ at the edges, the translation follows GLSL:
floats are 32-bit, ints wrap instead of failing, `mod` floors where Petal's
`%` truncates (they differ for negative operands), and `round` at `.5` is left
to the GLSL implementation where Petal rounds away from zero.

## Captures

What a function reads from outside itself is a capture, and `fn_info` gives
its current value. By its type:

| Captured value | In the shader |
|---|---|
| an int, a bool | written into the text. Ints are structural: loop bounds, tap counts |
| a float, a `vec2`, a `vec3`, a color | a uniform, read as `params.<name>`; its current value is in `uniforms` on every call |
| a function | translated, as a helper in `common`. A helper's own captured floats are uniforms named `<helper>_<name>` |
| anything else | refused where it is read |

Making floats uniforms means the text depends on the code alone. A value that
changes every frame, or a constant being tuned live, changes a uniform and
compiles nothing. `{inline_captures: true}` writes them into the text
instead, for a host that has no place for extra uniforms; the text then
changes whenever such a value does.

## Caching

A script runs once per frame, so `to_glsl(fn ... end)` is called every frame
with a new closure. The translation is kept in a
[`memo`](../standard-docs/language-guide/memo.md), under the function's
[`code_hash`](../standard-docs/language-guide/function-introspection.md#code_hash), the captured
values that are written into the text, the environment and the options. A
frame with a cache hit costs one `fn_info` per function involved and a memo
lookup; the syntax tree is not fetched.

Because the key is the code and not the closure, a new closure each frame
still hits. A reload that changes the program drops every memo entry
([Memo and hot reload](../standard-docs/language-guide/memo.md#memo-and-hot-reload)), so it
translates once more and the frames after it hit again. Measured by `core/tests/all/fn_introspection.rs`
(`a_script_that_translates_every_frame_translates_once_per_change`), for a
lambda with one helper, a captured int and a captured float that changes
every frame, with the call memo on and with it off:

| | Translations |
|---|---|
| the first frame | 1 |
| the next 11 frames (the captured float moves every frame) | 0 |
| a reload that adds a comment | 0 |
| a reload that adds an unrelated function and binding (a full recompile) | 1 |
| a reload that changes a captured float | 1 (the same text; the uniform's value changes) |
| a reload that edits the lambda's body | 1 |
| a reload that edits the helper | 1 |
| a reload that changes a captured int (a loop bound) | 1 |

A frame with a cache hit runs about a tenth of the VM instructions of the
frame that translates.

The call memo does not add to this. It replays the capture walk inside
the library, but not the call of `glsl_function` itself: to match the call it
compares the closure's captures, which for a library function are the
library's other functions, and that comparison runs past the memo's budget.
The `memo` is what makes the call cheap.

One limit. A reload that only moves code (whitespace, comments) keeps the
cached result, so the `line` / `column` of a cached *error* can be stale until
the next edit that changes the program.

## Errors

`glsl_function` returns the first problem as `error`, with the position of
the construct in the function's own file:

```
a condition must be a bool, found float (GLSL has no truthiness) [line 24, column 45]
IndexAccess has no GLSL form [line 21, column 60]
no GLSL operation between vec3 and vec2 [line 36, column 44]
the function returns the new `fx.color` (vec3), found float [line 33, column 48]
param `amount` needs a default (it is the param's default value) [line 30, column 15]
```

It does not print and does not fail the run, so the caller decides how to show
it. `petal lint` accepts all five of those programs: its inference is
shallow by design, and the translator does its own.

`core-stdlib/glsl/tests/` holds eleven post effects and their GLSL;
`the_eleven_effects_translate_to_the_stand_ins_glsl` checks the output byte
for byte (with `inline_captures: true`).

## Limits

- **A hook assigns one field.** Surface, vertex and sky hooks, which write
  several fields, cannot be written yet.
- **`vec4`, matrices, integer vectors and arrays** do not exist in Petal, so
  code that needs them stays GLSL.
- **Not every translatable function also runs on the CPU.** Petal has no
  swizzles (`v.yx`), no `vec3(color)` and no `step` / `mod` builtins, and a
  color is a record there, not a `vec3`.
- **No `uint`.** The bit builtins translate on GLSL's 32-bit signed `int`.
- **`mod` and `round` follow GLSL**, not Petal, on negative operands and at
  `.5`.
- **`map_range`, `safe_div`, `limit`, `rotate`** have no expansion.
- **The shader environment has no Petal side.** Names like `src` are known to
  the translator through `env` only; the checker needs them registered by the
  host, and Petal's `noise` is not the shader's.
- **Class fields come from `env`**, not from the class declaration.
- **Errors are returned, not raised.**
- **The C bridge** does not expose function values; a host takes the GLSL as
  a string from Petal code.

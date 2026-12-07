# Upstream asks from nearby projects: verdicts (2026-12-07)

The language and core-library asks in the "upstream ideas" docs of the
projects that use Petal, judged with
[`judge-language-suggestions`](../skills/judge-language-suggestions.md):

- Spot: `~/spot/docs/petal-upstream-ideas.md` (P1–P10) and
  `~/spot/gui/docs/upstream-ideas.md` (G1–G22, numbered in file order)
- petal-creative: `~/petal-creative/docs/petal-upstream-ideas.md` (O1–O48,
  numbered in file order under "Open")
- Legends: `docs/plan/petal-workstream.md` (P1–P11), the compute spike
  `docs/plan/evidence/M2/petal-compute-spike.md`, the M3 bridge spike and the
  M4 determinism report (filed here as
  [deterministic-math-builtins.md](deterministic-math-builtins.md))
- Cheesecake: `docs/tasks/petal-glsl.md` (§1–§9, G-numbers),
  `docs/tasks/retained-optimization.md`, `docs/tasks/petal-performance.md`
- scrape-lab: `~/scrape-lab/docs/petal-upstream-ideas.md` (#1–#28)

Asks already done upstream are left out. So are asks about another repo's own
code, and asks about `core-sdk/programs-as-documents` (Spot G1–G17,
petal-creative O1–O3, O6, O29): those are library backlog for that crate,
not language changes.

## Done in this pass

### Numeric types for Petal → GLSL (Cheesecake §5–6, Legends P7)

The ask was "more numeric types": `u32` with wrapping and bit operations,
`vec4`/`ivec`/matrices, and a float32 mode. What both projects actually hit
is narrower: an integer hash cannot be written at all, and a shader function
cannot also run on the CPU.

- **Bit operations: Accept with changes.** `bit_and`, `bit_or`, `bit_xor`,
  `bit_not`, `bit_shl`, `bit_shr` as core builtins on `int`, not as
  operators. Three projects need bits today:
  - Moses tests flags with `(mask / POW2[b]) % 2`;
  - Cheesecake builds collision masks by subtraction
    (`~/cheesecake/games/tornado_chaser/ragdoll.ptl:106`,
    `config.L_ALL - config.L_CAR`), which is wrong whenever the bit is not
    already set;
  - Legends needs an integer hash that is exact on both the CPU and the GPU.
  
  There is no userland form for XOR short of a loop over bits. The
  *operators* `& | ^ << >>` stay where the owner put them (held back,
  needing a proposal): functions cost no syntax, and the `glsl` library
  translates them to GLSL's operators. A 32-bit hash is exact on the CPU
  with them (multiply by 16-bit halves to stay inside `int`); the `glsl`
  tests show `lowbias32`.
- **Component-wise vector math: Accept.** `abs sign floor ceil round fract
  sqrt exp log sin cos tan asin acos atan pow min max clamp smoothstep` take
  a `vec2`/`vec3` with a number broadcast to every component; `s / v`
  works; `vec2(s)`, `vec3(s)`, `vec3(v2, z)` and `vec3(x, v2)` construct.
  The checker knows the forms. Before this, each of these was a runtime
  error or a checker warning, so a translatable function could not be
  unit-tested in Petal. It also helps any 2D/3D game or creative-coding
  script, not only shaders.
- **`u32` as a type, wrapping arithmetic: Defer** to Legends M9, together
  with the WGSL backend and the kernel form that the compute spike lists. The
  CPU reference no longer needs it. What would change my mind: a translated
  kernel that needs `uint` in GLSL/WGSL, which the bit builtins on a 32-bit
  `int` cannot express. Then propose it with `propose-language-change`.
- **`vec4`, `ivec`, matrices: Defer.** The only evidence is shader hooks.
  Cheesecake's own plan (§2–3) would remove Rivet's need through "a hook
  returns a record of the fields it changes". Revisit once that is designed.
- **Float32 mode: Reject.** Legends measured that it does not reach bit
  equality (Metal fuses multiply-adds and approximates `sin`), and Petal
  numbers are f64 by design ([../dev/vec3.md](../dev/vec3.md)).
- **Swizzles (`v.yx`, `.r`): Defer.** The evidence is shader-only, and a
  field-name surface is hard to take back.
- **`step`, float `mod` as Petal builtins: Reject.** `step` is one line in
  userland. A `mod` that floors beside a `%` that truncates is a trap. The
  translator already passes both through.

### Deterministic math builtins (Legends M4): Accept

`sin cos tan asin acos atan atan2 hypot exp log pow rotate` now use the
`libm` crate (rust-lang's pure-Rust musl port, no dependencies). They give
the same bits on every target, where the platform libms differ in the last
bit. This matters beyond Legends:
- Petal's own replays, forks, `speculate` and the golden corpus assume a run
  is reproducible;
- the playground runs the same programs in WASM.

`+ - * / sqrt` were already exact everywhere. The host-override option is not
needed.

### Smaller items done in this pass

- **Parse errors that name the fix** (scrape-lab #26; petal-creative O22,
  O24, O32). Three of the six are done:
  - `[a, ...xs]` now says lists have no spread and suggests `[a] ++ xs`;
  - `fn(x) -> let ...` now says the lambda is one expression and points
    to the block form;
  - `{"k": v}` now suggests the computed key `{["k"]: v}`.
  
  Tests are in `core/tests/all/parse_hints.rs`.
- **A negative draw size is 0** (petal-creative O5). Before, it wrapped to a
  huge `u32`, which petal-sdl drew differently for fill and outline. Target
  and cache ids still decode as given.

## Accepted, not yet done

Small, and each one is met in two or more projects:

- **The rest of the error messages** (scrape-lab #26; petal-creative O36,
  O37):
  - `elif` should suggest `else if`;
  - bare `y += 2` should suggest `set y += 2`;
  - `"props={...}"` should name `\{`.
- **A local that shadows a function** (petal-creative O19, scrape-lab #16):
  extend `shadows-builtin` to imported and top-level functions the same
  scope calls.
- **Bugs:**
  - `text_width` at weight 600 measures the regular face (Spot G18);
  - a `//` comment inside a children hole does not lex (O26);
  - `pb_vm_restart` leaves segments undropped (Legends bridge spike,
    Upstream 7);
  - the Eggheist memo miss (Cheesecake `retained-optimization.md:121`)
    needs a Petal reproduction first.
- **Performance, all programs:**
  - top-level `fn`s are re-made every run (Cheesecake, about 900
    `MakeClosure` a frame);
  - a process-wide cache of compiled modules (Spot G15: 41% of samples are
    compiling).
- **A positioned parse `Diagnostic`** (Spot P10): every tool that parses
  scrapes `[line N, column M]` back out of a string
  (`core/src/error_json.rs`).

## Deferred

| Ask | Why, and what would change it |
|---|---|
| Optional indexing `xs?[i]` (scrape-lab #18) | One project; `first`, `get_in` and `?.` cover it. More projects asking |
| Rebuilding an element with changed props/children (petal-creative O8) | Real, in two tools, but needs a design (`propose-language-change`) |
| Keep `+=`, comments and colour literals in the AST (Spot P4) | Touches every AST consumer for one transpiler; the CST has them |
| Per-expression inferred types for tools (Spot P2) | One consumer, and the checker is deliberately shallow |
| `@component(...)` annotation (Spot P3) | Spot's own vocabulary; `@doc` shows the mechanism, but the meaning belongs to Spot |
| State keyed by a value rather than call-site ordinal (Spot G14) | A known open item (`docs/dev/state-call-paths.md`); needs its own design |
| Missing-record-key warnings (petal-creative O21) | Waits on nullable-types phase 2, which is undecided |
| Memo misses scopes that reach a module `var` (petal-creative O4) | Measured as a net loss once; needs a profile on a second program |
| Workspace manifest, `main =` key (O9, O20) | Tooling; packages were renamed since, so re-check the need |
| Finer invalidation classes, memo stats struct, segment conformance kit (Legends bridge spike) | C bridge work for one host; take them up when Legends M5–M7 needs them |
| Bulk typed `F64Array` channels through the bridge (Cheesecake) | Growable numeric arrays are on the owner's held-back list |
| Native effect annotations (Cheesecake) | Already a proposal ([../proposals/native-effect-annotations.md](../proposals/native-effect-annotations.md)) |

## Rejected

| Ask | Rule it fails | Userland |
|---|---|---|
| List spread `[...xs, y]` (O24, scrape-lab #26) | Petal already solves it | `xs ++ [y]`; the error will say so |
| `flatten(xs, depth)`, `compact` (O11) | Doable in userland | `flat` plus `filter(xs, fn(x) -> x != nil)` |
| Quoted record keys `{"k": v}` (O32, scrape-lab #9) | Declined earlier; nothing new | `{["k"]: v}`; the error will say so |
| Dates and URLs in core (scrape-lab #5) | Declined earlier: core stays small and deterministic | A package, as scrape-lab has |
| Float32 mode, `step`/`mod` builtins | See above | — |

Host and editor asks are integration work, not core: cursor shapes, pinch,
window colour space, glyph fallback and an editor host in
`petal-desktop-sdl` (petal-creative O10, O13–O16).

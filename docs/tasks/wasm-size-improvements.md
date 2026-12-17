# Wasm size improvements

Status: 2026-12-17. Finished items (comment stripping in embedded sources,
binary draw commands, `pkgman` out of the library, bloom/glsl/text_layout
opt-in, `@doc` stripping, the `--light` build, one shared cold sort) have been
removed from this doc; see the log. Everything below is
open.

Goal: the browser runtime under 1 MB. Compressed, the default build is under 1 MB with brotli and the `--size`
build is under 1 MB with gzip. Live editing is a core feature, so the
compiler always ships; raw size comes down only by trimming everything.

All numbers are for **petal-web-canvas**, the runtime the website and the
diagram canvas use, built as `build-wasm.sh` builds it: release, LTO,
`codegen-units = 1`, `wasm-bindgen --target web`, then `wasm-opt -O` with
the feature flags in `rust/Cargo.toml`. gzip is `-9`, brotli is quality 11.

## Current size

| Build | Raw | gzip | brotli |
|---|---|---|---|
| 2026-11-08 (`a18ce96a`) | 3.83 MB | 1.35 MB | 959 KB |
| 2026-12-17, before (`5fd29ca2`) | 5.77 MB | 2.04 MB | 1.44 MB |
| **Whole build now** | **4.84 MB** | **1.74 MB** | **1.24 MB** |
| **`--light` now** | **3.02 MB** | **1.13 MB** | **847 KB** |

The runtime grew by half in the five weeks before 2026-12-17, with nobody
watching: edit mode and `migrate_old_code` joined the web canvas (1.15 MB raw
together), and the bundled sources gained `@doc` text (337 KB).

Frame cost of the optimization level (the website's nine sketches, sum of
median frames, Node): `3` 9.5 ms, `2` 9.5 ms, `s` 11.0 ms, `z` 13.3 ms.

## What the size is made of (2026-11-05)

From `twiggy top` on the bindgen output before `wasm-opt` (4.29 MB without its
name section), before this work. Since then `.rodata` has lost the comments
(367 KB) and then bloom, glsl and text-layout, `pkgman` is gone and
serde_json is a little smaller:

| Area | Bytes | Notes |
|---|---|---|
| Compiler front and middle end | ~1.25 MB | `compiler` 427K, `static_cache` 161K, `static_classify` 148K, `parse` 144K, `typecheck` 95K, `fn_introspect` 71K, `cst_project` 66K, `pkgman` 59K, `module` 59K, `ast`/`lexer`/`package` ~100K |
| Bytecode backend and VM | 466K | lowering, escape analysis, copy propagation, the VM |
| `.rodata` | 537K | ~372K embedded Petal source (ui prelude 198K, bloom 95K, glsl 42K, text-layout 19K, core packages 19K), ~165K strings and tables |
| std / core / alloc generics | ~445K | |
| `hashbrown` | 288K | 254 monomorphized instances |
| Drop glue | 230K | `drop::<Env>` alone is 64K |
| `builtins` / `env` | 189K / 154K | |
| `petal_ui` | 183K | draw, text, input, hit testing |
| `serde_json` | 50K | still used by `get_state_json`, `set_state_json`, `register_package`, results |

About three quarters of the binary is the compiler. A page that only plays a
finished program downloads all of it.

## The ideas

| # | Idea | Est. saving (raw / gzip) | Cost | Status |
|---|---|---|---|---|
| 3 | Leave `fn_introspect` out of wasm | −50 KB raw of the `--light` build | `fn_info`/`fn_ast` unavailable in the browser | Not started |
| 5 | Serve it compressed | 3.02 MB → 1.13 MB (gzip) or 847 KB (brotli) transferred | hosting config | Not started (outside this repo); petal-lang.org served wasm uncompressed on 2026-12-17 |
| 6 | `opt-level z` + `-Oz` for `--light` | less than the step from 2 to `s` | frames 1.2x slower again | Available as `--light --size` |
| 7 | Nightly `immediate-abort` + `fmt-debug=none` | another −155 KB / −60 KB on top of 6 | no panic messages; nightly toolchain | Not started |
| 8 | Build the AST once (drop the parser's direct AST or `cst_project`) | ~−66 KB | refactor of the parse path | Not started |
| 9 | Cut generic instantiations (hashbrown, drop glue) | ~−100–200 KB (guess) | broad refactor | Not started |

Item 3 costs nothing at run time, but takes `fn_info` away from playground
sketches.

### 3. Leave `fn_introspect` out of wasm

It backs the experimental `fn_info` / `fn_ast` and `Env::function_params`
(the C bridge). The bundled `glsl` library calls `fn_info`/`fn_ast` to
translate lambdas; `glsl` is already opt-in (the `glsl` feature of `petal`,
off in the wasm builds), so only the `fn_introspect` work is left. Turning
on `glsl` should turn on `introspection`. A downstream game engine also calls them
(from its effects package and one game), natively.

It is less separable than the libraries were. The 679-line module is mostly the
AST-to-record walker, but its `Cache` is a field of every `Program`
(`program.introspect`, built in `compiler` and `program_analysis`, cleared in
`env/reload.rs`), `Env::function_params` reads its parameter metadata, the
VM dispatches the two intrinsics (`vm/introspect.rs`, `vm/native.rs`), and
`core/packages/core/src/introspect.ptl` declares them in every file's scope.

Plan: a feature `introspection` (enabled by `cli/`, the C bridge, and by
`glsl`). Split the module: parameter metadata (name, annotation, default
source), which `function_params` needs, stays; the `fn_ast` walker and the
JSON value building go behind the feature. Without it the two intrinsics stay
registered and declared (so programs type-check the same everywhere) but
return an error saying the build has no introspection.


### 5. Serve it compressed

The cheapest saving left, and it is set where the site is hosted. nginx's
`gzip` covers only the types in `gzip_types`, which leaves `application/wasm`
out by default.

### 7. Nightly panic and formatting flags

`-Zbuild-std=std,panic_abort` with `-Zunstable-options -Cpanic=immediate-abort
-Zfmt-debug=none -Zlocation-detail=none` saved another 155 KB raw on top of
`opt-level z`. Costs: a nightly toolchain in CI, no panic message for
`console_error_panic_hook` to log, and `{:?}` printing nothing, which breaks
any user-visible message built with `Debug`.

### 8. Build the AST once

`cst::driver::parse_source_phased` has the parser build an AST directly *and*
record CST events. It then builds the green tree and projects a second AST
from it (`cst_project`). The direct AST is used only for a debug-build
differential check, but both paths ship in release. Dropping one saves
`cst_project` (66K) or the parser's AST building, and makes parsing faster.

### 9. Fewer generic instantiations

hashbrown is 288K over 254 instances, and drop glue is 230K. Fewer distinct
map key/value types (or type-erased maps on cold paths), and boxing rarely
used large `Env` fields, would cut both. Measure with `twiggy top` and
`twiggy dominators` per change.

## How to measure

```bash
cd integrations/petal-web-canvas/rust
cargo build --release --target wasm32-unknown-unknown
wasm-bindgen --target web --out-dir /tmp/bg target/wasm32-unknown-unknown/release/petal_web_canvas.wasm
wasm-opt -O --enable-bulk-memory --enable-multivalue --enable-mutable-globals \
  --enable-nontrapping-float-to-int --enable-reference-types --enable-sign-ext \
  /tmp/bg/petal_web_canvas_bg.wasm -o /tmp/opt.wasm
ls -l /tmp/opt.wasm; gzip -9c /tmp/opt.wasm | wc -c
twiggy top -n 40 /tmp/bg/petal_web_canvas_bg.wasm   # before wasm-opt, names intact
```

The `wasm-bindgen` CLI version must match the `wasm-bindgen` crate in the
build's lock file (`cargo install wasm-bindgen-cli --version <x>`). For a
per-module breakdown, run `twiggy top -n 100000 --format csv` and sum
`ShallowSize` by the path prefix of each name.

## Log

- 2026-11-05: measured and broke down the size, and wrote down items 1–10.
  Did item 1 (−170 KB of `.rodata`) and item 4 (draw commands binary, −13 KB
  of code). Together: 3.93 → 3.75 MB raw, 1.37 → 1.31 MB gzip, 985 → 932 KB
  brotli.
- 2026-11-05: moved `pkgman` into its own crate, `core-sdk/petal-pkgman`,
  linked only by the CLI (#23).
- 2026-11-08: removed the finished items (1, 4, `pkgman` half of 3) from
  this doc. Remaining items keep their numbers.
- 2026-11-08: dropped item 10 (a player build without the compiler): live
  editing is a core feature. Recorded the modularity findings for 2 and 3.
- 2026-11-08: did item 2. bloom, text_layout and glsl are cargo features of
  `petal` (`bloom` implies `text_layout`; `libraries` turns on all three),
  on for the CLI, Garden's native binaries, petal-desktop-sdl, the C bridge
  (default) and petal-ui-headless (default); off for petal-web-canvas,
  petal-web-html and garden-web. A missing one fails `import` with an error
  naming its feature. petal-web-canvas: 3.94 → 3.83 MB raw (−109 KB),
  1.38 → 1.35 MB gzip (−26 KB), 980 → 959 KB brotli (−21 KB), measured
  against `312651c8`.
- 2026-11-10: garden-script stopped registering its own `include_str!`
  copies of bloom and text_layout, which native Garden carried beside petal's
  bundled ones and which garden-web carried in spite of building `petal`
  without them. Native Garden now has one copy (petal's); garden-web has
  none, since no DM gallery sample imports either. garden-web's
  pre-`wasm-opt` release `.wasm`: 5,128,199 → 5,011,851 B (−116 KB raw),
  1,656,434 → 1,622,193 B gzip -9 (−34 KB).
- 2026-11-10: `petal bundle` carries each bundled library the program
  imports (bloom brings text_layout) with its `[requires]`, so a host built
  without the libraries runs the bundle; `--no-libraries` leaves them out.
- 2026-11-10: petal-web-canvas builds with `bloom` again (it brings
  text_layout): bloom owns the widgets now (core-stdlib/ui/docs/widgets.md),
  and the playground's examples import it. Pre-`wasm-opt` release `.wasm`:
  4,764,601 → 4,855,569 B (+91 KB raw), 1,490,246 → 1,513,305 B gzip -9
  (+23 KB). Removing the deprecated `ui/widgets` at the end of its
  deprecation period takes back about half of the `ui` prelude's embedded
  source.
- 2026-12-17: 5.77 → 4.84 MB raw for the whole build (2.04 → 1.74 MB gzip),
  and a `--light` build at 3.02 MB (1.13 MB gzip), in these steps:
  - `core/build.rs` blanks `@doc` and `@module_doc` in the sources a wasm
    build embeds: 337 KB of 584 KB. Loading a sketch is about 10% faster too.
  - `opt-level = 2` instead of 3 for petal-web-canvas: −340 KB raw, frames no
    slower. garden-web is at `s`.
  - `petal::cold_sort`: compile-time code sorts through one shared routine.
    Each `slice::sort*` call site had its own driftsort (59 copies, 400 KB);
    −263 KB raw, −77 KB gzip on the whole build.
  - edit mode and `migrate_old_code` are features of petal-web-canvas
    (`edit`, `migrate`, both default). `--light` leaves them out (−1.15 MB
    raw, −413 KB gzip measured before the other steps) and builds at `s`.
  - bloom stays in `--light`: without its docs it costs 22 KB gzip.
  - garden-web: 4.64 MB (vendored 2026-11-20) → 3.56 MB raw, 1.68 → 1.36 MB
    gzip.

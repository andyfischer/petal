# text-layout

Placing text, written entirely in Petal. Cap-height centring, alignment on both
axes, wrapping, elision, text in several styles and caret hit-testing — about 700 lines of `.ptl` over
five host natives, and not one line of Rust.

```petal
import text_layout
import ui

# One line, centred the way a designer means centred.
text_layout.draw_text_line("Save", r, style, "center")

# A paragraph: wrapped, two lines at most, the second one elided.
text_layout.draw_text_block(summary, card, style, {lines: 2, lead: 1.15})

# A path that has to fit a column.
text_layout.elide(path, style, col.w, "tail")     # "…/src/place.ptl"
```

## Why not center it by hand

The obvious way to center a label looks right and is not:

```petal ignore
import ui

draw_text(label, {x: x, y: r.y + (r.h - size) / 2}, style)
```

That line assumes the run is `size` px tall and starts at `y`. But `y` is the
top of the run's line box, the baseline sits some way down inside it, and a
capital reaches neither edge. So the label lands a pixel or two high at 14 px
and visibly high at 32.

`text_metrics(style)` reports the real numbers, in pixels: where a run's
baseline falls below the `y` `draw_text` is given, how far its descenders go,
how tall a capital and an "x" are, and how far apart to set two lines. This
library turns those into the `y` to draw at.

```
  y ──────────────────────────── the point draw_text was given
    │  ▲ baseline
    │  │            ┌───┐   ▲ cap_height
    │  │      ┌──┐  │   │   │        ▲ x_height
    │  ▼      │  │  │   │   │        │
  baseline ───┴──┴──┴───┴───▼────────▼
    │  ▲ descent      │
    │  ▼              g
  ───────────────────────────── y + line_height (the next line's y)
```

"Centred" here means the **cap height** is centred, not the line box. A label
like "Save" has no descender, so centring its line box leaves it looking high;
centring the cap height is what a designer means by "centred in the button".

## Requirements

A host that provides the `ui` interface — one that embeds
[`petal-ui`](../../core-stdlib/ui/): Garden panels, `petal-desktop-sdl`,
`petal-web-canvas`, the `petal-ui-run` driver, or your own embedder calling
`petal_ui::register_all`. The manifest says so (`[requires] ui = ">=0.1"`),
so a script that imports `text_layout` is refused at load anywhere else, and
`petal lint` reports the requirement. It asks for no natives of its own, no
fonts and no files at runtime.

A host that publishes no vertical metrics is not an error: `text_metrics`
answers with typical UI-sans proportions, which are much closer than the
assumption they replace. A host that measures its own face publishes it with
`bind_text_vertical_metrics`, and then the placement is exact.

## Installing it in a project

There is nothing to install where the library is bundled: the `petal` CLI,
and every host that builds the `petal` crate with its `text_layout` (or
`bloom`, or `libraries`) feature, `petal-web-canvas` included. So
`import text_layout` works there. `petal-web-html` leaves it out. The directory is `text-layout` and the package is `text_layout` — a
package name is the first segment of an import path, so it has to be
spellable as an identifier.

```bash
petal lint myapp/app.ptl                  # requires host interfaces: ui >=0.1 (text_layout)
petal-ui-run myapp/app.ptl --frames 60
```

To use a different copy, copy this directory (manifest included) into the
project and name it under `[dependencies]` in the project's `petal.toml`
(`text_layout = { path = "third_party/text-layout" }`), or drop it at
`vendor/text_layout`. A host that registers its own copy
(`env.add_package(dir)`, `env.register_package("text_layout", MODULES)`) wins
over both. See [Modules and packages](../../docs/standard-docs/modules/index.md).

## The modules

| Module | Contents |
|--------|----------|
| `text_layout` (`src/text_layout.ptl`) | The facade. Named like the package, so a bare `import text_layout` finds it |
| `text_layout/place` | One line: `text_baseline`, `text_top`, `text_line_y`, `text_align_x`, `text_place`, `draw_text_line`, `draw_text_baseline` |
| `text_layout/fit` | Making it fit: `wrap_text`, `elide`, `clamp_lines`, `line_step`, `lines_width`, `lines_size`, `caret_index`, `caret_x`, `caret_rect` |
| `text_layout/block` | A paragraph in a box: `text_block`, `draw_text_block`, `text_size` |
| `text_layout/rich` | A paragraph in several styles, with words that can be clicked or dragged: `rich_text`, `draw_rich_text` |

Import the facade, or one module when you want a slice of it
(`import text_layout/fit: elide` in a list row that only truncates).

## The API

### One line

```petal ignore
import text_layout

draw_text_line(s, r, style)                    # left, centred vertically
draw_text_line(s, r, style, "center")          # "left" | "center" | "right"
draw_text_line(s, r, style, "right", "top")    # valign: "top" | "middle" | "bottom" | "baseline"
```

Returns the run's width, for a caller flowing something after it.

`text_place(s, r, style, align)` is the same placement without drawing —
`{x, y, w, baseline}`, with `y` ready for `draw_text`. Use it when the label is
one part of a composite run (an icon, a label, a chevron) and the caller lays
the row out itself.

`draw_text_baseline(s, x, baseline, style, align)` draws on a baseline you
already know: a chart axis, or a row of runs at different sizes that must sit on
one line.

### A paragraph

```petal ignore
import text_layout

let b = draw_text_block(body, r, style, {
  align: "left",      # "left" | "center" | "right"
  valign: "top",      # "top" | "middle" | "bottom"
  wrap: true,         # false keeps one line whatever its width
  lines: 0,           # a maximum line count; 0 for no limit
  elide: true,        # mark a cut with "…"; "tail"/"both" pick which end survives
  lead: 1.0,          # ×the face's own line spacing, or px when 4 or more
})
```

Both it and `text_block` (which measures and places without drawing) return

```petal ignore
{lines: [{text, x, y, baseline, w}], w, h, overflow}
```

so a caller can size a panel to its text, decide whether it overflowed, or hand
one layout to a hit-test and to the paint. Each line's `y` is ready for
`draw_text`.

`text_size(s, style, max_w)` is the measurement alone — `{w, h}` — for a
tooltip or a table row that has to size itself before it has anywhere to go.

The block's `h` is ink to ink: the first line's cap height down to the last
line's descenders, not `count × line_step`. Counting a whole line box per line
adds a leading above the first line that nothing is drawn in, and a box fitted
to *that* looks bottom-heavy.

### Text in several styles

A bold or coloured word, inline code in a chip, a link or a number to drag, in
a sentence that wraps as one text.

```petal ignore
import text_layout

let said = rich_text([
  "At ",
  {text: "12 knots", id: "speed", keep: true, pad: 3, color: :3358c4, weight: 700},
  ", the crossing takes 7.5 hours.",
], r, style)
for run in said.runs do
  if run.id == "speed" then draw_rect_rounded(run.rect, 4, :e9eefc) end
draw_rich_text(said)          # or draw_rich_text(said, dx, dy), moved
```

A piece is a string, or a record with `text` and any of the style fields (laid
over `style`), `id` (any value, handed back on each run), `keep` (never break
inside the piece) and `pad` (px free on each side of each of its runs). The one
option is `lead`. The answer is

```petal ignore
{runs: [{text, x, y, w, baseline, line, rect, style, id}], lines: [{baseline, w}], w, h, overflow}
```

Layout and drawing are separate, so chips and tints can go under the text, a
row can take its height from `len(said.lines)`, and `interact(run.rect, …)`
makes a run clickable. Lines break at spaces and newlines only, never where two
pieces meet, so the comma above stays with the number. `petal
package doc text_layout/rich` starts with a whole program, a number to drag.

### Fitting

```petal ignore
import text_layout

wrap_text(s, style, max_w)               # -> [line]; honours newlines, breaks long words
elide(s, style, max_w)                   # -> "a long lab…"
elide(s, style, max_w, "tail")           # -> "…/src/place.ptl"
elide(s, style, max_w, "both")           # -> "commit 9f…identifier"
clamp_lines(s, style, max_w, 2)          # wrap, stop at 2, elide the second
```

### Carets

```petal ignore
import text_layout

caret_index(s, style, dx)   # the character index a click dx px in falls on
caret_x(s, style, i)        # the x offset of the caret before character i
caret_rect(s, r, style, i)  # a 1px bar spanning the line's real ink
```

`caret_index` returns a **character** index, which is what `slice`, `s[i]` and
`len` use.

## What is native, and why

Five natives in [`core-stdlib/ui/native/src/text.rs`](../../core-stdlib/ui/native/src/text.rs) do the work
this library composes:

| Native | What it answers |
|---|---|
| `text_width(s, style)` | how wide |
| `text_metrics(style)` | where the ink sits relative to `y`, in px |
| `text_wrap(s, style, w)` | the lines it breaks into |
| `text_ellipsize(s, style, w, end)` | it, cut, with "…" |
| `text_index_at(s, style, dx)` | the character a click lands on |

Each is one walk of the host's advance table, so wrapping a paragraph costs
about what drawing a label costs. `ui`'s `ellipsize` and `ellipsize_tail`
delegate to `text_ellipsize`.

## Versioning

`text_layout.VERSION` counts additions to the export surface. Levels are
additive: every existing export keeps its signature, so a script written against
an older one keeps working.

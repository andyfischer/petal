# bloom

Petal's widget library, written entirely in Petal: buttons, menus, controls,
text fields and inspector fields, tabs, splitters, tables, overlays, an
animation core, and a vector icon set — not one line of Rust. bloom owns the
widgets: `ui`'s own drawn widgets are deprecated in its favour.

```petal
import bloom
import ui

if bloom.button(rect(20, 20, 120, 32), "Save", {variant: "primary", icon: "check"}) then
  bloom.toast("Saved", "success")

let picked = bloom.dropdown(rect(160, 20, 140, 32), "Actions",
                            ["Rename", {sep: true}, {label: "Delete", danger: true}])
```

```petal
bloom.overlays()   # last line of the frame: paints menus and tooltips on top
```

That is the whole event model: a component draws itself and returns its value.
Everything animates — the hover fade, the press squash, the ripple from the
point you clicked, the menu's staggered entrance, the switch knob's spring —
and none of it is state the caller holds.

The showcase and usage reference is
[`examples/ui/bloom-gallery`](../../examples/ui/bloom-gallery/); the API
reference is the `@doc` on each export: `petal package doc bloom` (or
`petal package doc --brief bloom`) prints it. [docs/components.md](docs/components.md)
is the API reference generated from those `@doc`s (`npm run reference`).

## How it sits on `ui`

[`petal-ui`](../../core-stdlib/ui/) is the **host layer**: a Rust crate that gives an
embedder the input and draw natives, plus the `ui` package of primitives and
interaction logic over them — layout, list and scroll state, the editing
logic behind a text field, the keyboard focus, drag and drop. bloom is the
**widget layer** on top of that, in pure Petal:

| | bloom |
|---|---|
| Label placement | cap-height centred, through [text-layout](../text-layout/) |
| Lives in | `.ptl` files, bundled by the `bloom` feature |
| Cross-frame state | per-callsite `state` inside the component |
| Click | on **release inside**, so sliding off cancels |
| Overlays | the overlay **captures** input; callers need no guard |
| Focus | `ui`'s runtime focus, with a Tab ring announced in draw order |
| Animation | every component, from one motion core |

bloom draws through `ui`'s primitives and inherits its theme, so a bloom
panel looks native in its host on the first frame. `ui`'s own widgets
(`ui.button`, `ui.text_field`, …) are deprecated: each call warns
`[ui-widget-moved]` naming its bloom replacement
([the table](../ui/docs/widgets.md#where-each-widget-went)).

## Requirements

A host that provides the `ui` interface — one that embeds `petal-ui` (Garden
panels, `petal-desktop-sdl`, `petal-web-canvas`, the `petal-ui-run` driver, or
your own embedder calling `petal_ui::register_all`). bloom's manifest says so
(`[requires] ui = ">=0.1"`), so loading a bloom script anywhere else is a
load error naming the interface, and `petal lint` reports the requirement.
bloom asks for no natives of its own, no fonts, and no files at runtime. It
imports one other library, [`text-layout`](../text-layout/), which it places
every label with.

## Installing it in a project

There is nothing to install where bloom is bundled: the `petal` CLI, and
every host that builds the `petal` crate with its `bloom` (or `libraries`)
feature — petal-sdl, petal-ui-run, petal-c-bridge, Garden and
petal-web-canvas do. petal-web-html and garden-web leave it out; a page that
wants it there registers it with `register_package` (the form `petal package bundle`
emits).

```bash
petal lint myapp/app.ptl                  # requires host interfaces: ui >=0.1 (bloom), ui >=0.1 (text_layout)
petal-ui-run myapp/app.ptl --frames 60
```

To use a different copy — a patched one, or a newer one than your host
carries — copy this directory (manifest included) into the project and name
it in the project's `petal.toml`, or drop it at `vendor/bloom`:

```toml
[dependencies]
bloom = { path = "third_party/bloom" }
```

A host can also register its own copy, which wins over the bundled one:

```rust
env.add_package("third_party/bloom")?;            // from disk
env.register_package("bloom", MODULES)?;          // from include_str!
```

See [Modules and packages](../../docs/standard-docs/modules/index.md) for the lookup order.

## The modules

| Module | Contents |
|--------|----------|
| `bloom` (`src/bloom.ptl`) | The facade. Named like the package, so a bare `import bloom` finds it; re-exports everything below with `pub import ./…` |
| `bloom/motion` | The animation core: `ease_to`, `ease_flag`, `spring`, `enter`, `impulse`, `stagger`, `shake`, easings, rect interpolation |
| `bloom/theme` | Tokens derived from the host palette, plus the shared painting: `surface`, `stroke`, `wash`, `focus_ring`, `text_in`, `text_block_in`, `text_cut`, `ts` |
| `bloom/icon` | 22 vector glyphs, drawn as strokes in a unit box |
| `bloom/interact` | `probe` (hover/press/click + their animated twins), input capture, focus ring, drag, hotkeys |
| `bloom/button` | `button`, `icon_button`, `segmented`, `chip`, `link`, `spinner` |
| `bloom/controls` | `switch`, `checkbox`, `radio_group`, `slider`, `stepper`, `progress` |
| `bloom/fields` | `text_field`, `password_field`, `text_area` and their draw halves, `commit_field`, `number_field`, `color_field`, `swatches` |
| `bloom/menu` | `menu`, `dropdown`, `select`, `menu_bar`, `context_menu` |
| `bloom/overlay` | `tooltip`, `toast`, `dialog`, `popover`, `banner`, `skeleton` |
| `bloom/display` | `badge`, `pill`, `card`, `empty_state`, `hint_bar`, `section_label`, `scrollbar`, `load_view`, `spinner_glyph` |
| `bloom/panes` | `tabs`, `cycle`, `splitter`, `table`, `table_columns` |

Import the facade, or a single module when you want a slice of it
(`import bloom/motion: spring` in a game's HUD).

## Tests

The library's tests drive it through a real host — a Garden panel:

```bash
cd garden && cargo test -p garden-script --test bloom
```

They cover click semantics, the focus ring, menu capture, dialog dismissal,
toast expiry, text editing at the caret, spring settling, and a smoke frame
that draws every component
([`fixtures/bloom_smoke.ptl`](../../garden/garden-script/tests/fixtures/bloom_smoke.ptl)).

Headlessly, without Garden:

```bash
cd core-sdk/petal-ui-headless && cargo run --bin petal-ui-run -- \
    ../../examples/ui/bloom-gallery/app.ptl --frames 120 --scenario monkey:7
```

## Versioning

`bloom.VERSION` counts additions to the export surface. Levels are additive:
every existing export keeps its signature, so a script written against an
older one keeps working.

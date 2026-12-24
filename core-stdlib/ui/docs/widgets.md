# Interaction, theme and layout

The parts of `import ui` that are not drawing: the theme, RectCut layout,
motion, and the interaction logic (focus, lists, scrolling, text editing, load
state, drag and drop). Bloom draws the widgets: see
[its components](../../bloom/docs/components.md). `ui`'s own drawn widgets
(`ui/widgets`) are deprecated, and each call warns `[ui-widget-moved]` naming
its [replacement](#where-each-widget-went).

- For one line on every export, see [reference.md](reference.md).
- For draw primitives, text measuring and offscreen layers, see
  [drawing.md](drawing.md).
- Layers, hit testing, named targets, flow layout and `ui_measure` are in
  [reference.md](reference.md#layers-and-hit-testing).

Everything is **immediate mode**: the script re-runs top to bottom every
frame. Retained state lives in `state` (keyed per call path, so two callsites
never share internal state).

## Theme

`ui_theme()` is the live palette, which bloom derives its own from. Resolution order:

1. an explicit **`theme_set({...})`** — merges the given keys over the current
   resolved theme (leave a key out and it keeps its value); wins until
   `theme_reset()`;
2. the **host palette**, when the embedder published one via
   `petal_ui::input::bind_host_palette` (Garden binds its full palette, so
   widgets paint in Garden's colors with no script-side setup);
3. the **built-in dark default** below.

`theme_from_palette(p)` projects a host-vocabulary palette record
(`window_bg`, `text_mut`, `sel`, `green`, …) onto these keys explicitly, for
apps that want to do the adoption themselves.

Semantic tokens (colors):

| token | role |
|---|---|
| `bg` | window / canvas floor |
| `panel`, `surface` | raised panel / card face (twins) |
| `overlay` | floating layer: tooltips, key caps, badges |
| `text`, `muted`, `dim` | primary / secondary / tertiary text |
| `accent` | interactive highlight |
| `success`, `warn`, `danger` | status hues |
| `outline`, `border` | hairlines (twins) |
| `border_strong` | emphasized border |
| `hover`, `selection` | interaction fills |

Scales (numbers, merged and overridden the same way):
`space_sm/space/space_lg` (4/8/16), `radius_sm/radius/radius_lg` (3/6/10),
`font_sm/font_md/font_lg/font_xl` (12/14/18/24).

Typography and elevation:

| token | role |
|---|---|
| `font` | the face interface text is set in — **`"ui"`**, the host's proportional interface face |
| `elevation_1/2/3` | the shadow scale, as `{blur, spread, dy, a}` records: resting / floating / lifted |

`font` is deliberately *not* the host's default face, which is proportional in
Garden but monospace on some hosts. A panel that wants monospace chrome (a diff viewer, a data
grid) opts back in with one line, and every helper that reads the theme follows:

```
theme_set({font: "mono"})
```

Text a panel draws itself with the bare `draw_text(s, pos, size, color)` form
is unaffected: that still means the host's own face.

A style record and a theme record are interchangeable — `theme_set` carries
extra keys through, so an app can hang its own names on the theme.

## Layout — RectCut

No constraint solver; rects all the way down. `rect(x, y, w, h)` constructs a
`Rect` (the built-in class: `.center_x()`, `.inset(n)`, `.right()`, …).

- `cut_left(r, px)` / `cut_right` / `cut_top` / `cut_bottom` → `{cut, rest}` —
  slice a strip off one edge, keep the remainder.
- `split_h(r, frac, gap)` / `split_v` → `{a, b}` — two parts around a gap.
- `pad(r, n)` / `pad(r, x, y)` / `pad(r, l, t, r, b)` — inset.
- `hstack(r, n, gap)` / `vstack(r, n, gap)` → list of n equal cells.
- `row(r, widths, gap)` / `col(r, heights, gap)` → list of cells where an
  **int entry is fixed pixels and a float entry is a flex weight** over the
  leftover (weights are normalized against each other):
  `row(bar, [90, 0.6, 0.4, 120], 8)`.

## Motion

Deterministic under the headless harness (time/dt are fixed there).

- `approach(cur, target, rate)` — exponential smoothing, snaps within 0.001.
  Rate is 1/seconds; ~16 lands in roughly 120 ms.
- `ease_out(t)` / `ease_in_out(t)` — cubic easings, `t` clamped to [0, 1].

## Interaction

### List
`list_state()` → `{selected, scroll}`;
`list_update(lst, item_count, visible_rows, r, active)` handles
j/k/arrows/home/end/page keys (gated on `active`), click-select, hover-scoped
wheel; `list_row_rect(r, visible_rows, i, scroll)` for painting rows;
`ensure_visible(scroll, selected, visible_rows)` and the pixel/variable-height
counterpart `ensure_visible_px(scroll, row_off, row_h, view_h)`.

### Scroll region
`scroll_update(offset, total, visible, r, active)` → new offset (wheel is
hover-scoped; page keys gated on `active`). `scroll_keys(offset, total,
visible)` adds a reader's keys for the region with the keyboard: j/k or
down/up a line, space a page, home/end.

### Focus registry
The runtime holds the focus: `has_focus(id)`, `focus_owner()`,
`focus_request(id)` (`nil` clears), `focus_next/prev(ids)`,
`focus_update(ids)` (Tab / Shift+Tab over the ring).

### Text field (caret, selection, clipboard, undo)
`text_field_update(id, r, buf, style)` is a one-line editor without the
pixels: draw the box and the text yourself, or use bloom's `text_field`, which
is built on it. It returns `{text, caret, submitted,
changed, anchor, sel_start, sel_end, scroll, overflow, blurred, cancelled}`.
`blurred` is true on the frame after the field lost the keyboard (the cue to
apply an edit on blur) and `cancelled` when Escape was pressed in it; the
field keeps the focus on Escape, so a caller that reverts drops it. `buf` is a plain
string kept in the caller's `state`; the caret, the selection and the undo
history are internal state, per callsite. `caret`, `anchor`,
`sel_start` and `sel_end` are **character** offsets (what `char_slice` takes),
so non-ASCII text needs no care; `sel_start == sel_end` means no selection.

| Input | Does |
|---|---|
| click / shift+click / drag | focus and place the caret / extend the selection / select |
| a press anywhere else | gives the focus up, unless a higher layer took the press |
| double click / triple click | select the word / everything |
| left, right, home, end | move the caret; with shift, extend the selection |
| alt or ctrl + left/right | by word; cmd + left/right goes to either end |
| backspace, delete | the selection, else one character (alt/ctrl+backspace: back to the word start; cmd+backspace: to the start) |
| cmd+A | select all |
| cmd+C / cmd+X / cmd+V | copy, cut, paste through the host clipboard |
| cmd+Z, cmd+shift+Z or cmd+Y | undo, redo |
| return | sets `submitted` |

Cmd and Ctrl are interchangeable for the shortcuts. Typing replaces the
selection; a run of typing is one undo step, a word at a time. A paste loses
its line breaks. When `buf` is not what the field last returned (the app
cleared or replaced it), the history is dropped. Text wider than the box
scrolls to keep the caret in view with `scroll: true`.

Under Garden, which keeps Cmd/Ctrl chords for itself, a focused field still
gets these; no `claim_key` is needed.

`style` holds `{size, font, inset, text_style, pointer, scroll, mask}`:

- the type keys must match what is drawn (`text_style` is a whole style
  record, for an app with its own type ramp);
- `pointer: false` keeps the mouse out for a frame (the field is under a
  modal);
- `scroll: true` turns on the horizontal scroll, which the caller then honours
  by drawing the text `res.scroll` px to the left;
- `mask: "•"` hides the text, and the caller then draws `res.shown` (bloom's
  `password_field` does both).

```petal
let res = text_field_update("name", r, buf, {text_style: MY_STYLE, inset: 0})
buf = res.text
for q in text_range_rects(buf, MY_STYLE, res.sel_start, res.sel_end) do
  draw_rect(r.x + q.x, r.y + q.y, q.w, q.h, MY_HIGHLIGHT)
draw_text(buf, {x: r.x, y: r.y}, MY_STYLE)
```

### Text area (multi-line)
`text_area_update(id, r, buf, style)` is `text_field_update` for text with line
breaks, with the same selection, clipboard, undo and focus rules (the editing keys are
one shared implementation). It returns `{text, caret, changed, anchor,
sel_start, sel_end, scroll, overflow, rows, line_h, content_h}` — no
`submitted`, since Return is a line break.

| Input | Does |
|---|---|
| return | inserts a line break |
| up / down | a row up or down, keeping the column across short rows |
| cmd + up / down | to the start / end of the text |
| home / end, cmd + left / right | to the start / end of the row |
| wheel over the box | scrolls text taller than the box (by rows) |

The text wraps to the box with `text_wrap_rows`; `res.rows` is that wrap and
`res.scroll` how many pixels it is shifted up. A caret that moves, or a text
that changes, is scrolled into view; on a quiet frame the wheel is free to
scroll away from it. A paste keeps its line breaks. Style keys are the
field's plus `line_gap` (pixels added to the face's line height, default 2)
and `select_all` (select the whole text on this frame, for text the next
keystroke should replace).
`text_area_height(text, w, min_lines,
max_lines, style)` sizes a box that grows with its text (3 to 12 rows by
default).

### Clipboard
`clipboard_get()` → the clipboard's text (`""` when it has none);
`clipboard_set(text)` replaces it. A write lands when the frame ends, so it
reads back from the next frame. Line breaks arrive as `\n`. With a host
clipboard attached, the text is refreshed on frames where `v` or `insert`
went down, which is when a paste happens; a host with none keeps the text in
memory, so copies still carry between fields. `text_field_update` calls both; an app
needs them only for its own copy and paste commands. Host side:
`petal_ui::clipboard` (`set_clipboard_provider`, and `flush_clipboard` after
the run for a host that does not use `FrameCore`).

### Text ranges
For a wrapped editable area, a search highlight or a selection. Offsets are
character offsets throughout.

- `text_wrap_rows(s, style, max_width)` → `[{text, start, end}]`: `text_wrap`
  with each row's range in `s` (`char_slice(s, start, end) == text`). The
  space a soft break lands on and the newline of a hard one fall between one
  row's `end` and the next row's `start`.
- `text_row_of(rows, at)` → the index of the row a caret at offset `at` is on.
- `text_range_rects(s, style, a, b)` → `[{x, y, w, h}]`, one per row that
  characters `[a, b)` touch, relative to the text's top-left. `s` is a string
  (one row per hard newline) or the rows from `text_wrap_rows`. Rows are the
  face's `line_height` apart; a fifth argument sets the row step for text
  drawn at another one.

```petal
let rows = text_wrap_rows(body, style, 320.0)
for q in text_range_rects(rows, style, hit_start, hit_end, 21) do
  draw_rect(x + q.x, y + q.y, q.w, q.h, MARK)
for i in range(0, len(rows)) do
  draw_text(rows[i].text, {x: x, y: y + i * 21}, style)
```

### Colour text
`color_to_hex(c)`, `color_from_hex(text)` and `same_color(a, b)` convert and
compare colours for a field that edits one.

### Pixel-budget wrap
`wrap_px(s, avail_px, size)` → list of lines measured with `text_width`
(`size` a px number or a style record). Explicit `\n` splits first; a word
wider than the budget hard-breaks.

### Async load state
One record for the loading / ready / failed lifecycle of a value:
```
state ls = load_state()
ls = load_poll(ls, key, query("diff", sha))   // a pending answer or a plain value
if load_ready(ls) then …draw ls.value… end
```
`load_loading(ls)`, `load_ready(ls)` and `load_failed(ls)` ask. To drive it by
hand, use `load_begin(ls, key)`, `load_ok(ls, v)` and `load_fail(ls, msg)`. `load_poll` restarts when `key` changes (the stale
`ls.value` stays readable while the new load is in flight) and tests
pending answers with `query`'s `is_ready`/`is_error`/`error_of`. Bloom's
`load_view(r, ls)` paints the spinner and the error.

### Drag and drop
`drag_state` / `drag_update` / `drag_cancel` / `dragging` track a press that
became a drag, and `insertion_index(rects, y)` / `insertion_index_x(rects, x)`
say where a drop lands. For anything that snaps, reorders or re-parents, use
[`ui/drag`](drag.md) instead.

## Where each widget went

`ui` ends at primitives plus interaction, and every drawn widget comes from
bloom. Bloom's API is not a copy of the old one: buttons click on release,
state is kept per callsite, and overlays capture input.

| `ui` (deprecated) | bloom |
|---|---|
| `button(r, label[, style])` | `button(r, label[, opts])`; `opts.fill` / `opts.ink` for a caller's own colours |
| `checkbox`, `radio_group`, `slider`, `segmented`, `tooltip`, `spinner` | same names |
| `toggle(r, on)` | `switch(r, on)` |
| `progress_bar(r, frac)` | `progress(r, frac)` |
| `spinner_glyph()` | `spinner_glyph()` |
| `dropdown(r, options, current)` | `select(r, options, index)` |
| `stepper(r, options, current)` (cycles options) | `cycle(r, options, index)`; bloom's own `stepper` is numeric |
| `text_field(id, r, buf)`, `draw_text_field` | `text_field(r, buf, {id})`, `draw_text_field`, built on `ui.text_field_update` (selection, clipboard, undo) |
| `text_area(id, r, buf)`, `draw_text_area` | `text_area(r, buf, {id})`, `draw_text_area`, on `ui.text_area_update` |
| `commit_field`, `number_field`, `color_field`, `swatches` | same names, `id` in `opts` |
| `context_menu(m, items)` + `menu_state`, `menu_show`, `menu_close`, `menu_open_on_right_click`, `menu_item`, `menu_sep`, `menu_rect`, `menu_metrics` | `context_menu(area, items)` / `menu(id, anchor, items)` + `menu_open_at` / `menu_close`; items are strings or `{label, disabled, sep, …}` records |
| `popover(id, anchor, items)` | `menu(id, anchor, items)` + `menu_open(id)` |
| `tab_bar(r, labels, active)` | `tabs(r, labels, index)` |
| `modal`, `modal_state`, `modal_open`, `modal_close`, `modal_blocking`, `modal_rect`, `modal_update`, `draw_modal`, `draw_modal_backdrop` | `dialog(id, w, h, title)` + `dialog_open` / `dialog_close` / `dialog_is_open` |
| `badge`, `pill`, `card`, `empty_state`, `hint`, `hint_bar`, `section_label` | same names |
| `splitter_state`, `splitter` | `splitter(r, frac[, opts])` → `{frac, a, b}` |
| `table_state`, `table_col_rects`, `table` | `table(r, cols, rows[, opts])` (per-callsite state) |
| `draw_scrollbar` | `scrollbar(r, count, rows, scroll)` |
| `draw_load` | `load_view(r, ls)` |

What stays in `ui` is in `ui/interaction` (re-exported by `ui`): focus
(`has_focus`, `focus_owner`, `focus_request`, `shortcut`,
`focus_next`, `focus_prev`, `focus_update`), lists and scrolling
(`list_state`, `list_row_rect`, `list_update`, `ensure_visible`,
`ensure_visible_px`, `scroll_update`, `scroll_keys`), text editing without
pixels (`text_field_update`, `text_area_update`, `text_area_height`), the
popover runtime (`popover_open`, `popover_close`, `popover_shown`,
`popover_owner`), drag and drop (`drag_state`, `drag_update`, `drag_cancel`,
`dragging`, `insertion_index`, `insertion_index_x`), the load state
(`load_state`, `load_loading`, `load_ready`, `load_failed`, `load_begin`,
`load_ok`, `load_fail`, `load_poll`) and colour text (`color_to_hex`,
`color_from_hex`, `same_color`).

bloom's focus is built on `ui`'s focus runtime (`focusable`, `focused`,
`focus_set`, `focus_clear` and `focus_id` read and write `has_focus` /
`focus_request` / `focus_owner`), so a panel that mixes
`ui.text_field_update` and bloom controls has one keyboard owner. bloom is an
opt-in cargo feature: a host whose scripts use widgets must build with it.

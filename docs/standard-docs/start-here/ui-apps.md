# A UI app, without a window

A graphical Petal script imports `ui` (the drawing and input interface) and
usually `bloom` (the widgets). The whole script runs once per frame, and
`state` keeps values from one frame to the next. `petal package doc ui` prints an
overview with a contents list of its modules, `petal package doc ui/<module>` prints
one module in full, `petal package doc ui --brief` lists every name, and
`petal package doc ui --all` prints everything.

```petal ignore
# counter.ptl
import ui
import bloom: button

state count = 0

clear(:202430)
draw_text("Count: {count}", 20, 20, 24, :ffffff)
if button(rect(20, 60, 100, 32), "Add") then count += 1

test "starts at zero" do
  expect_eq(count, 0)
```

A plain `petal run` refuses a script that imports `ui`. The `petal` command
has a headless ui host instead, which runs the script for a number of frames
and prints what the first frame drew, its `state` and what it printed, then
what each later frame changed:

```console
$ petal run --host ui-headless --frames 3 counter.ptl
frame 0
  text "Count: 0" at 20,20 size 24 width 115
  text "Add" at 57,69 size 14 width 25
  state count=0
frames 1-2: same as frame 0
```

Feed it input with a scenario file. `click_target` clicks the middle of a
named target: a bloom `button` by its label, or an `interact(r, id)` by its
id. `--targets` lists each frame's targets. A frame that got input says so, and
one that differs is printed as `-` and `+` lines, or whole when that is shorter:

```console
$ cat s.json
{"frames": 4, "events": [{"at": 1, "click_target": "Add"}]}
$ petal run --host ui-headless --scenario s.json counter.ptl
frame 0
  text "Count: 0" at 20,20 size 24 width 115
  text "Add" at 57,69 size 14 width 25
  state count=0
frame 1: input click_target "Add"
  (nothing changed)
frame 2
  - state count=0
  + state count=1
frame 3
  - text "Count: 0" at 20,20 size 24 width 115
  + text "Count: 1" at 20,20 size 24 width 115
```

`--show 2,last` prints those frames whole and nothing else (`--show 40-44` a
range), and `--json` prints every draw command of every frame as one JSON line
per frame. `focus "search"` in a frame says who has the keyboard, and `state`
covers all of the app's files: `state store.cart=[]` is `cart` in `store.ptl`.
`cursor "pointer"` says that `set_cursor("pointer")` made the mouse cursor a
hand: call it on every frame that wants it (`petal help set_cursor`).

Events can also click a point (`{"at": 5, "click": [60, 75]}`), type text
(`{"at": 8, "text": "milk"}`) or press a key (`{"at": 9, "key": "return"}`).
An unknown field in a scenario is an error. To try a few lines without a
file, pass them with `-e` (the `import ui` is still needed):

```console
$ petal run --host ui-headless --frames 1 -e 'import ui
draw_text("hi", 10, 10, 16, :ffffff)'
frame 0
  text "hi" at 10,10 size 16 width 19
```

Keyboard input comes two ways: `key_pressed`, `key_down` and `key_released`
for keys (`"return"`, `"tab"`, `"backspace"`, `"up"`, `"a"`), and
`text_input()` for the characters typed this frame (Return, Tab, Backspace and
the arrows type none). `keys_typed()` gives both, in order. A text field
appends `text_input()` and handles Backspace and Return with `key_pressed`. In
a scenario, `{"key": "a"}` presses A and types `"a"`; `{"text": "milk"}` types
without key presses. `petal package doc ui` has the details under "The keyboard".

The file's `test` blocks run with `petal test --host ui-headless counter.ptl`,
which registers the ui natives but gives no input; test the app's logic that
way, and its clicks with a scenario.

## Shortcuts

Use `shortcut("cmd+z")` for a key held with Cmd or Ctrl, called every frame:

```petal ignore
if shortcut("cmd+z") then undo() end
if shortcut("cmd+shift+z") then redo() end
```

A window keeps Cmd and Ctrl chords for itself unless the app asks for one by
name, so `mod_cmd() && key_pressed("z")` may never be true in a window, though
it works in a headless scenario. `cmd` means Cmd or Ctrl.

## Placing text

`draw_text`'s `y` is the top of the line, which is a little above the letters.
To centre a label in a box, measure it in the style it is drawn in:

```petal ignore
fn label_in(r, s, ts)
  let m = text_metrics(ts)
  draw_text_center(s, r.center_x(), r.center_y() - m.baseline + m.cap_height / 2, ts)

label_in(rect(20, 60, 100, 32), "Save", {size: 14, weight: 600, color: :ffffff})
```

In a Garden window, text that names no `font` is set in the proportional
interface face; other hosts may use a monospaced one. Name `font: "ui"` to be
sure of the first and `font: "mono"` for code and columns of digits.

`draw_shadow` takes the numbers of a CSS `box-shadow`, and `draw_elevation`
picks them for you.

See `petal help run` for every option, and [Testing](../testing.md).

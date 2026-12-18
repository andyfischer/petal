# A UI app, without a window

A graphical Petal script imports `ui` (the drawing and input interface) and
usually `bloom` (the widgets). The whole script runs once per frame, and
`state` keeps values from one frame to the next. `petal doc ui` is the
reference, and `petal doc ui --brief` lists every name in it.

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
and prints what each frame drew, its `state` and what it printed:

```console
$ petal run --host ui-headless --frames 3 counter.ptl
frame 0
  text "Count: 0" at 20,20 size 24
  text "Add" at 57,69 size 14
  state count=0
frames 1-2: same as frame 0
```

Feed it input with a scenario file. `click_target` clicks the middle of a
named target: a bloom `button` by its label, or an `interact(r, id)` by its
id. `--targets` lists each frame's targets, and `--json` prints every draw
command of every frame as one JSON line per frame:

```console
$ cat s.json
{"frames": 4, "events": [{"at": 1, "click_target": "Add"}]}
$ petal run --host ui-headless --scenario s.json counter.ptl
...
frame 3
  text "Count: 1" at 20,20 size 24
  text "Add" at 57,69 size 14
  state count=1
```

Events can also click a point (`{"at": 5, "click": [60, 75]}`), type text
(`{"at": 8, "text": "milk"}`) or press a key (`{"at": 9, "key": "return"}`).

The file's `test` blocks run with `petal test --host ui-headless counter.ptl`,
which registers the ui natives but gives no input; test the app's logic that
way, and its clicks with a scenario.

See `petal help run` for every option, and [Testing](../testing.md).

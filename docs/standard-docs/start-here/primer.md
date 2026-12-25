# Petal in one page

This project is written in Petal, and this page is enough for most changes.
`petal help <word>` looks up anything else; `petal lint .` checks the files, and its
errors name the right spelling.

```petal no-check
import ./rules: price              # price from rules.ptl, where it is `pub fn price`
let TABLE = const([{id: "a", n: 1}])     # a top-level table
var cache = {}                     # a cell that functions write; private to the file
state var score = 0                # the same, and it lasts from run to run (frame to frame)

@doc("What it does.")
pub fn total(rows: list, rate = 1.0) -> num
  let sum = 0
  for row in rows do               # blocks are indented; `end` only closes a one-liner
    if row.n == 0 then continue end
    sum += row.n                   # `=` reaches out of loops and ifs, not out of a function
  sum * rate                       # the last expression is the result; `return x` leaves early

fn bump(by: int)
  set score += by                  # write a var or state var with `set`
  print("score {get score}")       # read it inside a function with `get`

let kind = match row.kind
  when "a" -> 1
  when _ -> 0
let doubled = for x in [1, 2] do x * 2 end        # a `for` as a value collects
let big = filter(TABLE, fn(r) -> r.n > 3)         # an arrow body is one expression
```

- `&&`, `||`, `!`, `else if`, `nil`, `#` comments. `"a" ++ "b"` and `[1] ++ xs` join; `"{x}"`
  puts a value in a string. No try/catch, and no list spread or destructuring in `let`.
- `7 / 2` is 3. Write `7.0 / 2` for 3.5.
- **Values are immutable.** `r.x = 1`, `r.list[i].n += 1` and `{...r, x: 1}` make a changed copy
  and bind it to the same name. A function that changes its argument must return it. An old
  copy that you kept never changes.
- An index past the end is an error that `??` does not catch: `first(xs) ?? 0`, or check
  `len(xs)`.
- A missing field is an error: `r?.x ?? 0` or `has_field(r, "x")`. For keys that are data,
  use `Map()`: `m[k]` is nil when it is missing.
- Builtins: `len append drop_last first last take drop slice range(a, b) contains index_of
  find(xs, f) filter map reduce(xs, init, f) any all count sum minimum maximum min(a, b)
  max(a, b) clamp sort sort_by(xs, f, "desc") group_by reverse enumerate zip flat join(xs, ", ")
  split trim upper repeat keys values remove(r, k) abs floor round(x, 2) fixed(x, 2) commas
  pad_start str int float parse_int type`.

Running and looking:

- `petal run main.ptl`; `--runs N` runs it N times and keeps `state` in between.
  `--state-storage f.json` keeps the state in a file from one command to the next.
- `petal why "Total 95" main.ptl` shows how a printed line or a name came about.
- `petal solve main.ptl --want "moon.x = 616" --allow ORBIT` finds the numbers to change.
- `speculate_value(f, ...args)` calls `f` as if: its result is kept, and every `state` and `var` it
  changed is put back. `petal help undo` is about going back for real.
- `test "name" do` with `expect_eq(a, b)`, run by `petal test .`

An app with `import ui` runs from the top once a frame and draws what is there now:
`draw_rect`, `draw_text("hi", x, y, size, :ffffff)`, `mouse_x()`, `key_pressed("return")`, and from
`import bloom: button`, `if button(rect(x, y, w, h), "Add") then ...`. Without a window:

    petal run --host ui-headless --frames 3 main.ptl
    petal run --host ui-headless --scenario s.json --show last main.ptl

with `{"frames": 6, "events": [{"at": 1, "click_target": "Add"}, {"at": 3, "click": [60, 75]},
{"at": 4, "text": "milk"}, {"at": 5, "key": "return"}]}` in `s.json`. `--targets` lists what can be clicked,
and `--layout` the text that overlaps or runs out of its button.

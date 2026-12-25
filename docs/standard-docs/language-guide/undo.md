# Undo, rewind and snapshots: going back to an earlier state

Values are immutable, so keeping one is a snapshot of it. There is nothing to
copy or serialize: an old value that you hold never changes, whatever happens to
the variable it came from, and a hundred versions of a large document share the
parts that are the same.

| You want | Use |
|---|---|
| to undo an edit | keep the old value in a list (below) |
| to go back to an earlier moment of a game | the same, with everything that has to go back in one record |
| to ask what would happen, and change nothing | [`speculate_value(f, ...args)`](speculate.md): it calls `f` and puts every `state` and `var` back |
| to stop a program and go on another day | `petal run --state-storage game.json main.ptl`, or `--save` and `--from` ([Debugging](../debugging.md)) |

## Undo

Keep what an edit replaces, and put it back:

```petal
state var doc = {title: "Untitled", lines: []}
state var past = []        # the versions before this one, oldest first

fn edit(next: record)
  set past = append(get past, get doc)
  if len(get past) > 100 then set past = drop(get past, 1) end
  set doc = next

fn undo() -> bool
  if is_empty(get past) then return false end
  set doc = last(get past)
  set past = drop_last(get past)
  true

edit({...get doc, title: "Plan"})
edit({...get doc, lines: ["one"]})
undo()
print(get doc)             # {title: "Plan", lines: []}
```

For redo, `undo` appends the version it leaves to a second list, and `edit`
empties that list.

## Rewind

What goes back together belongs in one record. With the whole game in one
`state var`, a snapshot is a read and a restore is a `set`:

```petal
state var game = {hour: 0, tank: 700, crew: ["Ada", "Bo"]}
state var hours = []       # the game at the end of each of the last 48 hours

fn play_hour()
  set game.hour += 1
  set game.tank -= 5
  set hours = append(get hours, get game)
  if len(get hours) > 48 then set hours = drop(get hours, 1) end

fn rewind(n: int) -> bool
  let kept = len(get hours) - n
  if kept < 1 then return false end
  set hours = take(get hours, kept)
  set game = last(get hours)
  true

for _ in range(10) do play_hour() end
rewind(4)
print(get game)            # {hour: 6, tank: 670, crew: ["Ada", "Bo"]}
```

What should *not* go back stays outside the record: the camera, the open menu,
the settings, and the history itself.

When the state is already spread over several modules, give each one a pair of
functions, and one module that calls them all:

```petal
state var tank = 700
state var leak = 0

pub fn water_saved() -> record
  {tank: get tank, leak: get leak}

pub fn water_restore(s: record)
  set tank = s.tank
  set leak = s.leak

let before = water_saved()
set tank -= 100
water_restore(before)
print(get tank)            # 700
```

A `state var` that is added later has to be added to both functions. `petal help
speculate` and `--state-storage` need no such list: they cover every `state` there is.

Random numbers from `random()` do not go back with your state. A game that must
play the same after a rewind keeps its own seed in the record.

## See also

- [`speculate`](speculate.md): a hypothetical call.
- [Inline state](inline-state.md): the `state` keyword.
- [Records](records.md): changed copies with `{...r, x: 1}`.

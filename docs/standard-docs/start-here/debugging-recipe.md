# A debugging recipe

When a program does the wrong thing:

1. **`petal lint --strict f.ptl`** — clear the errors and warnings first. An
   arity error or a type warning is frequently the actual bug, reported before
   you ran anything.
2. **`petal why "<the wrong output>" f.ptl`** — quote the line that was printed
   wrong, or name the variable. It walks back to where the value came from, with
   the real numbers at every step. `petal why error f.ptl` does the same for a
   run that failed.
3. **`petal run --vars f.ptl`** — look at the last value of every variable. It
   survives a crash, so this works on failing runs too.
4. **`petal affects <name> f.ptl`** — before you edit, list the lines the change
   can reach.
5. **`petal run --seed N`** if randomness is involved, so every step looks at the
   same run. `petal why` takes `--seed` and `--runs` too.
6. **`petal run --runs N --save s.json f.ptl`** when the bug is late in a long
   run; `petal run --from s.json f.ptl` then starts there, with edited code too.

Errors themselves are already unusually specific — most of the ones you'll hit
tell you the fix in the message. A sample:

| You wrote | Petal says |
|---|---|
| `[1 2]` | ``Expected ',' between list elements`` |
| `set a = 2` on a `let` | ``` `a` is not a `var`; write `a = ...` (plain `=` reassigns it; `set` is only for a `var` that a nested function shares) ``` |
| `n = n + 1` inside a fn, `n` outside | ``` `n` is bound outside this function; this assignment creates a local shadow ``` |
| bare `n` inside a fn, `n` is a `var` | ``` write `get n` to read the cell's current value ``` |
| `el.title` where there is no `title` | ``No field 'title' on record``, plus the source of `el` |
| `f(1)` where every `f` takes 2 | ``` `f` expects 2 arguments, got 1 ``` — from `lint`, before you run |
| a line starting with `-` under the line it should continue | ``` a line that starts with `-` is a new statement (a negation), not a continuation of the line above ``` — from `lint` |
| `n + 1` on a line of its own | ``the value of this expression is discarded, so the line has no effect`` — from `lint` |
| `state split = 0`, then `split(text, ",")` | ``` `split` here is the `state split` declared on line 1, which shadows the builtin `split` ``` — from `lint` |
| `red` where `enum Color` declares `red` | ``` undefined variable `red` — did you mean Color.red? ``` — from `lint` |
| `Color.rde` | ``enum `Color` has no variant `rde` — did you mean Color.red?`` — a compile error |
| a `match` over `Kind` variants with no arm for `Kind.lane` | ``this match does not cover every variant of `Kind`: no arm for `Kind.lane` `` — a compile error |
| a `match` where no arm matches the value | ``No matching pattern for value: "tin"`` — at run time; add `when _ ->` if that is expected |
| `when Shape.rect(w)` for `rect(w, h)` | ``the pattern `Shape.rect(…)` has 1 field, but Shape.rect has 2 payload fields (w, h), so its pattern is `Shape.rect(_, _)` `` — a compile error; write `Shape.rect(w, _)` |

---

Next: [Where to go next](next-steps.md)

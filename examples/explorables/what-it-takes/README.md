# What It Takes

An explanation of saving in four sentences. Every number in the first one can
be dragged, the answer too: say how much you want, and see what it takes. The
idea is Bret Victor's
[Explorable Explanations](https://worrydream.com/ExplorableExplanations/).

![The monthly amount being dragged, with the savings from before the drag](final.png)

## Run it

```bash
tools/run-example.ts what-it-takes        # from the repo root
petal test examples/explorables/what-it-takes/model.ptl
```

Laid out for a 1280×800 pane, which is what the 1292×872 viewport in
`layout.ptl` leaves. Nothing is saved between runs.

## Controls

| Input | Effect |
|---|---|
| Drag the monthly amount | 2 px for $1 |
| Drag the years | 8 px for a year |
| Drag the rate | 4 px for 0.1% |
| Drag the answer | $1,000 a pixel; one of the other three gives way |
| `amount`, `years`, `rate` | Which one gives way |
| Point at the chart | Sets the year of the last sentence |
| `Reset` | Puts everything back |

While a number is dragged, the savings from before the drag stay in the chart
as a grey line.

## What it demonstrates

- **Running a model backwards.** `solve_for` finds the amount, the years or the
  rate that gives the answer asked for: the amount by dividing, the other two
  with `autodiff.solve`, which tries `balance` itself, so nobody has to invert
  the formula. It stops at the end of a range, and the answer then says what
  that gives.
- **Exact values, rounded text.** The number that gives way is kept exactly and
  only written rounded, so the sentences still add up.
- **Dragging inside running text.** `text_layout.rich_text` places the
  paragraphs; the runs with an `id` go to `interact`, and `pad` leaves room for
  the chip. A drag keeps the values it began with, so it goes on while the text
  reflows around it.
- **A drag as a pure function.** `dragged(base, id, dx, give)` turns a distance
  in pixels into new values, and is tested without a window.

| File | |
|---|---|
| `app.ptl` | State, input, the text, the page |
| `model.ptl` | The arithmetic, drags, and how numbers are written, with tests |
| `chart.ptl` | The savings over the years |
| `style.ptl` | Colours and type |

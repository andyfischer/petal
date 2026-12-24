# The Ferry Question

A short essay about paying for a town's ferry with a yearly levy, whose numbers
the reader can change. The controls are words inside the sentences; the rest of
the text and the chart follow at once. The idea is Bret Victor's
[Explorable Explanations](https://worrydream.com/ExplorableExplanations/).

![The share of households being dragged, with the line from before the drag](final.png)

## Run it

```bash
tools/run-example.ts ferry-question        # from the repo root
petal test examples/explorables/ferry-question/model.ptl
```

Laid out for a 1280×800 pane, which is what the 1292×872 viewport in
`layout.ptl` leaves. Nothing is saved between runs.

## Controls

| Input | Effect |
|---|---|
| Drag `$18` or `80%` sideways | 4 px a step, counted from where the drag began. The pointer may leave the text. |
| Click `free for everyone` | Changes the plan to `half price`, and back. |
| Click the break-even levy | Sets the levy to it. |
| Press or drag in the chart | Sets the levy to the nearest dollar. |
| Point at the levy in the text | Marks it in the chart. |
| `Narrow`, `Wide`, `Reset` | The width of the column; the starting numbers. |

While the share is dragged, the line from before the drag stays in grey to
compare with.

## What it demonstrates

- **Controls inside running text.** `text_layout.rich_text` wraps a paragraph
  of mixed pieces and answers where each run went. The runs with an `id` go to
  `interact`; the chips and underlines are drawn under the text. `keep: true`
  holds a phrase on one line, and punctuation stays with the word before it.
- **Text that is a function of the numbers.** `paragraphs` builds the whole
  essay from the levy, the share and the plan. Nothing is updated in place, so
  the text cannot disagree with the chart.
- **A drag that survives reflow.** The drag remembers where it began and the
  value then, not the run it began on, which may move to another line.
- **A model with tests.** `model.ptl` has no drawing in it, and its `test`
  blocks cover the edges: no break-even levy, a surplus, half price.

| File | |
|---|---|
| `app.ptl` | State, the text, input, the page |
| `model.ptl` | The ferry's arithmetic, with tests |
| `chart.ptl` | The balance against the levy |
| `theme.ptl` | Colours and type |

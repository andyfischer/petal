# Keep to the Lane

A toy car follows a road by one rule: when it is off the road, it turns back
toward it. The reader climbs from one moment, to one whole drive, to every
drive the rule could make. The subject and the climb come from Bret Victor's
[Up and Down the Ladder of Abstraction](https://worrydream.com/LadderOfAbstraction/),
a companion to his
[Explorable Explanations](https://worrydream.com/ExplorableExplanations/).

![The car on its way at a bend of 40 degrees](final.png)

## Run it

```bash
tools/run-example.ts keep-to-the-lane        # from the repo root
petal test examples/explorables/keep-to-the-lane/model.ptl
```

Laid out for a 1280×800 pane, which is what the 1292×872 viewport in
`layout.ptl` leaves. Nothing is saved between runs.

The panel sleeps after ten seconds without input, but not while the car drives.

## Controls

| Input | Effect |
|---|---|
| `Turning rate`, `Bend`, `Time` | Press or drag anywhere on a track. |
| `Play` / `Pause` | 60 steps a second; starts over from the end. |
| Press or drag along the drive | Sets the time to the nearest step. |
| `All rates` | Draws the drives of ten turning rates behind the current one. |
| Press or drag in the plot | Sets the turning rate. |
| Point at a cell of the map | Reads its rate, bend and steps. |
| Press a cell | Drives it. |

## What it demonstrates

- **One simulation, three views.** `simulate` returns a whole drive. The road
  shows it at one step, the plot runs it for 50 turning rates at the current
  bend, and the map for 500 pairs of rate and bend.
- **`memo` for derived data.** The current drive is keyed by its rate and bend,
  the plot's results by the bend alone, and the map's 500 drives are run once,
  as they depend on nothing the reader can change. None of them is `state`, and
  nothing has to be invalidated by hand while the bend is dragged.
- **`interact` for controls that draw themselves.** `app.ptl` registers the
  rects and reads the pointer; `view.ptl` only draws. The switch lies on top of
  the road, so a press on it is not a press on the drive.
- **A clock that can be tested.** Playing sums `dt()`, so a harness that ticks
  exact frames gets exact steps.

| File | |
|---|---|
| `app.ptl` | State, input, and the order things are drawn in |
| `model.ptl` | The rule and the road, with tests |
| `view.ptl` | Where everything is, and how it is drawn |

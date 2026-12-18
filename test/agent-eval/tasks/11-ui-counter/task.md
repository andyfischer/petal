Write `app.ptl`, a small interactive Petal UI app for the petal-ui host (Petal's
`ui` package; see what the `petal` command can tell you about it).

The app shows:

- the text `Count: <count>` (count starts at 0),
- the text `Step: <step>` (step starts at 1),
- three clickable buttons labelled exactly `Add`, `Reset` and `Step`.

Clicking `Add` adds the step to the count. `Reset` sets the count back to 0
(the step is unchanged). `Step` cycles the step 1 → 2 → 3 → 1. All three
buttons must be visible at the same time, and the labels must be drawn as
text on the buttons. Values must survive from one frame to the next.

The app will be graded by running it in a headless petal-ui host and clicking
the buttons. Check your work as well as the tools available to you allow.

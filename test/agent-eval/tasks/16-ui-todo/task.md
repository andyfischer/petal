Write `app.ptl`, a keyboard-driven to-do list app for the petal-ui host
(Petal's `ui` package; see what the `petal` command can tell you about it).

Behaviour:

- Typed text goes into a draft. Backspace deletes the draft's last character.
- Return adds the draft, with surrounding spaces trimmed, as a new item that
  is not done, clears the draft, and selects the new item. A draft that is
  empty after trimming adds nothing (and the draft is cleared).
- Up and Down move the selection between items (they stop at the first and
  last item).
- Tab toggles the selected item between done and not done.
- Escape deletes the selected item. The selection then stays at the same
  position, or moves to the new last item if it was the last one.
- Values must survive from one frame to the next.

Each frame the app draws these, each as its own separate piece of text:

- the draft line: `> ` followed by the draft (just `> ` when empty);
- one line per item, in the order added: `[ ] <name>` or `[x] <name>` when
  done, followed by ` <` when it is the selected item (for example
  `[x] call mum <`);
- a summary line: `items: <count>, done: <done count>`.

Position the text however you like. The app will be graded by running it in a
headless petal-ui host, feeding it typed text and key presses, and reading
the text it draws. Check your work as well as the tools available to you
allow.

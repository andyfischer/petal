# Roadmap

What is planned for Petal, and the problems we know about. Nothing here has a date.

## Planned

- **Hosts that sleep.** A program that isn't animating should cost nothing. The
  desktop runner already sleeps between frames; Garden and the web canvas are next.
- **Finer incremental rendering.** Skipping unchanged function calls works today.
  Loop bodies, keyed lists and hit testing are next.
- **Native packages.** One way to ship a package with a Rust half
  ([proposal](proposals/native-packages.md)).
- **Stricter nil checking**, if a prototype shows it helps more than it nags
  ([proposal](proposals/strict-nil-checking.md)).
- **Text layout:** a flow of blocks, and alignment and line limits for text in mixed
  styles.
- **Web canvas:** retained layers, blend modes and high-density displays.
- **A smaller web build.**
- **Programs as values.** Let a script read, slice and edit a program, itself
  included.

## Known problems

- A `memo` initializer that reads something besides its key gives every caller the
  first caller's answer, and nothing warns about it. Put everything it reads in the
  key.
- `int()` of NaN gives `0` instead of an error.
- Colour channels outside 0 to 255 wrap around instead of clamping.
- A plain `import bloom` replaces some names from `ui`, such as `clicked` and
  `theme`, without a warning.
- `list + list` on an untyped parameter passes `petal lint` and fails when it runs.
  Use `++`.
- A host that makes many short calls into a program can grow its heap, because
  garbage is only collected while longer runs are going.
- Saved state doesn't include the position of the random stream, so a restored
  program can draw different random numbers.

## Going away

`petal lint` warns about these, and `petal migrate` rewrites the syntax:

- the `const X = e` declaration, replaced by `let X = const(e)`;
- the widgets in `ui` that moved to `bloom`.

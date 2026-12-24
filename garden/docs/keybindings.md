# Editing & keybindings

Garden's editor is a **modal vim layer** over a rope-buffered text model, plus
global Mac-style shortcuts that work in every mode.

## Vim modal editing

Buffers open in **Normal** mode; the mode shows in the status bar.

| Group | Keys | Action |
|-------|------|--------|
| Normal → Insert | `i` `a` `I` `A` `o` `O` | insert at cursor / after / first non-blank / line end / open line below / above |
| Insert → Normal | `Escape` | back to Normal |
| Motions | `h` `j` `k` `l`, `gj` `gk`, `w` `b` `e`, `0` `$`, `f` `F` `t` `T` `;` `,`, `gg` `G`, `%`, `{` `}`, arrows | move (prefix with a count, e.g. `3w`); `gj`/`gk` move down / up one *display* line under soft wrap (a wrapped visual row, keeping a sticky display column; identical to `j`/`k` when `wrap` is off); `f<c>`/`F<c>` jump to the next / previous `<c>` on the line, `t`/`T` stop one short, `;`/`,` repeat / repeat reversed; `%` jumps to the matching bracket; `{`/`}` jump to the blank line before / after the paragraph |
| Text objects | `iw` `aw`, `i(`/`a(` (+ `[ ]` `{ }` `< >`, aliases `b`≡`(` `B`≡`{`, either delimiter char works), `i"`/`a"` `i'` `` i` `` | after an operator (`diw`, `ca{`, `ya"`) or in Visual mode (`viw`, `vi(` reshapes the selection): `iw`/`aw` = the word/space/punct run under the cursor (`aw` adds the trailing — or leading — whitespace); `i(` = inside the nearest enclosing pair (multi-line), `a(` includes the delimiters; quotes are single-line (cursor inside the span, else the next pair on the line). No enclosing pair / no quote cancels the operator with no edit. (No count support; `a"` grabs only the quotes.) |
| Scroll | `Ctrl+D` `Ctrl+U` `Ctrl+F` `Ctrl+B`, `Ctrl+E` `Ctrl+Y`, `zt` `zz` `zb` | `Ctrl+D`/`Ctrl+U` move the cursor down / up half a viewport and `Ctrl+F`/`Ctrl+B` a whole one, clamped to the buffer ends and extending the selection in Visual mode; `Ctrl+E`/`Ctrl+Y` roll the *view* down / up one line (count-aware, `3<C-e>`) without moving the cursor, except along the edge it would otherwise scroll past; `zt`/`zz`/`zb` reposition the viewport so the cursor's line sits at the top / center / bottom (cursor stays put). All of them work inside a focused **panel region** too — the `garden diff` / `garden pr` review panes. |
| Edits | `x` `dd` `dw` `D` `cc` `C` `r<c>` `J` | delete char / line / word / to-EOL, change line / to-EOL, replace char, join lines (`3J`, and Visual-mode `J`) |
| Yank/paste | `yy` `yw` `p` `P` | yank line / word, paste after / before — yanks/deletes also copy to the system clipboard, and `p`/`P` paste from it when it changed |
| Undo/redo | `u` / `Ctrl+R` | undo / redo, count-aware (`3u`) — one insert session is one undo step (Cmd+Z / Shift+Cmd+Z also work, in every mode) |
| Visual | `v` / `V` (charwise / linewise), then motions | select; `o` swaps the selection ends, `v`/`V` toggle the mode |
| Visual ops | `d` `x` `y` `c`, `>` `<`, `~` `u` `U` | delete / yank / change, indent / dedent, toggle-case / lower / upper (one undo step each) |
| Search | `/pat` `?pat` `n` `N` `*` `#` | search forward / backward (plain text, smartcase, wraps), repeat / repeat reversed, word under cursor forward / backward (`*`/`#` whole-word) — matches highlighted; `:noh` clears them. Works inside a focused **panel region** too (the `garden diff` / `garden pr` unified stream and after column): the prompt is the same one, and the pattern searches that region's buffer |
| Command line | `:e <file>` `:E` `:Git` `:Diff [--stat] [base]` `:Review [base]` `:PR [n]` `:w` `:q` `:wq` `:wa` `:wqa` `:noh` `:windownew` | open file / directory browser (alias `:Explore`; `-` does the same) / git history browser / the `garden-diff` review (`:Review`, `:Review2`, `:ReviewSplit` are aliases of `:Diff`; `:PR [n]` scopes it to a GitHub PR; see the [README](../README.md#git-diff-and-pr-views)) / write / close (quits from the last pane, vim-style; `:x` = `:wq`) / write+close / write all / write all+quit / clear search highlights / open a second window |
| Substitute | `:s/pat/rep/[flags]` `:%s/...` `:1,5s/...` | replace on the current line / whole buffer / a line range (`N,M`, `.` = cursor, `$` = last); plain text; flags `g` (all on a line), `i` (ignore case, `I` forces exact); empty pattern reuses the last search; one undo step |
| Report | `:report <text>` | file a bug / feature report with the last 5 minutes of session events attached (stored in `~/.garden/state`) |
| Drag-to-edit | `:DragNext` `:DragPrev` `:DragPick N` `:DragForget` `:DragAllow [sel…]` `:DragDeny [sel…]` `:DragEngine [auto\|v1\|v2]` | write the next / previous / Nth alternative of the last solved Cmd-drag on a Petal-IDE canvas (a pick is sticky: later drags prefer the same numbers) / forget that preference / restrict later drags to these numbers / rule numbers out (a selector is a name, `line:N`, `fn:NAME` or `config` (alias `knob`: every setting's / `tunable` number); no argument clears) / pick the engine ([petal-ide-mode.md](petal-ide-mode.md#dragging-a-shape-to-edit-its-code)) |
| Drag mode | `:DragMode [on\|off]` `:DragHint [free\|tunable\|rigid\|line]` | Petal IDE's drag mode: plain drags on the canvas edit the code (no argument toggles; also Cmd+Shift+D and the toolbar's Drag) / mark the number under the cursor (no argument cycles free → tunable → rigid), or cycle the cursor's line ([petal-ide-mode.md](petal-ide-mode.md#drag-mode)) |
| Drag debug | `:DragDebug [on\|off]` | `ui/drag`'s debug overlay (drop zones, target table, spec) in every panel; no argument toggles; also Cmd+Shift+G ([petal-ide-mode.md](petal-ide-mode.md#the-drag-debugger)) |
| Inspect | `:State` | toggle the Petal-IDE live-state inspector overlay on panel panes (every value the last frame bound, by name, + frame count) |
| History | `Ctrl+[` `Ctrl+]` / `:back` `:forward` | step back / forward through the focused panel's browser-style history — its in-script `navigate(...)` steps first, then to the previously visited `.ptl` screen; a no-op at the ends (`:fwd` = `:forward`). *(In a plain TUI terminal `Ctrl+[` is indistinguishable from Escape, so use `:back` there; the keys work in the windowed frontend and kitty-protocol terminals.)* |

Counts combine with motions and operators (`2dd`, `d3w`, `3x`). Mouse selection
still works, and typing in Insert mode replaces a selection as one undo step.

**Auto-indent** (vim's `autoindent`): Enter in Insert mode and `o`/`O` carry the
current line's leading whitespace onto the new line, cursor after the indent;
Enter inside the indent carries only the part left of the cursor. Outside
Petal that is all: plain copy-indent, and pasting never re-indents.

**Petal buffers** (`.ptl`), where indentation delimits blocks
([Indentation and blocks](../../docs/standard-docs/syntax/indentation.md)):

- Enter and `o` after a block opener (a line ending in `then`, `do`, `else` or
  `->`, or a `fn` / `class` / `enum` / `match` header) indent the new line one
  step (two spaces) further.
- A line holding only `else` or `when`, typed at the body's column, is pulled
  back to its `if` / the previous arm by the space or Enter after the keyword
  (so `else if` works, and `elsewhere` is never moved). A keyword already
  placed by hand, or an `else` continuing a one-line `if` above it, stays.
- Cmd+V where the line so far is only indentation, and linewise `p` / `P`,
  move the pasted lines as a block to the cursor's block column (one step in
  when pasting under an opener); the lines keep their offsets from each other.
  String content and tab-indented text are left as they are; a paste into the
  middle of a line is verbatim.

**Comments:** `gcc` (count-aware, `3gcc`) and Visual-mode `gc` toggle line
comments with the language's marker: `#` in Petal, `//` in Rust, and so on.

## Global keybindings (every mode)

| Key | Action |
|-----|--------|
| Cmd+S | save focused pane |
| Cmd+Shift+S | save all panes (dirty panes with a file path) |
| Cmd+Z / Shift+Cmd+Z | undo / redo |
| Cmd+A / Ctrl+A | select all |
| Cmd+C / Ctrl+C | copy the selection to the system clipboard |
| Cmd+X / Ctrl+X | cut the selection to the system clipboard (one undo step) |
| Cmd+V / Ctrl+V | paste the clipboard, replacing any selection (one undo step) |
| Cmd+W | close the window (each Garden window is its own process, so this exits — like Cmd+Q) |
| Cmd+Q / Ctrl+Q | quit |
| Cmd+Shift+D / Ctrl+Shift+D | Petal IDE: drag mode on / off ([petal-ide-mode.md](petal-ide-mode.md#drag-mode)); only while a canvas is paired with an editor |
| Cmd+Shift+G / Ctrl+Shift+G | `ui/drag`'s drag debugger on / off in every panel ([petal-ide-mode.md](petal-ide-mode.md#the-drag-debugger)); only while a panel is open |
| Cmd+P / Ctrl+P | fuzzy file finder (type to filter; ↑/↓ or Ctrl+P/Ctrl+N to move; Enter opens in the focused pane; Esc cancels) |
| Ctrl+W then `h` `j` `k` `l` | move focus to the pane left / down / up / right (the direction key may hold Ctrl) |
| Ctrl+W then `w` | cycle focus to the next pane |
| Ctrl+W then `o` | expand the focused pane to fill the window ("only") |
| Ctrl+W then `s` / `v` | split the focused pane — stacked (`s`) or side by side (`v`) |
| Ctrl+W then `c` / `q` | close the focused pane (`c` refuses the last one; `q` quits from it, like `:q`) |
| click / click-drag | focus pane + place cursor / select text |
| double-click / triple-click | select word (or whitespace/punctuation run) / whole line incl. newline — dragging extends word-/line-wise |
| shift+click | extend selection |
| scroll wheel | scroll the hovered pane (vertical and horizontal) |

The Ctrl clipboard/quit/select-all shortcuts are global Mac-style bindings: they
work in every vim mode and override vim's own Ctrl meanings for those keys (so
there is no Ctrl+V block-select or Ctrl+A increment). Ctrl+R (redo) and other
Ctrl chords still reach the vim layer.

## macOS menu bar (windowed frontend)

Every menu item routes through the same code path as its keyboard shortcut or
ex command, so the two never drift. Beyond mirrors of the bindings above, the
menus add these accelerators (macOS windowed only):

| Menu item | Keys | Action |
|-----------|------|--------|
| File ▸ New / New Window | Cmd+N / Shift+Cmd+N | empty the focused pane / open a second window (`:windownew`) |
| File ▸ Open… | Cmd+O | pick a file to open in the focused pane |
| File ▸ Open Folder… | Shift+Cmd+O | pick a folder → directory browser (like `:E` on it) |
| Edit ▸ Find… | Cmd+F | open the `/` search prompt |
| Edit ▸ Find Next / Previous | Cmd+G / Shift+Cmd+G | repeat the last search (vim's `n` / `N`, any mode) |
| Go ▸ Go to File… | Cmd+P | fuzzy file finder |
| Go ▸ Back / Forward | Cmd+[ / Cmd+] | focused panel's history (like `Ctrl+[` / `Ctrl+]`) |
| Go ▸ Browse File's Directory | — | `:E` |
| Git ▸ Show Log / Diff Working Tree / Diff Stat / Review Changes | — | `:Git` / `:Diff` / `:Diff --stat` / `:Review` |
| View ▸ Toggle Soft Wrap / Line Numbers / State Inspector | — | `:set wrap`·`:set nowrap` / line-number gutter (per pane, persisted) / `:State` |
| Window ▸ Split Pane Down / Right | — / Cmd+\ | `Ctrl+W s` / `Ctrl+W v` |
| Window ▸ Next Pane, Close Pane, Close Other Panes | — | `Ctrl+W w` / `Ctrl+W c` / `Ctrl+W o` |

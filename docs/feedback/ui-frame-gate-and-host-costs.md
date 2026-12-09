# Feedback: the frame gate, memo scopes and host calls in a game HUD

From: Legends, M5-T12 (HUD in Petal, `runtime/hud`), 2026-12-08.

A game HUD in Petal: player and target frames, cast bar, action bar, combat log, floating numbers,
nameplates and chat, about 70 draw commands, run by a native host every frame it must be. The goal
is that it costs nothing when nothing changes. These are what got in the way. Each has a
workaround in Legends; none was patched in Petal.

## 1. The frame gate re-runs the whole script on every pointer move

Any mouse movement wakes the gate and the script runs, even when no hover answer would change
(only memo scopes look at that). A HUD with the mouse moving over the 3D world then runs every
frame. Workaround: the script declares the regions where the pointer matters (the action bar, the
open chat line), and the host only passes pointer moves inside them.

Wish: the gate wakes on a pointer move only when a hover or hit query the last run made would now
answer differently.

## 2. Memo scopes cost more than they save in a small script

With memo scopes on, recording and checking them made each run about twice as slow (about 1.9 ms
against 0.9 ms on the dev Mac, loaded machine). The frames drawn were identical. Legends keeps
them off.

## 3. Reading a state by name scans the program

`vm.state(name)` searches the program's state names on every call; it was about a third of a run's
time when the host read one state per frame. Wish: resolve a state name to a handle once.

## 4. `Host::state_value_json` returns "1" for a bool

Expected `true`.

## 5. No draw command for motion the host animates

Bars that fill, cooldown sweeps, nameplates following actors and floating numbers move every frame
without anything in the script changing. Legends draws them with host-defined draw commands laid
out by the host. petal-ui has no such command, and engine/ui's converted commands dropped their
data, so the host reads the raw draw output.

## 6. bloom components keep running while they animate

Any animated bloom component keeps the gate awake. The HUD avoids them in its hot paths.

# `vm.save_state` does not carry the random stream's position

From Legends (2026-12-09), found while building world saves for M7-T5 (legends `runtime/world_save`, evidence in docs/plan/evidence/M7/tasks.md under M7-T5).

Legends saves a running world by calling the VM's `save_state` and restores it into a fresh VM. The restore is exact today only because the camp and duel scripts draw no random numbers after start-up; combat's own rolls are kept by Legends.

The VM's random stream position is not in the saved state. A script that rolls a random number mid-fight would draw a different sequence after a restore than the never-saved world, which breaks Legends' determinism (save, kill, resume must step identically).

**Wanted:** include the random generator's state (seed and position) in `save_state`, and restore it with the rest.

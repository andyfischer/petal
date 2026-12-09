# Sealed packages and client builds: what Petal must add (P9's compiler side)

From Legends (2026-12-09), M7-T8 "sealed packs" and M7-T9 "canary check". Evidence in Legends
`docs/plan/evidence/M7/tasks.md`. Builds on the authority design signed at Legends CP5a
(Legends `docs/plan/proposals/petal-authority.md`, home `docs/proposals/authority.md` here),
which gives the marks (`server fn`, `server private state`) and leaves stripping and sealed packs
to P9: "A sealed pack's code is all server-side, so its functions are effectively `server fn`;
P9 decides how that is spelled."

## The need

Legends keeps unsolved puzzles out of anything a player downloads (its decisions D7, D9). Puzzle
code and data live in sealed packages (Legends `content-sealed/`). Only servers load them. The
client runs the same scripts as the server (decision T2), with server-only parts removed.

Today Petal has no idea which side a program is built for, so Legends works around it:

- `tools/check-deps.ts` rule 9 reads client Petal files as text. It refuses an `import` of a
  package whose `petal.toml` is under `content-sealed/`, a `petal.toml` dependency path into it,
  string ids a sealed package declares, and a sealed package's canary string.
- `tools/canary-check.ts` scans the built client (native binary, WASM, asset packs) for each
  sealed package's canary and each sealed file's bytes.

The text check cannot follow a `pub import` chain or a name reached through a shared package. It
cannot strip `server fn` bodies or `server private` state from a script that both sides load. Only
the compiler can.

## What to add

1. **A side for each package.** In `petal.toml`, `[package] side = "server" | "shared" | "client"`,
   default `"shared"`. `side = "server"` is a sealed package: every `fn` in it is a `server fn`,
   every `state` is `server private state`, and it has no `view fn` or `predicted fn` (an error if
   it declares one). A boolean `sealed = true` would do too. The point is that the manifest says it
   once, not each declaration.

2. **A compile error for a client-side reference to a server-only package.** In a `"client"` or
   `"shared"` package, any of these is an error naming the file, line and package:
   - `import X` where X is a `side = "server"` package;
   - a `petal.toml` dependency on one;
   - a name that reaches one through `pub import` in another package (the check must be
     transitive, so a shared package cannot launder a sealed name).

   Suggested text:
   `error: content/world/training/main.ptl:3: "spawn_rules" is a server-only package (content-sealed/inherited-traits/spawns/petal.toml); client and shared code cannot import it`.
   A server package may import shared and server packages freely.

3. **Building for a side.** Add `petal check --side client|server <path>` on the CLI, and on the
   host `Env` a side set before packages load (e.g. `env.set_side(Side::Client)`). With side
   client:
   - Loading a `side = "server"` package is an error, naming its `petal.toml`. It is never
     compiled, so no constant, name or source line of it exists in the client VM.
   - In shared packages, `server fn` bodies and `server private state` initializers are removed
     before codegen. This is the strip described in the authority proposal ("A client build
     leaves out `server private` state and every `server fn` body"). A stripped `server fn` keeps a
     stub: its id and arity, so that a call from view code still compiles into a command.
   - Constants (strings, tables) used only by stripped code are not in the client program's
     constant pools. Legends' canary check finds any string that survives, and a string reachable
     only from a `server fn` must not survive.
   - Error messages, debug info and source maps in a client program do not quote stripped source
     or name server-only files.
   With side server, `view fn` bodies are removed (the proposal's other half). That is not a
   secrecy need, but it should be symmetrical.

4. **A report of what was stripped.** `petal check --side client --list-stripped` (or a host call)
   lists the packages refused and the functions and state removed, one per line. Legends would
   assert on this in tests, beside its byte-level canary scan.

5. **Commands into sealed code.** The CP5a decision on commands (item 7) adds an annotation to a
   `server fn` that view code may call (the owner suggested `@server`). A server-only package
   should not be able to carry that annotation: if it could, the command's name would have to be in
   the client. Make it an error there. Client input reaches sealed logic through an open
   `server fn` that forwards it.

## How Legends will check it

When this lands, Legends will:

- replace rule 9's import scan with `petal check --side client` over its client Petal roots;
- mark `content-sealed/*/**/petal.toml` with `side = "server"`;
- keep `tools/canary-check.ts` as the final byte-level guard.

Its acceptance cases:

- `import spawn_rules` in an open package fails, naming the file and the sealed manifest.
- A `pub import` chain from an open package to a sealed one also fails.
- A shared script with a `server fn` that holds a unique string, loaded with side client, has
  no trace of that string in the VM's constants. Legends can test this through a native call that
  dumps the constant pool, or through the stripped list in item 4.

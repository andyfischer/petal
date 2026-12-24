# Where to go next

| If you want… | Read |
|---|---|
| The full rules for anything above | [Language Guide](../language-guide/index.md) |
| A compact map of the surface syntax | [Syntax Overview](../syntax/overview.md) |
| Every builtin, with signatures | [Builtins](../builtins/index.md) |
| Every command and flag | `petal help`, then `petal help <command>` |
| `state` in full: call paths, keys, lifetime | [Inline state](../language-guide/inline-state.md) |
| How the debugging tools fit together | [Debugging](../debugging.md) |
| Tests | [Testing](../testing.md) |
| Multi-file programs | [Modules and packages](../modules/index.md) |
| Dependencies, `petal.toml`, the package commands | [Packages](../modules/manifest.md#packages) |

The single most useful next step is to write a small program of your own and
keep `petal lint` running on it: most mistakes come back as a message that
names the Petal form. When one does not make sense, `petal help <word>` finds
the page or heading for the word in the message, and the
[debugging recipe](debugging-recipe.md) covers the rest.

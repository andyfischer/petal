# Modules and imports

A program can be split across files, and everything beyond the core builtins
arrives through an `import` at the top of the file:

```petal ignore
import ./level              # level.ptl beside this file: go(), level.go()
import ./level as lv        # the same, with the qualifier renamed
import ./level: go, reset   # only these names, and no qualifier
import noise                # a package: noise(x), noise.noise(x)
import ui                   # the petal-ui interface, for a UI script
```

A path that starts with `./` or `../` is a file relative to the importing one;
anything else starts with a package name. Declarations are private to their
file unless marked `pub`. In scope with no import are the `core` builtins
(`print`, `len`, `str`, `range`, the casts, collections, strings, records,
plain math, assertions) and `std`, the part of the standard library written in
Petal (`sum`, `first`, `mean`, …).

[Modules and packages](../modules/index.md) has the full rules (which name wins,
exports, `native fn` interfaces) and covers `petal.toml`, dependencies and
the package commands, and
[Which builtins need an import](../builtins/index.md#which-builtins-need-an-import)
lists the bundled packages' functions.

## See also

- [Modules and packages](../modules/index.md)

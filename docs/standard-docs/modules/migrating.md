# Migrating older code, and what is not supported

## Migrating with `petal migrate`

Code written before these rules does not load: it imports sibling files by
a bare name, writes `import m: *`, or uses names that used to be in scope
with no import (a host's natives and widgets, and the domain builtins that
now live in packages). `petal migrate` rewrites the import lines, and `petal
lint --fix` adds the missing ones, in this order:

```bash
petal migrate --check .     # print what would change
petal migrate .             # rewrite old import lines (the `old-imports` migration)
petal lint --fix .          # then add the imports a file is missing (the `missing-import` rule)
```

They know the bundled packages, the `[dependencies]` of the file's project,
and the packages under `-I` and `PETAL_PATH`; for a host whose interface
package is not a dependency yet, pass it with `-I`.
`petal help migrate` lists
every rewrite, and Missing imports (`petal help lint`) says which
packages the rule knows about and what is left for you to decide.

What they cannot do for you is decide an [ambiguity](importing.md#which-name-wins) the
new bare binding introduced: qualify the use, or pin the name with a
selective import.

## Not supported

- Dotted module names (`import lib.geom`). Nesting is spelled with `/`, and
  a file is reached with `./` or `../`. A quoted path is only for a name that
  is not an identifier ([Quoted paths](importing.md#quoted-paths)).
- Renaming a name in a selective import (`import m: v as w`).
- Absolute paths, and a bare name for a sibling file.
- A star import (`import m: *`). A plain `import m` binds every export.
- Imports anywhere but the top of a file, including conditional imports
  (an error).
- Reaching a module through a facade's qualifier
  (`bloom.menu.open()`); module names are not values, and a facade passes on
  names, not qualifiers.
- A package registry: there is no index and no `publish`. `path` and `git`
  [dependencies](manifest.md#dependencies) resolve; a version string in
  `[dependencies]` is the error "registries are not supported yet".
- Distributing a module as compiled IR. Programs always compile from
  source.
- A `subdir` for a git dependency: the package is the repository root.
- Overriding a transitive dependency's source from the project manifest. Two
  sources for one package name are an error.
- Bundling a project that renames a dependency, and bundling loose files
  outside the module directory.
- `--json` output for the package-manager commands other than `petal package list`.

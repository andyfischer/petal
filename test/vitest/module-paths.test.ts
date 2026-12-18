// Namespaced module paths: `import ./bloom/menu` (docs/standard-docs/modules/index.md).
//
// A module path is one or more identifier segments joined by '/'. The path is
// the module's identity — bloom/menu and petal/menu are two modules — while the
// name it binds locally is the last segment, or whatever `as` says.
// fixtures/module-paths/ holds two namespace directories that both ship a
// menu.ptl, which is the arrangement flat module names made impossible.

import { describe, it, expect } from "vitest";
import { resolve } from "path";
import { petalError, petalOk, runPetalFile } from "./helpers";

const FIXTURES = resolve(__dirname, "fixtures/module-paths");

/** Run `petal <args>` expecting failure; return stderr. */
const runFileError = (args: string[], cwd?: string) => petalError(args, { cwd });

describe("namespaced module paths", () => {
  it("binds the last segment, and two namespaces coexist", () => {
    // app.ptl: `import ./bloom/menu` + `import ./petal/menu as pmenu`.
    const out = runPetalFile(resolve(FIXTURES, "app.ptl"));
    expect(out).toBe("bloom open eased\npetal open");
  });

  it("a selective import on a nested path may wrap across lines", () => {
    const out = runPetalFile(resolve(FIXTURES, "selective.ptl"));
    expect(out).toBe("bloom open eased\nbloom close");
  });

  it("a nested module's own imports resolve beside it", () => {
    // bloom/menu.ptl says `import ./motion`, which is bloom/motion.ptl.
    const out = petalOk(["run", "-e", "import ./bloom/menu\nprint(menu.open())"], { cwd: FIXTURES });
    expect(out).toBe("bloom open eased");
  });

  it("`as` overrides the default local name", () => {
    const out = petalOk(["run", "-e", "import ./bloom/menu as m\nprint(m.close())"], { cwd: FIXTURES });
    expect(out).toBe("bloom close");
  });

  it("two paths ending in the same segment collide on the local name", () => {
    const err = runFileError([
      "run",
      "-e",
      "import ./bloom/menu\nimport ./petal/menu\nprint(1)"], FIXTURES);
    expect(err).toContain(
      "'menu' is already an alias for module './bloom/menu' and cannot also alias './petal/menu'"
    );
  });

  it("'..' in a path is a clean error, not a traversal", () => {
    const err = runFileError(["run", "-e", "import bloom/../petal/menu\nprint(1)"], FIXTURES);
    expect(err).toContain("a module path segment must be an identifier");
    expect(err).toContain("'.' and '..' are only allowed at the start of an import path");
  });

  it("a missing nested module names the path it looked for", () => {
    const err = runFileError(["run", "-e", "import ./bloom/nope"], FIXTURES);
    expect(err).toContain("cannot find module './bloom/nope'");
    expect(err).toContain("bloom/nope.ptl");
  });

  it("diagnostics name a nested module by its path", () => {
    const ir = petalOk(["show", "ir", "--json", resolve(FIXTURES, "app.ptl")]);
    const names = JSON.parse(ir).source_map.files.map((f: any) => f.name);
    // bloom/menu.ptl and petal/menu.ptl would be indistinguishable as bare
    // file names; each is named by its path from the entry file.
    expect(names).toContain("bloom/menu.ptl");
    expect(names).toContain("petal/menu.ptl");
  });

  it("a relative import from -e code is against the working directory", () => {
    const out = petalOk(["run", "-e", "import ./palette\nprint(palette.colors.bg)"], {
      cwd: resolve(__dirname, "fixtures/modules"),
    });
    expect(out).toBe("2");
  });
});

// Moving a program off the old import rules: `petal migrate` rewrites its
// import lines and `petal lint --fix` adds the ones it is missing
// (docs/standard-docs/modules/migrating.md#migrating-with-petal-migrate).
//
// Each test writes a program the old way — sibling files imported by bare
// name, `: *`, a package's flat internal import — into a scratch directory,
// since the command rewrites in place. (The old-style sources live here and
// not under fixtures/, so that a `petal migrate` over the repository has
// nothing of ours to "fix".)

import { describe, it, expect, beforeEach, afterEach } from "vitest";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, realpathSync, writeFileSync } from "fs";
import { tmpdir } from "os";
import { dirname, join } from "path";
import { petalCapture } from "./helpers";

const OLD: Record<string, string> = {
  "main.ptl": [
    "// An old-style program.",
    "import level                 // a sibling",
    "import level: goal",
    "import helpers/math as m",
    "import kit                   // a package: left alone",
    "import kit/menu: open",
    "",
    "print(level.name)",
    "print(goal)",
    "print(m.double(2))",
    "print(open())",
    "",
  ].join("\n"),
  "level.ptl": 'pub import parts: *\n\npub let name = "one"\npub let goal = 3\n',
  "parts.ptl": 'pub let wall = "#"\n',
  "helpers/math.ptl": "pub fn double(x)\n  x * 2\nend\n",
  "libs/kit/petal.toml": '[package]\nname = "kit"\n',
  "libs/kit/src/kit.ptl": "pub import kit/menu: *\n",
  "libs/kit/src/menu.ptl": "import label\n\npub fn open()\n  label.text()\nend\n",
  "libs/kit/src/label.ptl": 'pub fn text()\n  "open"\nend\n',
};

const MIGRATE = ["migrate", "--only", "old-imports"];

let dir: string;
beforeEach(() => {
  dir = realpathSync(mkdtempSync(join(tmpdir(), "petal-old-imports-")));
  for (const [rel, text] of Object.entries(OLD)) {
    mkdirSync(dirname(join(dir, rel)), { recursive: true });
    writeFileSync(join(dir, rel), text);
  }
});
afterEach(() => rmSync(dir, { recursive: true, force: true }));

const read = (rel: string) => readFileSync(join(dir, rel), "utf-8");

describe("old imports", () => {
  it("the old program does not load until it is migrated", () => {
    const r = petalCapture(["run", join(dir, "main.ptl"), "-I", join(dir, "libs")]);
    expect(r.code).not.toBe(0);
    expect(r.stderr).toContain("there is no package named 'level'");
    expect(r.stderr).toContain("petal migrate");
  });

  it("rewrites sibling imports, star imports, and leaves package paths alone", () => {
    const r = petalCapture([...MIGRATE, "-I", join(dir, "libs"), dir]);
    expect(r.code).toBe(0);
    expect(read("main.ptl")).toBe(
      [
        "// An old-style program.",
        "import ./level                 // a sibling",
        "import ./level: goal",
        "import ./helpers/math as m",
        "import kit                   // a package: left alone",
        "import kit/menu: open",
        "",
        "print(level.name)",
        "print(goal)",
        "print(m.double(2))",
        "print(open())",
        "",
      ].join("\n")
    );
    expect(read("level.ptl").split("\n")[0]).toBe("pub import ./parts");
    // Inside the package: the flat sibling import and the star.
    expect(read("libs/kit/src/menu.ptl").split("\n")[0]).toBe("import ./label");
    expect(read("libs/kit/src/kit.ptl").trim()).toBe("pub import kit/menu");
    // It says what it did.
    expect(r.stdout).toContain("`import level` -> `import ./level`");
    expect(r.stdout).toContain("`import parts: *` -> `import parts`");

    const run = petalCapture(["run", join(dir, "main.ptl"), "-I", join(dir, "libs")]);
    expect(run.code).toBe(0);
    expect(run.stdout.trim()).toBe("one\n3\n4\nopen");
  });

  it("is idempotent", () => {
    petalCapture([...MIGRATE, "-I", join(dir, "libs"), dir]);
    const once = ["main.ptl", "level.ptl", "libs/kit/src/menu.ptl"].map(read);
    const again = petalCapture([...MIGRATE, "-I", join(dir, "libs"), dir]);
    expect(again.code).toBe(0);
    expect(again.stdout).toBe("");
    expect(["main.ptl", "level.ptl", "libs/kit/src/menu.ptl"].map(read)).toEqual(once);
    expect(petalCapture([...MIGRATE, "--check", "-I", join(dir, "libs"), dir]).code).toBe(0);
  });

  it("collapses `./../` before anything reads the file, beside the other migrations", () => {
    writeFileSync(join(dir, "helpers/up.ptl"), "import ./../level\nexport let n = level.goal\n");
    const r = petalCapture(["migrate", join(dir, "helpers/up.ptl")]);
    expect(r.stderr).not.toContain("error");
    expect(r.code).toBe(0);
    expect(read("helpers/up.ptl")).toBe("import ../level\npub let n = level.goal\n");
    expect(r.stdout).toContain("old-imports: line 1: `import ./../level` -> `import ../level`");
  });

  it("--check prints what would change and writes nothing", () => {
    const before = read("main.ptl");
    const r = petalCapture([...MIGRATE, "--check", "-I", join(dir, "libs"), dir]);
    expect(r.code).toBe(1);
    const changed = r.stdout.split("\n").filter((l) => l.startsWith("--- ")).map((l) => l.slice(4));
    expect(changed.sort()).toEqual(
      ["level.ptl", "libs/kit/src/kit.ptl", "libs/kit/src/menu.ptl", "main.ptl"]
        .map((f) => join(dir, f))
        .sort()
    );
    expect(r.stderr).toContain("4 of 7 file(s) need migrating");
    expect(read("main.ptl")).toBe(before);
  });

  it("--diff prints the rewrite as a unified diff", () => {
    const r = petalCapture([...MIGRATE, "--diff", join(dir, "level.ptl")]);
    expect(r.code).toBe(1);
    expect(r.stdout).toContain("-pub import parts: *");
    expect(r.stdout).toContain("+pub import ./parts");
  });

  it("adds the import a bare name needs when one package exports it", () => {
    // `open` is exported by the package `kit` and nothing in the file
    // provides it. Until the package itself is migrated it cannot be read,
    // so nothing is added and the name is still an error.
    const early = petalCapture(
      ["lint", "--fix", "-I", join(dir, "libs"), "-e", "print(open())\n"],
      undefined,
      { cwd: dir }
    );
    expect(early.code).toBe(1);
    expect(early.stdout).toBe("");
    expect(early.stderr).toContain("unknown function `open`");

    petalCapture([...MIGRATE, join(dir, "libs")]);
    const r = petalCapture(
      ["lint", "--fix", "-I", join(dir, "libs"), "-e", "# header\n\nprint(open())\n"],
      undefined,
      { cwd: dir }
    );
    expect(r.stdout).toBe("# header\n\nimport kit\n\nprint(open())\n");
  });

  it("adds the import of a builtin that moved into a package, method syntax included", () => {
    // `vec2` and friends are declared by bundled packages now; a
    // script written when they were global says nothing about them.
    const src = "let v = vec2(3, 4)\nprint(lerp(0, 10, 0.5), v.mag())\nprint(clamp(2, 0, 1))\n";
    const before = petalCapture(["run", "-e", src]);
    expect(before.code).not.toBe(0);
    expect(before.stderr).toContain("add `import vec2`");

    const r = petalCapture(["lint", "--fix", "-e", src], undefined, { cwd: dir });
    expect(r.stdout).toBe(`import vec2\n\n${src}`);
    expect(petalCapture(["run", "-e", r.stdout]).stdout).toBe("5.0 5.0\n1\n");
    // Idempotent.
    expect(petalCapture(["lint", "--strict", "-e", r.stdout], undefined, { cwd: dir }).code).toBe(0);

    // Only method syntax, which compiles either way and fails when it runs.
    const m = petalCapture(["lint", "--fix", "-e", "print([3, 4].normalize())\n"], undefined, { cwd: dir });
    expect(m.stdout).toBe("import vec2\n\nprint([3, 4].normalize())\n");
  });

  it("-e rewrites a star import with no file to resolve against", () => {
    const r = petalCapture([...MIGRATE, "-e", "pub import kit: *\n", "-I", join(dir, "libs")]);
    expect(r.stdout).toBe("pub import kit\n");
  });
});

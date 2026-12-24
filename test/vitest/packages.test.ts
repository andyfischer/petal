// Packages: a `petal.toml` manifest makes a directory of modules a library
// with a name (docs/standard-docs/modules/manifest.md#packages, core/src/package.rs).
//
// fixtures/packages/libs holds two of them — `bloom` (in a directory of the
// same name, with a modules = "src" and a nested module) and `widgets` (in a
// directory called widget_kit, so the manifest name is doing real work).
// fixtures/packages/broken holds a manifest that does not parse.
//
// The embedder API (Env::add_package / register_package) is covered by
// core/tests/all/packages.rs; this file covers what the CLI does with -I.

import { describe, it, expect } from "vitest";
import { resolve } from "path";
import { petalCapture, petalError, petalOk } from "./helpers";

const FIXTURES = resolve(__dirname, "fixtures/packages");
const LIBS = resolve(FIXTURES, "libs");

const run = (args: string[]) => petalOk(args);
const runError = (args: string[]) => petalError(args);

describe("packages", () => {
  it("a package's modules are importable as name/module", () => {
    // app.ptl: import bloom/menu, bloom/widgets/button, widgets/panel.
    const out = run(["run", resolve(FIXTURES, "app.ptl"), "-I", LIBS]);
    expect(out).toBe("bloom open eased\nbutton eased\nwidgets panel");
  });

  it("the manifest name, not the directory name, is the package name", () => {
    // The library lives in libs/widget_kit and is named `widgets`.
    const out = run([
      "run",
      "-e",
      "import widgets/panel\nprint(panel.draw())",
      "-I",
      LIBS,
    ]);
    expect(out).toBe("widgets panel");
    expect(runError(["run", "-e", "import widget_kit/panel", "-I", LIBS])).toContain(
      "cannot find module 'widget_kit/panel'"
    );
  });

  it("-I may point at the library root itself, not only its parent", () => {
    const out = run([
      "run",
      "-e",
      "import bloom/menu\nprint(menu.close())",
      "-I",
      resolve(LIBS, "bloom"),
    ]);
    expect(out).toBe("bloom close");
  });

  it("a library's internal imports keep working with flat names", () => {
    // bloom/src/menu.ptl says `import motion`, its sibling in the package.
    const out = run([
      "run",
      "-e",
      "import bloom/menu\nprint(menu.open())",
      "-I",
      LIBS,
    ]);
    expect(out).toBe("bloom open eased");
  });

  it("and with the package-qualified spelling", () => {
    // bloom/src/widgets/button.ptl says `import bloom/motion`.
    const out = run([
      "run",
      "-e",
      "import bloom/widgets/button\nprint(button.label())",
      "-I",
      LIBS,
    ]);
    expect(out).toBe("button eased");
  });

  it("a selective import reaches into a package", () => {
    const out = run(["run", resolve(FIXTURES, "flat_internal.ptl"), "-I", LIBS]);
    expect(out).toBe("bloom open eased\nbloom close");
  });

  it("a module named like the package is its facade", () => {
    // bloom/src/bloom.ptl, reached by a bare `import bloom`.
    const out = run(["run", "-e", "import bloom\nprint(bloom.open())", "-I", LIBS]);
    expect(out).toBe("bloom open eased");
  });

  it("a malformed manifest is a clear error naming the file", () => {
    const err = runError(["run", "-e", "print(1)", "-I", resolve(FIXTURES, "broken")]);
    expect(err).toContain("petal.toml");
    expect(err).toContain("line 2");
    expect(err).toContain("must be a quoted string");
  });

  it("a missing module of a real package says which module", () => {
    const err = runError(["run", "-e", "import bloom/nope", "-I", LIBS]);
    expect(err).toContain("cannot find module 'bloom/nope'");
  });

  it("an import path can't climb out of a package", () => {
    const err = runError(["run", "-e", "import bloom/../secrets", "-I", LIBS]);
    expect(err).toContain("only allowed at the start of an import path");
  });

  it("PETAL_PATH picks up packages too", () => {
    const r = petalCapture(["run", "-e", "import bloom/menu\nprint(menu.close())"], undefined, {
      env: { PETAL_PATH: LIBS },
    });
    expect(r.code).toBe(0);
    expect((r.stdout || "").trim()).toBe("bloom close");
  });
});

describe("petal package list", () => {
  it("lists what the search path makes available", () => {
    const out = run(["package", "list", "-I", LIBS]);
    expect(out).toContain("bloom 0.1.0");
    expect(out).toContain("widgets 2.3.1");
    expect(out).toContain("bloom/widgets/button");
    expect(out).toContain("widgets/panel");
  });

  it("--json reports the manifest facts and the module list", () => {
    const parsed = JSON.parse(run(["package", "list", "--json", "-I", LIBS]));
    const bloom = parsed.packages.find((p: any) => p.name === "bloom");
    expect(bloom.version).toBe("0.1.0");
    expect(bloom.modules).toEqual(["bloom", "menu", "motion", "widgets/button"]);
    expect(bloom.module_dir.endsWith("libs/bloom/src")).toBe(true);
    const widgets = parsed.packages.find((p: any) => p.name === "widgets");
    expect(widgets.version).toBe("2.3.1");
    expect(widgets.modules).toEqual(["panel"]);
  });

  it("says so when there is nothing to list", () => {
    expect(run(["package", "list"])).toContain("No packages found");
  });

  it("reports a manifest on PETAL_PATH that would not load", () => {
    // A broken manifest on PETAL_PATH is deliberately not fatal — it is the
    // machine's ambient setting, not this command's argument — but it used to
    // be swallowed whole, so the library was simply absent with no reason
    // given. `package list` is the command whose job is to explain that.
    const r = petalCapture(["package", "list"], undefined, { env: { PETAL_PATH: resolve(FIXTURES, "broken") } });
    expect(r.code).toBe(0);
    expect(r.stderr).toContain("petal.toml");
    expect(r.stderr).toContain("must be a quoted string");
    expect(r.stdout).toContain("No packages found");
  });

  it("--json carries those errors too", () => {
    const r = petalCapture(["package", "list", "--json"], undefined, { env: { PETAL_PATH: resolve(FIXTURES, "broken") } });
    const parsed = JSON.parse(r.stdout);
    expect(parsed.packages).toEqual([]);
    expect(parsed.errors.length).toBe(1);
    expect(parsed.errors[0]).toContain("must be a quoted string");
  });
});

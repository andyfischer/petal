// Guards the generated API references (tools/gen-reference.ts): the Markdown
// they render from `petal package doc --json`, the coverage check that runs before a
// hand-written reference is replaced, and that every generated reference in
// the repo is current (as CI's `npm run reference:check` does).

import { describe, it, expect } from "vitest";
import { mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative, resolve } from "node:path";
import {
  GENERATED_MARKER,
  TARGETS,
  checkFiles,
  confineLinks,
  coverage,
  orderSections,
  pageName,
  rebaseLinks,
  renderFiles,
  renderTarget,
  reportsFor,
  slug,
  type Target,
} from "../../tools/gen-reference";

const repoRoot = resolve(import.meta.dirname, "..", "..");

// The `petal package doc` fixture package (cli/tests/doc_cli.rs): every kind of item,
// documented and not.
const fixture: Target = {
  id: "fixture",
  out: "cli/tests/fixtures/doc_pkg/REFERENCE.md",
  title: "`doc_pkg` reference",
  intro: "The fixture.",
  sources: [{ target: "cli/tests/fixtures/doc_pkg" }],
};
const reports = reportsFor(fixture);
const page = renderTarget(fixture, reports);

/** The text of the `### \`name\`` section, up to the next heading. */
function section(name: string): string {
  const start = page.indexOf(`### \`${name}\`\n`);
  expect(start, `no section for ${name}`).toBeGreaterThanOrEqual(0);
  const next = page.slice(start + 1).search(/\n#{2,3} /);
  return next < 0 ? page.slice(start) : page.slice(start, start + 1 + next);
}

describe("gen-reference", () => {
  it("starts with the do-not-edit marker, which renders as nothing", () => {
    expect(page.startsWith(GENERATED_MARKER + "\n")).toBe(true);
    // A link reference definition, not an HTML comment: the website renders
    // raw HTML in Markdown as text.
    expect(page).not.toMatch(/<!--|<sub>/);
  });

  it("opens with the package doc and lists the modules", () => {
    expect(page).toContain("# `doc_pkg` reference\n");
    expect(page).toContain("Shapes and sums, documented.");
    expect(page).toContain("- [`doc_pkg/shapes`](#doc_pkgshapes): Classes, enums and overloads.");
    // The root module's doc is the page's intro, shown once.
    expect(page.split("The root module re-exports").length - 1).toBe(1);
  });

  it("renders signatures, parameters, returns and the source line", () => {
    const scale = section("scale");
    expect(scale).toContain("```petal\nscale(xs, k = 2)\n```");
    expect(scale).toContain("- `xs`: The numbers.");
    expect(scale).toContain("**Returns** The scaled list.");
    // No line number: it would go stale with every edit above the item.
    expect(scale).toContain("*Source: [`cli/tests/fixtures/doc_pkg/src/doc_pkg.ptl`](src/doc_pkg.ptl)*");
    const measure = section("measure");
    expect(measure).toContain("measure(text: string, size?: num, ...rest) -> float");
    expect(measure).toContain("- `text` (`string`): What to measure.");
  });

  it("renders options as a table and every example as code", () => {
    const outline = section("outline");
    // One @doc on the first form covers both.
    expect(outline).toContain("```petal\noutline(b: Box) -> nil\noutline(b: Box, style: record) -> nil\n```");
    expect(outline).toContain("| `fill` | The fill colour. |");
    expect(outline).toContain("**Examples**");
    expect(outline).toContain("```petal\noutline(Box(0, 0, 4, 4), {fill: :f00})\n```");
  });

  it("gives each documented form of an overload set its own doc", () => {
    const grow = section("grow");
    expect(grow).toMatch(/grow\(b, n\)\n```\n\nGrow by one amount\.\n\n```petal\ngrow\(b, dx, dy\)\n```\n\nGrow by two amounts\./);
  });

  it("marks deprecated and undocumented items", () => {
    expect(section("sum_all")).toContain("**Deprecated:** Use `total`.");
    expect(section("total")).toContain("*Undocumented.*");
  });

  it("links see: entries that name something on the page", () => {
    expect(page).toContain("**See also:** [`doc_pkg/shapes`](#doc_pkgshapes)");
  });

  it("leaves out hidden and private items", () => {
    expect(page).not.toContain("_plumbing");
    expect(page).not.toContain("private_helper");
  });

  it("renders classes, enums and bindings", () => {
    expect(section("Box")).toContain("class Box(x: num, y: num, w: num, h: num)");
    expect(section("Shape")).toContain("enum Shape { circle(r), square(side), dot }");
    expect(section("drawn")).toContain("state drawn: int = 0");
    expect(section("PHI")).toContain("The golden ratio.");
  });

  it("lists sections in a target's moduleOrder, the rest where `*` is", () => {
    const names = (xs: Array<{ name: string }>) => xs.map((x) => x.name);
    const secs = ["p", "p/a", "p/b", "p/c"].map((name) => ({ name }));
    expect(names(orderSections(secs))).toEqual(["p", "p/a", "p/b", "p/c"]);
    expect(names(orderSections(secs, ["p/c", "*", "p"]))).toEqual(["p/c", "p/a", "p/b", "p"]);
    expect(names(orderSections(secs, ["p/b"]))).toEqual(["p/b", "p", "p/a", "p/c"]);
    const ordered = renderTarget({ ...fixture, moduleOrder: ["doc_pkg/shapes"] }, reports);
    expect(ordered.indexOf("## `doc_pkg/shapes`")).toBeLessThan(ordered.indexOf("## `doc_pkg`\n"));
  });

  it("lists a module's items under the groups its doc names in extra.groups", () => {
    // The shapes module, as if its @module_doc said
    // `extra: {groups: [{name: "Drawing", items: ["outline", "grow"], doc: "..."}]}`.
    const withGroups = structuredClone(reports);
    const shapes = withGroups[0].modules.find((m) => m.name === "doc_pkg/shapes")!;
    shapes.doc!.extra = {
      groups: [{ name: "Drawing", items: ["outline", "grow"], doc: "\n  Boxes, drawn.\n" }],
    };
    const grouped = renderTarget(fixture, withGroups);
    expect(grouped).toContain("  - [Drawing](#drawing)\n  - [Other](#other)");
    expect(grouped).toContain("- **[Drawing](#drawing):** [`outline`](#outline) · [`grow`](#grow)\n");
    expect(grouped).toMatch(/### Drawing\n\nBoxes, drawn\.\n\n#### `outline`[\s\S]*#### `grow`[\s\S]*### Other\n\n#### `Box`/);
    // Ungrouped modules keep their flat list.
    expect(grouped).toContain("### `scale`");
    // A group's intro counts as carried over.
    expect(coverage("Boxes, drawn.", withGroups).missing).toEqual([]);
  });

  it("slugs headings the way GitHub does", () => {
    expect(slug("`ui/draw`")).toBe("uidraw");
    expect(slug("`Box.area`")).toBe("boxarea");
    expect(slug("`draw_rect`")).toBe("draw_rect");
  });

  it("finds what a hand-written reference has that no @doc carries", () => {
    const handWritten = [
      "# Old reference",
      "",
      "### `scale(xs, k)`",
      "",
      "Scale every element by `k`. Returns a new list.",
      "",
      "### `total(xs)`",
      "",
      "Adds the numbers up, which no @doc says.",
      "",
      "```petal",
      "outline(Box(0, 0, 4, 4))",
      "```",
    ].join("\n");
    const cov = coverage(handWritten, reports);
    expect(cov.undocumented).toEqual(["total"]);
    expect(cov.paragraphs).toBe(3);
    expect(cov.missing.map((m) => m.text)).toEqual(["Adds the numbers up, which no @doc says."]);
  });

  it("keeps every generated reference in the repo current", () => {
    // A target still written by hand is not checked (it is replaced with
    // `npm run reference -- --replace <id>` once its prose is in @doc). A
    // paged target's directory holds nothing it does not generate.
    for (const target of TARGETS) {
      const problems = checkFiles(target, renderFiles(target, reportsFor(target)));
      expect(problems ?? [], `${target.out}: run npm run reference`).toEqual([]);
    }
  });

  it("splits the builtins reference into an index and a page per module", () => {
    const builtins = TARGETS.find((t) => t.id === "builtins")!;
    const builtinReports = reportsFor(builtins);
    const files = renderFiles(builtins, builtinReports);
    const index = files.get("docs/standard-docs/builtins/index.md")!;
    expect(index).toContain("# Builtins Reference\n");
    expect(index).toContain("## Which builtins need an import");
    expect(index).toContain("- [core/collections](collections/index.md): ");
    expect(index).toContain("  - [Strings](collections/string-builtins.md)");
    // A long module is a directory: its index names every item's page.
    const collections = files.get("docs/standard-docs/builtins/collections/index.md")!;
    expect(collections).toContain("# core/collections builtins\n");
    expect(collections).toContain("[push](list-builtins.md#push-deprecated) [deprecated]");
    const strings = files.get("docs/standard-docs/builtins/collections/string-builtins.md")!;
    expect(strings).toContain("# core/collections builtins: Strings\n");
    // A help lookup by name finds the heading; a deprecated item says so.
    expect(strings).toMatch(/^### split$/m);
    const lists = files.get("docs/standard-docs/builtins/collections/list-builtins.md")!;
    expect(lists).toMatch(/^### push \[deprecated\]$/m);
    expect(lists).toContain("[push](#push-deprecated) [deprecated]");
    expect(files.has("docs/standard-docs/builtins/math/trig-builtins.md")).toBe(true);
    // Every builtin's heading is on some page.
    const all = [...files.values()].join("\n");
    for (const report of builtinReports) {
      for (const mod of report.modules) {
        for (const item of mod.items) {
          if (!item.exported || item.hidden || item.name.startsWith("__") || /(^|\/)_/.test(mod.name)) continue;
          expect(all, item.name).toMatch(new RegExp(`^### ${item.name.replace(/[$]/g, "\\$")}( |$)`, "m"));
        }
      }
    }
    // No page shares a name with a page elsewhere under the help root: `petal
    // help <word>` resolves a word by a page's last path segment.
    const stems = (rel: string) => rel.replace(/(\/index)?\.md$/, "").split("/").pop()!;
    const elsewhere = new Set(
      readdirSync(resolve(repoRoot, "docs/standard-docs"), { recursive: true, encoding: "utf8" })
        .filter((f) => f.endsWith(".md") && !f.startsWith("builtins/"))
        .map(stems),
    );
    for (const path of files.keys()) {
      const stem = stems(relative("docs/standard-docs", path));
      if (stem !== "builtins") expect(elsewhere.has(stem), `${path} shares a name with another page`).toBe(false);
    }
    for (const [path, text] of files) {
      expect(text.startsWith(GENERATED_MARKER), path).toBe(true);
      expect(text.split("\n").length, `${path} is over the page cap`).toBeLessThan(600);
      // Every relative link stays among the pages `petal help` prints.
      for (const m of text.matchAll(/\]\(([^)#\s]+)(#[^)\s]*)?\)/g)) {
        if (/^[a-z]+:/.test(m[1])) continue;
        expect(resolve(repoRoot, path, "..", m[1]), `${path} links ${m[1]}`).toMatch(
          new RegExp(`^${resolve(repoRoot, "docs/standard-docs")}/`),
        );
      }
    }
  });
});

describe("paged targets", () => {
  const paged: Target = { ...fixture, out: "cli/tests/fixtures/doc_pkg/ref", pages: { titleSuffix: " items" } };
  const files = renderFiles(paged, reports);
  const shapes = files.get("cli/tests/fixtures/doc_pkg/ref/shapes.md")!;
  const root = files.get("cli/tests/fixtures/doc_pkg/ref/doc-pkg.md")!;

  it("names pages by the module's last segment, or by pageNames", () => {
    expect([...files.keys()].sort()).toEqual([
      "cli/tests/fixtures/doc_pkg/ref/doc-pkg.md",
      "cli/tests/fixtures/doc_pkg/ref/index.md",
      "cli/tests/fixtures/doc_pkg/ref/shapes.md",
    ]);
    expect(pageName({ ...paged, pages: { pageNames: { "doc_pkg/shapes": "geometry" } } }, "doc_pkg/shapes")).toBe("geometry");
    expect(() => renderFiles({ ...paged, pages: { pageNames: { doc_pkg: "shapes" } } }, reports)).toThrow(/share/);
  });

  it("lists the pages in the index, and each page's items under bare-name headings", () => {
    const index = files.get("cli/tests/fixtures/doc_pkg/ref/index.md")!;
    expect(index).toContain("- [doc_pkg/shapes](shapes.md): Classes, enums and overloads.");
    expect(index).toContain("**See also:** [`doc_pkg/shapes`](shapes.md)");
    expect(shapes).toContain("# doc_pkg/shapes items\n");
    expect(shapes).toMatch(/^### outline$/m);
    expect(shapes).toContain("## See also\n\n- [`doc_pkg` reference](index.md)");
  });

  it("splits a long module into a directory of pages, with the rest on an other page", () => {
    const split: Target = {
      ...paged,
      pages: {
        titleSuffix: " items",
        split: { "doc_pkg/shapes": { groups: [{ title: "Boxes", page: "box-items", items: ["Box", "missing"] }] } },
      },
    };
    const out = renderFiles(split, reports);
    const dir = "cli/tests/fixtures/doc_pkg/ref/shapes";
    expect([...out.keys()].filter((k) => k.startsWith(dir)).sort()).toEqual([
      `${dir}/box-items.md`,
      `${dir}/index.md`,
      `${dir}/more-shapes.md`,
    ]);
    expect(out.get("cli/tests/fixtures/doc_pkg/ref/index.md")).toContain("- [doc_pkg/shapes](shapes/index.md)");
    expect(out.get("cli/tests/fixtures/doc_pkg/ref/index.md")).toContain("  - [Boxes](shapes/box-items.md)");
    const boxes = out.get(`${dir}/box-items.md`)!;
    expect(boxes).toContain("# doc_pkg/shapes items: Boxes\n");
    expect(boxes).toMatch(/^### Box$/m);
    expect(boxes).not.toMatch(/^### outline$/m);
    const other = out.get(`${dir}/more-shapes.md`)!;
    expect(other).toContain("# doc_pkg/shapes items: Other\n");
    expect(other).toMatch(/^### outline$/m);
    const index = out.get(`${dir}/index.md`)!;
    expect(index).toContain("- **[Boxes](box-items.md):** [Box](box-items.md#box)");
    expect(index).toContain("[outline](more-shapes.md#outline)");
    expect(() =>
      renderFiles({ ...split, pages: { split: { "doc_pkg/shapes": { groups: [{ title: "x", page: "index", items: ["Box"] }] } } } }, reports),
    ).toThrow(/share/);
  });

  it("keeps sources in hidden comments, without line numbers, on pages the CLI embeds", () => {
    const confined = renderFiles({ ...paged, confineLinks: "cli/tests/fixtures/doc_pkg" }, reports);
    const page = confined.get("cli/tests/fixtures/doc_pkg/ref/shapes.md")!;
    expect(page).toMatch(/^\[\/\/\]: # "Source: cli\/tests\/fixtures\/doc_pkg\/src\/shapes\.ptl \(outline\)"$/m);
    expect(page).not.toMatch(/^\*?Source:/m);
    expect(page).not.toMatch(/\.ptl:\d/);
    expect(page).not.toContain("*Generated from");
  });

  it("marks deprecated items in the heading and the contents", () => {
    expect(root).toMatch(/^### sum_all \[deprecated\]$/m);
    expect(root).toContain("[sum_all](#sum_all-deprecated) [deprecated]");
    expect(root).toContain("**Deprecated:** Use `total`.");
  });

  it("checks the whole directory: stale, missing and extra files", () => {
    const base = mkdtempSync(join(tmpdir(), "gen-reference-"));
    try {
      for (const [rel, text] of files) {
        mkdirSync(join(base, rel, ".."), { recursive: true });
        writeFileSync(join(base, rel), text);
      }
      expect(checkFiles(paged, files, base)).toEqual([]);
      writeFileSync(join(base, paged.out, "old.md"), GENERATED_MARKER + "\n");
      writeFileSync(join(base, paged.out, "shapes.md"), "changed");
      rmSync(join(base, paged.out, "doc-pkg.md"));
      expect(checkFiles(paged, files, base)).toEqual([
        "cli/tests/fixtures/doc_pkg/ref/doc-pkg.md: missing",
        "cli/tests/fixtures/doc_pkg/ref/shapes.md: stale",
        "cli/tests/fixtures/doc_pkg/ref/old.md: not generated (left over?)",
      ]);
      // A hand-written index: not this tool's directory yet.
      writeFileSync(join(base, paged.out, "index.md"), "# By hand\n");
      expect(checkFiles(paged, files, base)).toBeNull();
    } finally {
      rmSync(base, { recursive: true, force: true });
    }
  });
});

describe("confineLinks", () => {
  // Written from docs/standard-docs/builtins, kept inside docs/standard-docs.
  const confine = (md: string, extra?: Set<string>) =>
    confineLinks(md, "docs/standard-docs/builtins", "docs/standard-docs", extra);

  it("keeps links to pages inside, and to pages of the same target", () => {
    expect(confine("[Testing](../testing.md)")).toBe("[Testing](../testing.md)");
    const next = resolve(repoRoot, "docs/standard-docs/builtins/next.md");
    expect(confine("[next](next.md#x)", new Set([next]))).toBe("[next](next.md#x)");
  });

  it("prints a link that leaves the directory as its text", () => {
    expect(confine("See [the `ffi` guide](../../no-such-dir/ffi.md#native) now.")).toBe("See the `ffi` guide now.");
    expect(confine("[src](../../../core/packages/core/src/math.ptl)")).toBe("src");
  });

  it("leaves anchors, URLs, code spans and fenced blocks alone", () => {
    const md = ["[a](#x) [b](https://example.org/y) `[c](../../../x.md)`", "```", "[d](../../../x.md)", "```"].join("\n");
    expect(confine(md)).toBe(md);
  });
});

describe("rebaseLinks", () => {
  it("moves relative links from the docs' directory to the output's", () => {
    const md = "See [guide](standard-docs/language-guide.md#maps), [ffi](usage/ffi.md) and [ui](../core-stdlib/ui/README.md).";
    expect(rebaseLinks(md, "docs", "docs/standard-docs")).toBe(
      "See [guide](language-guide.md#maps), [ffi](../usage/ffi.md) and [ui](../../core-stdlib/ui/README.md).",
    );
  });

  it("leaves anchors, URLs, code spans and fenced blocks alone", () => {
    const md = [
      "[a](#x) [b](https://example.org/y) `[c](usage/ffi.md)` and a span that\nwraps `[d](usage/ffi.md)\nhere`",
      "```petal",
      "# [e](usage/ffi.md)",
      "```",
    ].join("\n");
    expect(rebaseLinks(md, "docs", "docs/standard-docs")).toBe(md);
  });

  it("is the identity when the directories are the same", () => {
    expect(rebaseLinks("[a](b.md)", "docs", "docs")).toBe("[a](b.md)");
  });
});

// The pages under docs/standard-docs are what `petal help` prints, so their
// reader has the `petal` binary and nothing else: no checkout of this
// repository, no section-numbered spec. This keeps three kinds of pointer the
// reader cannot follow from creeping back in:
//
//   • `petal check`, a command that no longer exists (its check is the first
//     stage of `petal lint` and `petal run`);
//   • section numbers ("§3", "see section 9"), which name nothing a reader can
//     look up; link to the page or heading instead;
//   • repository paths (`tools/…`, `examples/…`, `docs/…`, `core/src/…`, a
//     `.rs` file, …). Markdown link targets are left to tools/check-doc-links.ts,
//     which already requires them to resolve inside docs/standard-docs.
//
// Cheap: a regex pass over the text, no petal process. A line that must keep a
// match goes in ALLOW as `<page>: <substring of the line>`.

import { describe, it, expect } from "vitest";
import { readFileSync, readdirSync } from "node:fs";
import { resolve, join, relative } from "node:path";

const docsRoot = resolve(import.meta.dirname, "..", "..", "docs", "standard-docs");

// builtins/ is generated from the builtins' @doc text by tools/gen-reference.ts
// and still names source files; it is exempt from the repository-path rule only.
const PATH_RULE_EXEMPT = [/^builtins\//];

const ALLOW: string[] = [];

const RULES: { name: string; re: RegExp; exempt?: RegExp[] }[] = [
  { name: "`petal check` no longer exists", re: /\bpetal check\b/ },
  { name: "section number (link to the page instead)", re: /§|\b(?:see )?section \d+(?:\.\d+)*\b/i },
  {
    name: "repository path",
    re: new RegExp(
      [
        String.raw`(?<![\w./-])(?:tools|examples|docs|test|cli|core-stdlib|core-sdk|core-libs|core-runtime|integrations|garden|editor-support|sample-apps)/[\w.-]`,
        String.raw`(?<![\w./-])core/(?:src|tests|build\.rs|Cargo\.toml)\b`,
        String.raw`\b\w+\.rs\b`,
        String.raw`(?<![\w./-])(?:usage|dev|features|internals|proposals)/[\w-]+\.md\b`,
        String.raw`\b(?:Getting_Started|CLI)\.md\b`,
        String.raw`run-petal\.ts`,
      ].join("|"),
    ),
    exempt: PATH_RULE_EXEMPT,
  },
];

function pages(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((e) =>
    e.isDirectory() ? pages(join(dir, e.name)) : e.name.endsWith(".md") ? [join(dir, e.name)] : [],
  );
}

// Link targets are checked elsewhere; drop them so `[x](../tools.md)` is not a hit.
const stripLinkTargets = (line: string) => line.replace(/\]\([^)]*\)/g, "]");

describe("standard docs point only at what a petal-only reader has", () => {
  const files = pages(docsRoot);

  it("finds the pages", () => {
    expect(files.length).toBeGreaterThan(20);
  });

  for (const rule of RULES) {
    it(`no ${rule.name}`, () => {
      const hits: string[] = [];
      for (const file of files) {
        const rel = relative(docsRoot, file);
        if (rule.exempt?.some((re) => re.test(rel))) continue;
        readFileSync(file, "utf8")
          .split("\n")
          .forEach((line, i) => {
            if (!rule.re.test(stripLinkTargets(line))) return;
            if (ALLOW.some((a) => a.startsWith(`${rel}: `) && line.includes(a.slice(rel.length + 2)))) return;
            hits.push(`${rel}:${i + 1}: ${line.trim()}`);
          });
      }
      expect(hits, hits.join("\n")).toEqual([]);
    });
  }
});

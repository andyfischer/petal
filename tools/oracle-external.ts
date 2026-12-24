#!/usr/bin/env -S node --disable-warning=MODULE_TYPELESS_PACKAGE_JSON
// The frame-gate / memo differential oracle, run over Petal UI code that lives
// outside this repo (an embedder's in-game UI, say).
//
// Garden is in-tree, so its panels and GPP apps are part of the cargo corpus
// (test/ui-corpus/tests/common/mod.rs) and run in CI. An external corpus is
// not, and this repo cannot know its layout, so it is described by a local
// JSON manifest that is never checked in:
//
//   {
//     "name": "my game ui",                    // for messages only
//     "root": "ui/ptl",                        // the .ptl sources
//     "imports": "import garden\nimport ui\n", // optional, prepended to each bundle
//     "libs": ["host/garden.ptl", "lib/theme.ptl"],  // relative to root, in order
//     "fragments": {"main_menu": "screens/main_menu.ptl"},
//     "fixtures": ["ui/target/release/game-ui", "--print-fixtures"]
//   }
//
//   - a *bundle*. Each fragment runs as one flat source string: `imports`,
//     then every file of `libs`, then the fragment. The order is load-bearing
//     (Petal resolves a name at its call site and does not hoist), so mirror
//     the embedder's own bundler.
//   - *fixtures* (optional). A command whose stdout is the query fixtures in
//     the shape `garden-panel-run --query-fixtures` takes, or a path to such a
//     JSON file. Screens that render from a host query draw only their
//     "waiting" path without them, and the differential passes while testing
//     nothing; a fragment that draws under 10 commands a frame is reported as
//     VACUOUS for that reason.
//
// Relative paths in the manifest resolve against the manifest's directory, and
// a leading `~/` against the home directory.
//
// For each fragment it runs a monkey scenario under the `baseline` run policy
// (no optimizer, memo or gate) and under each shipped policy — `fast-memo` (the
// gate alone), `replay` (the memo alone) and `fast` (both) — and compares the
// frames.
// `prints` is excluded deliberately — a gated frame documents empty prints.
//
// It then runs each fragment once more under `replay --effect-audit`, which
// holds what every native was seen doing against the effect row it declared
// (petal::effect_audit). An under-declared native fails the fragment; the
// over-declared facets — rows no fragment fully exercised — are summarized
// at the end.
//
// Usage:
//   ./tools/oracle-external.ts [--manifest <file.json>] [--frames N] [--seed N]
//                              [--runner <garden-panel-run>]
//
// The manifest comes from `--manifest` or the PETAL_ORACLE_EXTERNAL
// environment variable. With neither, the script says so and exits 0: there
// is nothing outside the repo to check.
//
// Prerequisites:
//   cd garden && cargo build --release -p garden-panel-run
//   plus whatever builds the manifest's fixtures command.
//
// `--runner` names garden-panel-run when it was built somewhere else
// (`CARGO_TARGET_DIR` on another disk).
//
// Exits non-zero if any fragment's frames differ, if any ran vacuously, or if
// the audit found a native doing more than it declared.

import { execFileSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';

import { repoRoot as root } from './lib/paths.ts';

const args = process.argv.slice(2);
const flag = (name: string, fallback: string) => {
  const i = args.indexOf(name);
  return i >= 0 && args[i + 1] ? args[i + 1] : fallback;
};

const manifestPath = flag('--manifest', process.env.PETAL_ORACLE_EXTERNAL ?? '');
if (!manifestPath) {
  console.log(
    'oracle-external: no external corpus configured (pass --manifest <file.json> or set ' +
      'PETAL_ORACLE_EXTERNAL); nothing to check. See this script\'s header for the manifest format.',
  );
  process.exit(0);
}
if (!existsSync(manifestPath)) {
  console.error(`missing manifest: ${manifestPath}`);
  process.exit(2);
}

type Manifest = {
  name?: string;
  root: string;
  imports?: string;
  libs?: string[];
  fragments: Record<string, string>;
  fixtures?: string | string[];
};
const manifest = JSON.parse(readFileSync(manifestPath, 'utf8')) as Manifest;
const manifestDir = dirname(resolve(manifestPath));
/** A manifest path: `~/` is the home directory, anything else relative is the manifest's directory. */
const local = (p: string) => (p === '~' || p.startsWith('~/') ? join(homedir(), p.slice(1)) : resolve(manifestDir, p));

const frames = Number(flag('--frames', '45'));
const seed = flag('--seed', '1');
const runner = resolve(flag('--runner', join(root, 'garden/target/release/garden-panel-run')));
const ptl = local(manifest.root);
const corpusName = manifest.name ?? ptl;
const LIBS = manifest.libs ?? [];
const IMPORTS = manifest.imports ?? '';
const FRAGMENTS: [string, string][] = Object.entries(manifest.fragments ?? {});
const fixtureCommand = Array.isArray(manifest.fixtures) ? manifest.fixtures.map((a, i) => (i === 0 ? local(a) : a)) : null;
const fixtureFile = typeof manifest.fixtures === 'string' ? local(manifest.fixtures) : null;

for (const [what, path] of [
  ['garden-panel-run', runner],
  [`${corpusName} sources`, ptl],
  ...(fixtureCommand ? [['fixtures command', fixtureCommand[0]]] : []),
  ...(fixtureFile ? [['fixtures file', fixtureFile]] : []),
] as const) {
  if (!existsSync(path)) {
    console.error(`missing ${what}: ${path}\n(see the prerequisites in this script's header)`);
    process.exit(2);
  }
}
if (!FRAGMENTS.length) {
  console.error(`${manifestPath}: "fragments" is empty`);
  process.exit(2);
}

const work = mkdtempSync(join(tmpdir(), 'petal-oracle-'));
const fixtures = fixtureCommand
  ? execFileSync(fixtureCommand[0], fixtureCommand.slice(1))
  : fixtureFile
    ? readFileSync(fixtureFile)
    : null;
if (fixtures) writeFileSync(join(work, 'fixtures.json'), fixtures);

/** One frame, reduced to what must match. `prints` is excluded on purpose. */
const normalize = (trace: string) =>
  trace
    .split('\n')
    .filter(Boolean)
    .map((line) => {
      const f = JSON.parse(line);
      return JSON.stringify({ c: f.commands, s: f.state, e: f.error });
    });

/** Run policies (see core/src/policy.rs), each compared against `baseline`. */
const VARIANTS = ['fast-memo', 'replay', 'fast'] as const;

function runnerArgs(app: string, policy: string, extra: string[] = []): string[] {
  return [
    join(work, `${app}.ptl`),
    '--frames', String(frames),
    '--seed', seed,
    '--scenario', `monkey:${seed}`,
    ...(fixtures ? ['--query-fixtures', join(work, 'fixtures.json')] : []),
    '--error-format', 'bare',
    '--out', join(work, `${app}.jsonl`),
    '--policy', policy,
    ...extra,
  ];
}

function drive(app: string, policy: 'baseline' | (typeof VARIANTS)[number]): string[] {
  execFileSync(runner, runnerArgs(app, policy));
  return normalize(readFileSync(join(work, `${app}.jsonl`), 'utf8'));
}

/** One audit line: `  <kind> <name> <n> calls  <facets>` (see petal::effect_audit). */
type AuditLine = { kind: string; name: string; facets: string };

/**
 * The effect audit's report for `app` under `replay`. Exit 3 means an
 * under-declared native and is not an error here — the lines say which.
 */
function audit(app: string): AuditLine[] {
  let stderr = '';
  try {
    execFileSync(runner, runnerArgs(app, 'replay', ['--effect-audit']), { stdio: ['ignore', 'ignore', 'pipe'] });
  } catch (e) {
    const err = e as { status?: number; stderr?: Buffer };
    if (err.status !== 3) throw e;
    stderr = err.stderr?.toString() ?? '';
  }
  const lines: AuditLine[] = [];
  for (const line of stderr.split('\n')) {
    const m = /^\s+(under-declared|over-declared)\s+(\S+)\s+\d+ calls\s+(.*)$/.exec(line);
    if (m) lines.push({ kind: m[1], name: m[2], facets: m[3] });
  }
  return lines;
}

let failures = 0;
/** Over-declared facets seen across every fragment: rows the corpus never fully exercised. */
const over = new Map<string, Set<string>>();
for (const [name, entry] of FRAGMENTS) {
  const source =
    IMPORTS +
    [...LIBS, entry].map((f) => `// ==== ${f} ====\n${readFileSync(join(ptl, f), 'utf8')}\n`).join('');
  writeFileSync(join(work, `${name}.ptl`), source);

  const base = drive(name, 'baseline');
  // A fragment stuck on a "waiting for data" path draws a couple of commands
  // a frame and proves nothing, yet reads as a pass.
  const drawn = base.reduce((n, f) => n + (JSON.parse(f).c?.length ?? 0), 0) / base.length;
  if (drawn < 10) {
    console.error(`VACUOUS ${name}: ${drawn.toFixed(1)} commands/frame — fixtures not applying?`);
    failures++;
    continue;
  }

  const bad: string[] = [];
  for (const variant of VARIANTS) {
    const got = drive(name, variant);
    const i = base.findIndex((f, j) => f !== got[j]);
    if (i >= 0) bad.push(`${variant} differs at frame ${i}`);
  }
  if (bad.length) {
    console.error(`DIFF ${name}: ${bad.join('; ')}`);
    failures++;
    continue;
  }

  const under: string[] = [];
  for (const line of audit(name)) {
    if (line.kind === 'under-declared') under.push(`${line.name} was seen doing ${line.facets}`);
    if (line.kind === 'over-declared') {
      const seen = over.get(line.name) ?? new Set<string>();
      for (const facet of line.facets.split(/\s+/).filter(Boolean)) seen.add(facet);
      over.set(line.name, seen);
    }
  }
  if (under.length) {
    console.error(`AUDIT ${name}: ${under.join('; ')}`);
    failures++;
  } else {
    console.log(`ok   ${name}  (${drawn.toFixed(0)} commands/frame)`);
  }
}

if (over.size) {
  console.log(`\n${over.size} natives declare a facet no fragment exercised:`);
  for (const [name, facets] of [...over].sort()) {
    console.log(`  ${name.padEnd(28)} ${[...facets].join(' ')}`);
  }
}

console.log(
  failures ? `\n${failures} of ${FRAGMENTS.length} fragments failed` : `\nall ${FRAGMENTS.length} fragments agree`,
);
process.exit(failures ? 1 : 0);

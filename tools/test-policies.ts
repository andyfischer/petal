#!/usr/bin/env -S node --disable-warning=MODULE_TYPELESS_PACKAGE_JSON
// Every UI example under the run policies that skip or replay work, against
// `baseline`, which does neither (docs/internals/run-policies.md): 60 frames of
// scripted random input each, and the traces must be the same. The console
// examples are compared by tools/test-examples.ts.
// Usage:
//   ./tools/test-policies.ts                    # examples/, core-stdlib/, garden/examples/
//   ./tools/test-policies.ts --petal <path>     # with this binary, not a new debug build
//   ./tools/test-policies.ts examples/games     # only these directories
import { execFile } from 'node:child_process';
import { globSync, readFileSync } from 'node:fs';
import { cpus } from 'node:os';
import { dirname, join, relative } from 'node:path';

import { buildPetal, petalBin, repoRoot } from './lib/paths.ts';

const args = process.argv.slice(2);
const at = args.indexOf('--petal');
const given = at >= 0 ? args.splice(at, 2)[1] : undefined;
if (!given) buildPetal();
const petal = given ?? petalBin('debug');
const roots = args.length ? args : ['examples', 'core-stdlib', 'garden/examples'];
const POLICIES = ['baseline', 'replay', 'fast'];

interface Trace { code: number; records: string[]; stderr: string }

function trace(file: string, policy: string): Promise<Trace> {
    const argv = ['run', '--host', 'ui-headless', '--json', '--frames', '60', '--seed', '7',
        '--scenario', 'monkey:3', '--policy', policy, file];
    return new Promise((done) => {
        execFile(petal, argv, { cwd: dirname(file), maxBuffer: 1 << 29, timeout: 120_000 }, (error, stdout, stderr) => {
            const code = error ? (typeof error.code === 'number' ? error.code : -1) : 0;
            // `ran` says whether the frame gate skipped the frame, which is what
            // the policies are allowed to differ in.
            done({ code, stderr, records: stdout.split('\n').map((l) => l.replace(/,"ran":(true|false)/, '')) });
        });
    });
}

function difference(a: Trace, b: Trace): string | null {
    if (a.code !== b.code) return `exit ${a.code}, under baseline ${b.code}`;
    const n = Math.max(a.records.length, b.records.length);
    for (let i = 0; i < n; i++) {
        const [x, y] = [a.records[i] ?? '', b.records[i] ?? ''];
        if (x === y) continue;
        let k = 0;
        while (x[k] === y[k]) k++;
        return `frame ${i}:\n      ${x.slice(Math.max(0, k - 60), k + 60)}\n      baseline: ${y.slice(Math.max(0, k - 60), k + 60)}`;
    }
    return null;
}

const files = roots.flatMap((root) => globSync('**/*.ptl', { cwd: join(repoRoot, root) }).map((f) => join(repoRoot, root, f)))
    .filter((f) => !/\/(node_modules|target|console)\//.test(f))
    .filter((f) => /^import (ui|bloom)\b/m.test(readFileSync(f, 'utf8')))
    .sort();

let next = 0, same = 0, differ = 0;
const notRun: string[] = [];
await Promise.all(Array.from({ length: Math.min(6, cpus().length) }, async () => {
    while (next < files.length) {
        const file = files[next++], name = relative(repoRoot, file);
        const [baseline, ...others] = [await trace(file, POLICIES[0]), await trace(file, POLICIES[1]), await trace(file, POLICIES[2])];
        // A module that needs another host does not load here. A script that
        // raises is compared like any other.
        if (baseline.code === 2) { notRun.push(name); continue; }
        const found = others.map((t, i) => [POLICIES[i + 1], difference(t, baseline)]).filter(([, d]) => d);
        if (found.length) differ++; else same++;
        for (const [policy, d] of found) console.log(`DIFFERS ${name} under ${policy}: ${d}`);
    }
}));
console.log(`${same} of ${same + differ} give the same trace under ${POLICIES.join(', ')}; ${notRun.length} do not load under this host`);
if (args.includes('--verbose')) for (const f of notRun) console.log(`  ${f}`);
process.exit(differ ? 1 : 0);

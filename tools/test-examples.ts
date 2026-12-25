#!/usr/bin/env -S node --disable-warning=MODULE_TYPELESS_PACKAGE_JSON
// Run every examples/console/*.ptl file as a differential test on the bytecode VM: each
// example must exit 0 under both optimization levels (clone-and-alloc baseline
// via --no-opt, and all in-place opts on by default), produce byte-identical
// stdout/stderr across the two, print the same over two runs with the
// static-value cache on and off and over four under `fast` and `baseline`, AND match the frozen golden in
// test/example-golden/. The golden corpus is the absolute-correctness anchor;
// regenerate it deliberately with tools/gen-example-golden.ts.
// Usage:
//   ./tools/test-examples.ts            # differential + golden sweep, 8-line preview
//   ./tools/test-examples.ts --full     # same, full output
import { join } from 'node:path';

import {
    buildPetal, examplesDir, listExamples, loadGolden, runExample,
} from './example-corpus.ts';
// `RunResult` is an interface: Node's type stripping needs the `type` form,
// which erases the specifier instead of emitting a missing-export import.
import type { RunResult } from './example-corpus.ts';

const full = process.argv.includes('--full');

// The two bytecode optimization levels the sweep diffs against each other.
const OPT_LEVELS = [
    { label: 'opts', args: [] as string[] },
    { label: 'no-opt', args: ['--no-opt'] },
];

// The static-value cache (core/src/static_cache/) keeps top-level values
// between runs, so it only shows over more than one run on one stack:
// `--runs 2` builds them in the first and reads them back in the second.
// The two runs must print what two runs without the cache print. One pair,
// optimizer on; the optimizer-off pairs are in core/tests/static_cache.rs.
const STATIC_CACHE = [
    { label: 'static-cache', args: ['--runs', '2', '--policy', 'replay'] },
    { label: 'no-static-cache', args: ['--runs', '2', '--policy', 'replay-static'] },
];

// What a host runs (`fast`: optimizer, memoization, static values) against
// nothing at all (`baseline`). Memoization only replays from the second run on.
const POLICIES = [
    { label: 'fast', args: ['--runs', '4', '--seed', '7', '--policy', 'fast'] },
    { label: 'baseline', args: ['--runs', '4', '--seed', '7', '--policy', 'baseline'] },
];

function printPreview(output: string) {
    if (full) {
        process.stdout.write(output);
        return;
    }
    const lines = output.split('\n');
    const head = lines.slice(0, 8).join('\n');
    process.stdout.write(head);
    if (!head.endsWith('\n')) process.stdout.write('\n');
    if (lines.length > 8) console.log(`  ... (${lines.length} lines total)`);
}

// Report the first line where two outputs disagree, for quick triage.
function firstDivergence(labelA: string, a: string, labelB: string, b: string): string {
    const aLines = a.split('\n');
    const bLines = b.split('\n');
    const n = Math.max(aLines.length, bLines.length);
    for (let i = 0; i < n; i++) {
        if (aLines[i] !== bLines[i]) {
            return [
                `  first divergence at line ${i + 1}:`,
                `    ${labelA}: ${aLines[i] ?? '<missing>'}`,
                `    ${labelB}: ${bLines[i] ?? '<missing>'}`,
            ].join('\n');
        }
    }
    return '  outputs differ (identical lines, differing whitespace?)';
}

// Compare two runs on stdout+stderr; return a divergence report or null.
function diff(labelA: string, a: RunResult, labelB: string, b: RunResult): string | null {
    if (a.stdout !== b.stdout) {
        return firstDivergence(labelA, a.stdout, labelB, b.stdout);
    }
    if (a.stderr !== b.stderr) {
        return firstDivergence(`${labelA}(stderr)`, a.stderr, `${labelB}(stderr)`, b.stderr);
    }
    return null;
}

buildPetal();

const files = listExamples();
let pass = 0;
let fail = 0;
let missingGolden = 0;

for (const name of files) {
    const filePath = join(examplesDir, name);
    console.log(`=== ${name} ===`);
    const runs = OPT_LEVELS.map(o => ({ label: o.label, result: runExample(filePath, o.args) }));

    const failed = runs.find(r => r.result.status !== 0);
    if (failed) {
        const head = (failed.result.stdout + failed.result.stderr).split('\n').slice(0, 5).join('\n');
        console.log(`FAILED (${failed.label}): ${head}`);
        fail++;
        console.log();
        continue;
    }

    // Differential: the two optimization levels must agree exactly.
    const optDiff = diff(runs[0].label, runs[0].result, runs[1].label, runs[1].result);
    if (optDiff) {
        console.log(`OPT-LEVEL DIVERGENCE (${runs[0].label} vs ${runs[1].label}):`);
        console.log(optDiff);
        fail++;
        console.log();
        continue;
    }

    // Differential: the static-value cache must not change what two runs
    // print (or how they fail).
    const cached = STATIC_CACHE.map(o => ({ label: o.label, result: runExample(filePath, o.args) }));
    const cacheDiff = cached[0].result.status !== cached[1].result.status
        ? `  exit status ${cached[0].result.status} vs ${cached[1].result.status}`
        : diff(cached[0].label, cached[0].result, cached[1].label, cached[1].result);
    if (cacheDiff) {
        console.log(`STATIC-CACHE DIVERGENCE (${cached[0].label} vs ${cached[1].label}, two runs each):`);
        console.log(cacheDiff);
        fail++;
        console.log();
        continue;
    }

    // Differential: every policy must print the same.
    const [fast, baseline] = POLICIES.map(o => ({ label: o.label, result: runExample(filePath, o.args) }));
    const policyDiff = fast.result.status !== baseline.result.status
        ? `  exit status ${fast.result.status} vs ${baseline.result.status}`
        : diff(fast.label, fast.result, baseline.label, baseline.result);
    if (policyDiff) {
        console.log('POLICY DIVERGENCE (fast vs baseline, four runs each):');
        console.log(policyDiff);
        fail++;
        console.log();
        continue;
    }

    // Absolute: both must match the frozen golden output.
    const golden = loadGolden(name);
    if (!golden) {
        console.log(`NO GOLDEN (run tools/gen-example-golden.ts): ${name}`);
        missingGolden++;
        fail++;
        console.log();
        continue;
    }
    if (golden.status !== runs[0].result.status) {
        console.log(`GOLDEN STATUS MISMATCH: golden=${golden.status} actual=${runs[0].result.status}`);
        fail++;
        console.log();
        continue;
    }
    const goldenDiff = diff('golden', golden, 'actual', runs[0].result);
    if (goldenDiff) {
        console.log('GOLDEN DIVERGENCE (golden output vs current output):');
        console.log(goldenDiff);
        fail++;
        console.log();
        continue;
    }

    printPreview(runs[0].result.stdout + runs[0].result.stderr);
    pass++;
    console.log();
}

console.log(
    `Results [differential (opts vs no-opt, static cache on vs off) + golden corpus]: ${pass} passed, ${fail} failed` +
    (missingGolden > 0 ? ` (${missingGolden} missing golden)` : ''),
);
process.exit(fail > 0 ? 1 : 0);

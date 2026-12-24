// Shared plumbing for the example-golden corpus scripts (test-examples.ts and
// gen-example-golden.ts): repo paths, the debug-binary build, the example
// listing, and the golden JSON shape — one definition, so the writer and the
// reader of the corpus cannot drift apart.
import { spawnSync } from 'node:child_process';
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';

import { buildPetal as buildCli, petalBin, repoRoot } from './lib/paths.ts';

export { repoRoot };
export const examplesDir = join(repoRoot, 'examples', 'console');
export const goldenDir = join(repoRoot, 'test', 'example-golden');
export const petal = petalBin('debug');

/** One captured run; also the golden JSON shape (minus the `example` tag). */
export interface RunResult {
    status: number | null;
    stdout: string;
    stderr: string;
}

/** Build the debug `petal` binary, exiting the process on failure. */
export function buildPetal(): void {
    buildCli('debug');
}

/** Every examples/console/*.ptl file name, sorted. */
export function listExamples(): string[] {
    return readdirSync(examplesDir).filter(f => f.endsWith('.ptl')).sort();
}

/** Run one example through the built binary. */
export function runExample(filePath: string, extraArgs: string[] = []): RunResult {
    const result = spawnSync(petal, [filePath, ...extraArgs], { encoding: 'utf-8' });
    return { status: result.status, stdout: result.stdout ?? '', stderr: result.stderr ?? '' };
}

/** Where `name`'s golden capture lives (`foo.ptl` → `<goldenDir>/foo.json`). */
export function goldenPath(name: string): string {
    return join(goldenDir, name.replace(/\.ptl$/, '.json'));
}

/** Load a frozen golden capture, or null when none exists yet. */
export function loadGolden(name: string): RunResult | null {
    const path = goldenPath(name);
    if (!existsSync(path)) return null;
    const g = JSON.parse(readFileSync(path, 'utf-8'));
    return { status: g.status, stdout: g.stdout, stderr: g.stderr };
}

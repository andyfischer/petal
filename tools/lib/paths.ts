// Shared plumbing for the scripts in tools/: where the repo is, where the
// `petal` binary lands, and how to build it.
import { spawnSync } from 'node:child_process';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

/** The repository root (this file is tools/lib/paths.ts). */
export const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');

/** A Cargo profile the `cli` crate is built with. */
export type Profile = 'debug' | 'release';

/** `cli/target/<profile>/petal`. */
export function petalBin(profile: Profile = 'debug'): string {
    return join(repoRoot, 'cli', 'target', profile, 'petal');
}

/**
 * `cargo build --quiet` the `cli` crate (with `--release` for the release
 * profile), its output on this process's stdio; exits the process with
 * cargo's status if the build fails.
 */
export function buildPetal(profile: Profile = 'debug'): void {
    const args = ['build', ...(profile === 'release' ? ['--release'] : []), '--quiet',
        '--manifest-path', join(repoRoot, 'cli', 'Cargo.toml')];
    const build = spawnSync('cargo', args, { stdio: 'inherit' });
    if (build.status !== 0) process.exit(build.status ?? 1);
}

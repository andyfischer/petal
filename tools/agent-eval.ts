#!/usr/bin/env -S node --disable-warning=MODULE_TYPELESS_PACKAGE_JSON
// Agent eval: can a coding agent learn Petal from the `petal` CLI alone?
//
// Each task in test/agent-eval/tasks/ is given to `claude` and/or `codex` in
// a sandbox that can run `petal` and write its own working directory, and
// cannot read this repo, the home directory, the other runs, or the network.
// Then the work is graded against hidden checks, and the agents' own
// FEEDBACK.json pain points are collected. See test/agent-eval/README.md.
//
//   node tools/agent-eval.ts run --out <dir> [--agents claude,codex] [--tasks 01,03]
//        [--parallel 6] [--timeout-min 30] [--claude-model opus] [--codex-model gpt-6.3-astra]
//        [--codex-effort medium] [--deadline <unix seconds>]
//   node tools/agent-eval.ts grade <dir>
//   node tools/agent-eval.ts summary <dir>      # writes <dir>/results.json
//
// <dir> must be outside $HOME: the sandbox denies reading all of $HOME.

import { spawn, spawnSync } from 'node:child_process';
import { copyFileSync, cpSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, join, resolve } from 'node:path';

import { petalBin, repoRoot } from './lib/paths.ts';

const evalRoot = join(repoRoot, 'test', 'agent-eval');
const tasksRoot = join(evalRoot, 'tasks');

type Agent = 'claude' | 'codex';

interface RunMeta {
    id: string; task: string; agent: Agent; model: string;
    start: number; end?: number; exitCode?: number | null; timedOut?: boolean; skipped?: string;
}

function parseArgs(argv: string[]): { positional: string[]; flags: Record<string, string> } {
    const positional: string[] = [];
    const flags: Record<string, string> = {};
    for (let i = 0; i < argv.length; i++) {
        const a = argv[i];
        if (a.startsWith('--')) flags[a.slice(2)] = argv[++i] ?? '';
        else positional.push(a);
    }
    return { positional, flags };
}

function listTasks(filter?: string): string[] {
    const all = readdirSync(tasksRoot).filter((t) => existsSync(join(tasksRoot, t, 'task.md'))).sort();
    if (!filter) return all;
    const wanted = filter.split(',');
    return all.filter((t) => wanted.some((w) => t === w || t.startsWith(w + '-') || t.startsWith(w)));
}

function which(cmd: string): string {
    const r = spawnSync('/bin/sh', ['-c', `command -v ${cmd}`], { encoding: 'utf8' });
    if (r.status !== 0) throw new Error(`${cmd} not found on PATH`);
    return r.stdout.trim();
}

// ---------------------------------------------------------------- run

function claudeSettings(home: string, deny: string[]): object {
    return {
        permissions: {
            defaultMode: 'dontAsk',
            allow: ['Bash', 'Read', 'Edit', 'Write', 'Glob', 'Grep'],
            deny: [`Read(/${home}/**)`, ...deny.map((d) => `Read(/${d}/**)`), 'WebFetch', 'WebSearch'],
            blockWritesOutsideWorkingDirectories: true,
        },
        sandbox: {
            enabled: true,
            failIfUnavailable: true,
            autoAllowBashIfSandboxed: true,
            allowUnsandboxedCommands: false,
            excludedCommands: [],
            filesystem: { denyRead: [home, ...deny] },
            network: { allowedDomains: [], strictAllowlist: true },
        },
    };
}

function tomlString(s: string): string {
    return JSON.stringify(s);
}

function codexFilesystem(bin: string, deny: string[]): string {
    const entries = [
        `":minimal"="read"`,
        `":workspace_roots"={"."="write"}`,
        `${tomlString(bin)}="read"`,
        ...deny.map((d) => `${tomlString(d)}="deny"`),
    ];
    return `permissions.eval.filesystem={${entries.join(',')}}`;
}

function runOne(cmd: string, args: string[], cwd: string, env: NodeJS.ProcessEnv, logPath: string,
    errPath: string, timeoutMs: number): Promise<{ code: number | null; timedOut: boolean }> {
    return new Promise((done) => {
        const out = openSyncAppend(logPath);
        const err = openSyncAppend(errPath);
        const child = spawn(cmd, args, { cwd, env, stdio: ['ignore', out, err] });
        let timedOut = false;
        const timer = setTimeout(() => {
            timedOut = true;
            child.kill('SIGTERM');
            setTimeout(() => child.kill('SIGKILL'), 10_000);
        }, timeoutMs);
        child.on('exit', (code) => {
            clearTimeout(timer);
            done({ code, timedOut });
        });
    });
}

import { openSync } from 'node:fs';
function openSyncAppend(p: string): number {
    return openSync(p, 'a');
}

async function cmdRun(flags: Record<string, string>): Promise<void> {
    const out = resolve(flags.out ?? '');
    if (!flags.out) throw new Error('--out <dir> is required');
    const home = homedir();
    if (out.startsWith(home + '/')) throw new Error(`--out must be outside ${home}: the sandbox denies reading it`);
    const agents = (flags.agents ?? 'claude,codex').split(',') as Agent[];
    const tasks = listTasks(flags.tasks);
    const parallel = Number(flags.parallel ?? 6);
    const timeoutMs = Number(flags['timeout-min'] ?? 30) * 60_000;
    const claudeModel = flags['claude-model'] ?? 'opus';
    const codexModel = flags['codex-model'] ?? 'gpt-6.3-astra';
    const codexEffort = flags['codex-effort'] ?? 'medium';
    const deadline = flags.deadline ? Number(flags.deadline) * 1000 : Infinity;

    const petal = petalBin('release');
    if (!existsSync(petal)) throw new Error(`build ${petal} first (cd cli && cargo build --release)`);
    const claude = which('claude');
    const codex = which('codex');
    const node = which('node');

    const bin = join(out, 'bin');
    const workRoot = join(out, 'work');
    const logs = join(out, 'logs');
    const conf = join(out, 'conf');
    for (const d of [bin, workRoot, logs, conf]) mkdirSync(d, { recursive: true });
    copyFileSync(petal, join(bin, 'petal'));
    spawnSync('chmod', ['+x', join(bin, 'petal')]);
    const version = spawnSync(join(bin, 'petal'), ['--version'], { encoding: 'utf8' }).stdout.trim();

    const template = readFileSync(join(evalRoot, 'prompt.md'), 'utf8');
    const jobs: { task: string; agent: Agent; id: string; work: string }[] = [];
    for (const task of tasks) for (const agent of agents) {
        const id = `${task}__${agent}`;
        const work = join(workRoot, id);
        if (existsSync(join(logs, `${id}.meta.json`))) {
            console.log(`skip ${id}: already run`);
            continue;
        }
        rmSync(work, { recursive: true, force: true });
        mkdirSync(work, { recursive: true });
        const files = join(tasksRoot, task, 'files');
        if (existsSync(files)) cpSync(files, work, { recursive: true });
        jobs.push({ task, agent, id, work });
    }
    writeFileSync(join(out, 'config.json'), JSON.stringify({
        petal: version, claudeModel, codexModel, codexEffort, timeoutMin: timeoutMs / 60_000,
        agents, tasks, started: new Date().toISOString(),
    }, null, 2));

    // Every run is denied the others' working directories, the logs and the
    // configs, so no run can read another's work or this harness's notes.
    const allWork = readdirSync(workRoot).map((d) => join(workRoot, d));
    const envBase: NodeJS.ProcessEnv = {
        HOME: home,
        USER: process.env.USER,
        LANG: 'en_US.UTF-8',
        TERM: 'dumb',
        PATH: [bin, dirname(node), '/opt/homebrew/bin', '/usr/bin', '/bin', '/usr/sbin', '/sbin'].join(':'),
    };

    let next = 0;
    const worker = async () => {
        while (next < jobs.length) {
            const job = jobs[next++];
            const meta: RunMeta = { id: job.id, task: job.task, agent: job.agent, model: '', start: Date.now() };
            if (Date.now() > deadline) {
                meta.skipped = 'deadline';
                writeFileSync(join(logs, `${job.id}.meta.json`), JSON.stringify(meta, null, 2));
                continue;
            }
            const deny = [...allWork.filter((w) => w !== job.work), logs, conf, join(out, 'grading')];
            const prompt = template.replace('{{TASK}}', readFileSync(join(tasksRoot, job.task, 'task.md'), 'utf8').trim());
            writeFileSync(join(logs, `${job.id}.prompt.md`), prompt);
            const limit = Math.min(timeoutMs, Math.max(60_000, deadline - Date.now()));
            let cmd: string, args: string[];
            if (job.agent === 'claude') {
                meta.model = claudeModel;
                const settings = join(conf, `${job.id}.claude.json`);
                writeFileSync(settings, JSON.stringify(claudeSettings(home, deny), null, 2));
                cmd = claude;
                args = ['-p', '--restricted', '--safe-mode', '--strict-mcp-config', '--settings', settings,
                    '--tools', 'Bash,Read,Edit,Write,Glob,Grep', '--model', claudeModel,
                    '--no-session-persistence', '--output-format', 'stream-json', '--verbose', prompt];
            } else {
                meta.model = `${codexModel} (${codexEffort})`;
                cmd = codex;
                args = ['exec', '--ephemeral', '--ignore-user-config', '--ignore-rules', '--skip-git-repo-check',
                    '-m', codexModel, '-c', `model_reasoning_effort=${codexEffort}`, '-c', 'web_search="disabled"',
                    '-c', 'approval_policy="never"', '-c', 'default_permissions="eval"',
                    '-c', codexFilesystem(bin, deny), '-c', 'permissions.eval.network.enabled=false',
                    '--json', '-o', join(logs, `${job.id}.last.txt`), '-C', job.work, prompt];
            }
            console.log(`start ${job.id}`);
            const r = await runOne(cmd, args, job.work, envBase, join(logs, `${job.id}.jsonl`),
                join(logs, `${job.id}.stderr.txt`), limit);
            meta.end = Date.now();
            meta.exitCode = r.code;
            meta.timedOut = r.timedOut;
            writeFileSync(join(logs, `${job.id}.meta.json`), JSON.stringify(meta, null, 2));
            console.log(`done  ${job.id} exit=${r.code}${r.timedOut ? ' TIMEOUT' : ''} ${((meta.end - meta.start) / 60000).toFixed(1)}m`);
        }
    };
    await Promise.all(Array.from({ length: Math.min(parallel, jobs.length) }, worker));
}

// ---------------------------------------------------------------- grade

interface CheckResult { type: string; pass: boolean; detail: string }

function sh(cmd: string, args: string[], cwd: string, timeoutS = 30): { code: number | null; stdout: string; stderr: string; timedOut: boolean } {
    const r = spawnSync(cmd, args, { cwd, encoding: 'utf8', timeout: timeoutS * 1000, maxBuffer: 64 << 20 });
    const timedOut = (r.error as NodeJS.ErrnoException | undefined)?.code === 'ETIMEDOUT';
    return { code: r.status, stdout: r.stdout ?? '', stderr: r.stderr ?? '', timedOut };
}

function normalize(s: string): string {
    return s.split('\n').map((l) => l.replace(/\s+$/, '')).join('\n').replace(/\n+$/, '');
}

function jsonEqual(a: unknown, b: unknown): boolean {
    if (typeof a === 'number' && typeof b === 'number') return Math.abs(a - b) < 1e-6;
    if (Array.isArray(a) && Array.isArray(b)) return a.length === b.length && a.every((x, i) => jsonEqual(x, b[i]));
    if (a && b && typeof a === 'object' && typeof b === 'object') {
        const ka = Object.keys(a).sort(), kb = Object.keys(b).sort();
        return jsonEqual(ka, kb) && ka.every((k) => jsonEqual((a as Record<string, unknown>)[k], (b as Record<string, unknown>)[k]));
    }
    return a === b;
}

function firstDiff(got: string, want: string): string {
    const g = got.split('\n'), w = want.split('\n');
    for (let i = 0; i < Math.max(g.length, w.length); i++) {
        if (g[i] !== w[i]) return `line ${i + 1}: got ${JSON.stringify(g[i] ?? '<missing>')}, want ${JSON.stringify(w[i] ?? '<missing>')}`;
    }
    return '';
}

function testSummary(stdout: string): { ok: boolean; tests: number; passed: number; detail: string } {
    try {
        const j = JSON.parse(stdout);
        const s = j.summary;
        const failing = (j.files ?? []).flatMap((f: { file: string; error?: string; tests?: { name: string; status: string; failures?: { message: string }[]; error?: string }[] }) => [
            ...(f.error ? [`${f.file}: ${String(f.error).split('\n')[0]}`] : []),
            ...(f.tests ?? []).filter((t) => t.status !== 'passed').map((t) => `${t.name}: ${t.status} ${t.error ?? (t.failures ?? []).map((x) => x.message).join('; ')}`.slice(0, 300)),
        ]);
        const ok = s.tests > 0 && s.failed === 0 && s.errors === 0 && s.file_errors === 0 && (s.top_level_failures ?? 0) === 0;
        return { ok, tests: s.tests, passed: s.passed, detail: `${s.passed}/${s.tests} passed${failing.length ? '; ' + failing.slice(0, 4).join(' | ') : ''}` };
    } catch {
        return { ok: false, tests: 0, passed: 0, detail: `could not read petal test --json output: ${stdout.slice(0, 300)}` };
    }
}

// Run a ui app under `petal run --host ui-headless --json`: one JSON record
// per frame, the same trace petal-ui-run writes, so grading needs only the
// petal binary the agents used.
function uiRun(petalDir: string, dir: string, file: string, args: string[], timeoutMs: number) {
    const env = { ...process.env, PATH: `${petalDir}:${process.env.PATH}` };
    return spawnSync(join(petalDir, 'petal'), ['run', '--host', 'ui-headless', file, '--json', ...args],
        { cwd: dir, encoding: 'utf8', env, timeout: timeoutMs, maxBuffer: 256 << 20 });
}

function uiClicks(dir: string, petalDir: string, check: { file: string; clicks: string[]; expect: string[][] }): CheckResult {
    const file = join(dir, check.file);
    if (!existsSync(file)) return { type: 'ui-clicks', pass: false, detail: `${check.file} missing` };
    const probe = uiRun(petalDir, dir, file, ['--frames', '3', '--seed', '1'], 30_000);
    const frames = (probe.stdout ?? '').trim().split('\n').filter(Boolean).map((l) => JSON.parse(l));
    if (probe.status !== 0 || frames.length === 0) {
        const err = frames.find((f) => f.error)?.error ?? probe.stderr;
        return { type: 'ui-clicks', pass: false, detail: `app does not run headless: ${String(err).slice(0, 400)}` };
    }
    const texts = frames[frames.length - 1].commands.filter((c: { op: string }) => c.op === 'text');
    const where: Record<string, [number, number]> = {};
    for (const label of new Set(check.clicks)) {
        const t = texts.find((c: { text: string }) => c.text.trim() === label);
        if (!t) return { type: 'ui-clicks', pass: false, detail: `no text "${label}" drawn on frame 2 (texts: ${texts.map((c: { text: string }) => JSON.stringify(c.text)).join(', ')})` };
        where[label] = [Math.round(t.x + 3), Math.round(t.y + (t.size ?? 14) * 0.5)];
    }
    const events = check.clicks.map((label, k) => ({ at: 3 * (k + 1), click: where[label] }));
    const scenario = join(dir, '.ui-scenario.json');
    writeFileSync(scenario, JSON.stringify({ size: [800, 600], frames: 3 * check.clicks.length + 4, events }));
    const run = uiRun(petalDir, dir, file, ['--scenario', scenario, '--seed', '1'], 60_000);
    const recs = (run.stdout ?? '').trim().split('\n').filter(Boolean).map((l) => JSON.parse(l));
    const problems: string[] = [];
    check.expect.forEach((want, k) => {
        const rec = recs.find((r) => r.frame === 3 * (k + 1) + 2);
        if (!rec) { problems.push(`after click ${k + 1} (${check.clicks[k]}): no frame ${3 * (k + 1) + 2}${recs.at(-1)?.error ? ', error: ' + recs.at(-1).error : ''}`); return; }
        const drawn = rec.commands.filter((c: { op: string }) => c.op === 'text').map((c: { text: string }) => c.text);
        for (const w of want) if (!drawn.some((d: string) => d.includes(w))) problems.push(`after click ${k + 1} (${check.clicks[k]}): want "${w}", drawn ${JSON.stringify(drawn.filter((d: string) => /count|step/i.test(d)))}`);
    });
    return { type: 'ui-clicks', pass: problems.length === 0, detail: problems.length ? problems.slice(0, 3).join('; ') : `all ${check.clicks.length} clicks behaved` };
}

// Drive a ui app through a fixed input scenario, then check the text it drew
// on given frames: every `texts` entry drawn (compared trimmed), no `absent`
// entry drawn.
function uiScenario(dir: string, petalDir: string, check: {
    file: string; scenario: object; expect: { frame: number; texts?: string[]; absent?: string[] }[];
}): CheckResult {
    const file = join(dir, check.file);
    if (!existsSync(file)) return { type: 'ui-scenario', pass: false, detail: `${check.file} missing` };
    const scenario = join(dir, '.ui-scenario.json');
    writeFileSync(scenario, JSON.stringify(check.scenario));
    const run = uiRun(petalDir, dir, file, ['--scenario', scenario, '--seed', '1'], 60_000);
    const recs = (run.stdout ?? '').trim().split('\n').filter(Boolean).map((l) => JSON.parse(l));
    if (recs.length === 0) return { type: 'ui-scenario', pass: false, detail: `app does not run headless: ${run.stderr.trim().slice(0, 400)}` };
    const problems: string[] = [];
    for (const e of check.expect) {
        const rec = recs.find((r) => r.frame === e.frame);
        if (!rec) { problems.push(`no frame ${e.frame}${recs.at(-1)?.error ? ' (error: ' + String(recs.at(-1).error).slice(0, 200) + ')' : ''}`); continue; }
        const drawn: string[] = rec.commands.filter((c: { op: string }) => c.op === 'text').map((c: { text: string }) => c.text.trim());
        for (const t of e.texts ?? []) if (!drawn.includes(t.trim())) problems.push(`frame ${e.frame}: want ${JSON.stringify(t.trim())}, drawn ${JSON.stringify(drawn)}`);
        for (const t of e.absent ?? []) if (drawn.includes(t.trim())) problems.push(`frame ${e.frame}: ${JSON.stringify(t.trim())} should be gone`);
    }
    return { type: 'ui-scenario', pass: problems.length === 0, detail: problems.length ? `${problems.length} problem(s): ${problems.slice(0, 2).join('; ').slice(0, 600)}` : `all ${check.expect.length} frames as expected` };
}

function gradeRun(out: string, id: string, task: string): CheckResult[] {
    const petal = join(out, 'bin', 'petal');
    const src = join(out, 'work', id);
    const dir = join(out, 'grading', id);
    rmSync(dir, { recursive: true, force: true });
    mkdirSync(dir, { recursive: true });
    cpSync(src, dir, { recursive: true });
    const taskDir = join(tasksRoot, task);
    const spec = JSON.parse(readFileSync(join(taskDir, 'grade.json'), 'utf8'));
    const results: CheckResult[] = [];
    for (const c of spec.checks) {
        if (c.type === 'stdout' || c.type === 'stdout-json') {
            if (!existsSync(join(dir, c.file))) { results.push({ type: c.type, pass: false, detail: `${c.file} missing` }); continue; }
            const r = sh(petal, ['run', c.file], join(dir, c.dir ?? '.'), c.timeout_s ?? 30);
            const want = readFileSync(join(taskDir, 'hidden', 'expected.txt'), 'utf8');
            if (r.timedOut) { results.push({ type: c.type, pass: false, detail: `timed out after ${c.timeout_s ?? 30}s` }); continue; }
            if (r.code !== 0) { results.push({ type: c.type, pass: false, detail: `exit ${r.code}: ${r.stderr.trim().split('\n').slice(0, 3).join(' / ').slice(0, 300)}` }); continue; }
            if (c.type === 'stdout') {
                const ok = normalize(r.stdout) === normalize(want);
                results.push({ type: c.type, pass: ok, detail: ok ? 'output matches' : firstDiff(normalize(r.stdout), normalize(want)) });
            } else {
                let ok = false, detail = '';
                try {
                    ok = jsonEqual(JSON.parse(r.stdout.trim()), JSON.parse(want));
                    detail = ok ? 'JSON matches' : `JSON differs: got ${r.stdout.trim().slice(0, 300)}`;
                } catch { detail = `stdout is not one JSON document: ${r.stdout.slice(0, 200)}`; }
                results.push({ type: c.type, pass: ok, detail });
            }
        } else if (c.type === 'hidden-tests') {
            const into = join(dir, c.dir ?? '.');
            if (!existsSync(into)) { results.push({ type: c.type, pass: false, detail: `${c.dir} missing` }); continue; }
            for (const f of c.files) copyFileSync(join(taskDir, 'hidden', f), join(into, f));
            const r = sh(petal, ['test', '--json', ...c.files], into, 120);
            const s = testSummary(r.stdout);
            results.push({ type: c.type, pass: s.ok, detail: s.detail });
        } else if (c.type === 'own-tests') {
            if (!existsSync(join(dir, c.file))) { results.push({ type: c.type, pass: false, detail: `${c.file} missing` }); continue; }
            // The agent's tests may live in the module or in files beside it.
            const hidden = new Set<string>(spec.checks.flatMap((x: { files?: string[] }) => x.files ?? []));
            const files = readdirSync(dir).filter((f) => f.endsWith('.ptl') && !hidden.has(f));
            const r = sh(petal, ['test', '--json', ...files], dir, 120);
            const s = testSummary(r.stdout);
            const ok = s.ok && s.tests >= c.min;
            results.push({ type: c.type, pass: ok, detail: `${s.detail}${s.tests < c.min ? ` (need at least ${c.min})` : ''}` });
        } else if (c.type === 'ui-clicks') {
            results.push(uiClicks(dir, dirname(petal), c));
        } else if (c.type === 'ui-scenario') {
            results.push(uiScenario(dir, dirname(petal), c));
        } else if (c.type === 'stdout-runs') {
            // Run the command the agent wrote in `c.command_file` `c.runs` times
            // and compare everything they printed with expected.txt.
            const cmdFile = join(dir, c.command_file);
            if (!existsSync(cmdFile)) { results.push({ type: c.type, pass: false, detail: `${c.command_file} missing` }); continue; }
            const line = readFileSync(cmdFile, 'utf8').split('\n').map((l) => l.trim()).find((l) => l && !l.startsWith('#')) ?? '';
            const argv = line.replace(/^\$\s*/, '').split(/\s+/);
            if (argv[0] !== 'petal') { results.push({ type: c.type, pass: false, detail: `${c.command_file} does not hold a petal command: ${JSON.stringify(line)}` }); continue; }
            let got = '', failed = '';
            for (let i = 0; i < c.runs && !failed; i++) {
                const r = sh(petal, argv.slice(1), dir, 30);
                if (r.code !== 0) failed = `run ${i + 1} of \`${line}\` exited ${r.code}: ${r.stderr.trim().slice(0, 300)}`;
                got += r.stdout;
            }
            const want = readFileSync(join(taskDir, 'hidden', 'expected.txt'), 'utf8');
            const ok = !failed && normalize(got) === normalize(want);
            results.push({ type: c.type, pass: ok, detail: failed || (ok ? `\`${line}\` ×${c.runs} matches` : `\`${line}\`: ${firstDiff(normalize(got), normalize(want))}`) });
        } else if (c.type === 'file-check') {
            // Files matching a glob-free list must exist; `must_not_match` and
            // `must_match` are regexes over a file's text.
            const problems: string[] = [];
            for (const f of c.exists ?? []) if (!existsSync(join(dir, f))) problems.push(`${f} missing`);
            for (const [f, re] of Object.entries((c.must_match ?? {}) as Record<string, string>)) {
                if (!existsSync(join(dir, f)) || !new RegExp(re, 'm').test(readFileSync(join(dir, f), 'utf8'))) problems.push(`${f} does not match /${re}/`);
            }
            for (const [f, re] of Object.entries((c.must_not_match ?? {}) as Record<string, string>)) {
                if (existsSync(join(dir, f)) && new RegExp(re, 'm').test(readFileSync(join(dir, f), 'utf8'))) problems.push(`${f} matches /${re}/`);
            }
            results.push({ type: c.type, pass: problems.length === 0, detail: problems.join('; ') || 'layout as required' });
        } else {
            throw new Error(`unknown check type ${c.type}`);
        }
    }
    return results;
}

function cmdGrade(out: string): void {
    const logs = join(out, 'logs');
    for (const f of readdirSync(logs).filter((f) => f.endsWith('.meta.json')).sort()) {
        const meta: RunMeta = JSON.parse(readFileSync(join(logs, f), 'utf8'));
        if (meta.skipped) continue;
        const checks = gradeRun(out, meta.id, meta.task);
        writeFileSync(join(logs, `${meta.id}.grade.json`), JSON.stringify(checks, null, 2));
        console.log(`${checks.every((c) => c.pass) ? 'PASS' : 'FAIL'} ${meta.id}  ${checks.map((c) => `${c.type}: ${c.detail}`).join(' | ')}`);
    }
}

// ---------------------------------------------------------------- summary

interface Failure { command: string; output: string }

interface Transcript {
    commands: string[]; failures: Failure[]; toolCalls: number; turns?: number; costUsd?: number;
    inputTokens?: number; outputTokens?: number; finalText?: string;
}

// The tail of a failed command's output, where the error is.
function failure(command: string, output: string): Failure {
    return { command: command.slice(0, 300), output: output.length > 900 ? '…' + output.slice(-900) : output };
}

function readClaude(path: string): Transcript {
    const t: Transcript = { commands: [], failures: [], toolCalls: 0 };
    const byId = new Map<string, string>();
    for (const line of readFileSync(path, 'utf8').split('\n')) {
        if (!line.trim()) continue;
        let e: { type?: string; message?: { content?: { type: string; id?: string; tool_use_id?: string; name?: string; input?: { command?: string }; content?: unknown; is_error?: boolean }[] }; total_cost_usd?: number; num_turns?: number; usage?: Record<string, number>; result?: string };
        try { e = JSON.parse(line); } catch { continue; }
        if (e.type === 'assistant') {
            for (const c of e.message?.content ?? []) {
                if (c.type !== 'tool_use') continue;
                t.toolCalls++;
                if (c.name === 'Bash' && c.input?.command) {
                    t.commands.push(c.input.command);
                    if (c.id) byId.set(c.id, c.input.command);
                }
            }
        } else if (e.type === 'user') {
            for (const c of e.message?.content ?? []) {
                if (c.type !== 'tool_result' || !c.tool_use_id) continue;
                const cmd = byId.get(c.tool_use_id);
                const text = typeof c.content === 'string' ? c.content
                    : Array.isArray(c.content) ? c.content.map((x: { text?: string }) => x.text ?? '').join('') : '';
                if (cmd && /\bpetal\b/.test(cmd) && (c.is_error || text.startsWith('Exit code'))) t.failures.push(failure(cmd, text));
            }
        } else if (e.type === 'result') {
            t.costUsd = e.total_cost_usd;
            t.turns = e.num_turns;
            const u = e.usage ?? {};
            t.inputTokens = (u.input_tokens ?? 0) + (u.cache_read_input_tokens ?? 0) + (u.cache_creation_input_tokens ?? 0);
            t.outputTokens = u.output_tokens;
            t.finalText = e.result;
        }
    }
    return t;
}

function readCodex(path: string): Transcript {
    const t: Transcript = { commands: [], failures: [], toolCalls: 0, inputTokens: 0, outputTokens: 0 };
    for (const line of readFileSync(path, 'utf8').split('\n')) {
        if (!line.trim()) continue;
        let e: { type?: string; item?: { type?: string; command?: string; text?: string; aggregated_output?: string; exit_code?: number | null }; usage?: Record<string, number> };
        try { e = JSON.parse(line); } catch { continue; }
        if (e.type === 'item.completed' && e.item) {
            if (e.item.type === 'command_execution') {
                t.toolCalls++;
                const cmd = e.item.command ?? '';
                t.commands.push(cmd);
                if (/\bpetal\b/.test(cmd) && e.item.exit_code !== 0) t.failures.push(failure(cmd, e.item.aggregated_output ?? ''));
            }
            else if (e.item.type === 'file_change' || e.item.type === 'mcp_tool_call') t.toolCalls++;
            else if (e.item.type === 'agent_message') t.finalText = e.item.text;
        } else if (e.type === 'turn.completed' && e.usage) {
            t.inputTokens! += e.usage.input_tokens ?? 0;
            t.outputTokens! += e.usage.output_tokens ?? 0;
        }
    }
    return t;
}

// The petal subcommands a shell command ran, e.g. "help language-guide", "run", "doc ui".
function petalUses(commands: string[]): string[] {
    const uses: string[] = [];
    for (const c of commands) {
        for (const m of c.matchAll(/(?:^|[\s;&|(`])petal\s+([^\s;&|)`'"]+)(?:\s+([^\s;&|)`'"]+))?/g)) {
            const sub = m[1];
            if (sub === 'help' || sub === 'doc') uses.push(`${sub} ${m[2] ?? ''}`.trim());
            else if (sub.endsWith('.ptl')) uses.push('run');
            else uses.push(sub);
        }
    }
    return uses;
}

function cmdSummary(out: string): void {
    const logs = join(out, 'logs');
    const config = JSON.parse(readFileSync(join(out, 'config.json'), 'utf8'));
    const runs = [];
    for (const f of readdirSync(logs).filter((f) => f.endsWith('.meta.json')).sort()) {
        const meta: RunMeta = JSON.parse(readFileSync(join(logs, f), 'utf8'));
        const gradePath = join(logs, `${meta.id}.grade.json`);
        const checks: CheckResult[] = existsSync(gradePath) ? JSON.parse(readFileSync(gradePath, 'utf8')) : [];
        const log = join(logs, `${meta.id}.jsonl`);
        const tr: Transcript = existsSync(log) ? (meta.agent === 'claude' ? readClaude(log) : readCodex(log)) : { commands: [], failures: [], toolCalls: 0 };
        let feedback = null, feedbackError = null;
        const fb = join(out, 'work', meta.id, 'FEEDBACK.json');
        if (existsSync(fb)) {
            try { feedback = JSON.parse(readFileSync(fb, 'utf8')); } catch (e) { feedbackError = String(e); }
        }
        const uses = petalUses(tr.commands);
        runs.push({
            ...meta,
            minutes: meta.end ? (meta.end - meta.start) / 60000 : null,
            pass: checks.length > 0 && checks.every((c) => c.pass),
            checks,
            toolCalls: tr.toolCalls,
            shellCommands: tr.commands.length,
            petalUses: uses,
            learning: uses.filter((u) => u.startsWith('help') || u.startsWith('doc')),
            failedPetalCommands: tr.failures,
            costUsd: tr.costUsd ?? null,
            inputTokens: tr.inputTokens ?? null,
            outputTokens: tr.outputTokens ?? null,
            feedback, feedbackError,
        });
    }
    writeFileSync(join(out, 'results.json'), JSON.stringify({ config, runs }, null, 2));
    const by = (a: string) => runs.filter((r) => r.agent === a && !r.skipped);
    for (const a of ['claude', 'codex']) {
        const rs = by(a);
        if (rs.length) console.log(`${a}: ${rs.filter((r) => r.pass).length}/${rs.length} passed`);
    }
    console.log(`wrote ${join(out, 'results.json')}`);
}

// ---------------------------------------------------------------- main

const { positional, flags } = parseArgs(process.argv.slice(2));
const [command, dir] = positional;
if (command === 'run') await cmdRun(flags);
else if (command === 'grade' && dir) cmdGrade(resolve(dir));
else if (command === 'summary' && dir) cmdSummary(resolve(dir));
else {
    console.error('usage: node tools/agent-eval.ts run --out <dir> [...] | grade <dir> | summary <dir>');
    process.exit(2);
}

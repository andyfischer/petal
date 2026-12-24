import { execFile, spawnSync } from "child_process";
import { resolve } from "path";

/** Absolute path of the built debug binary (built once in global-setup.ts). */
export const PETAL = resolve(__dirname, "../../cli/target/debug/petal");

/** stdout/stderr/exit-code triple of one CLI invocation. */
export interface CliResult {
  stdout: string;
  stderr: string;
  code: number;
}

/** Where and how to run one CLI invocation. */
export interface CaptureOptions {
  /** The directory to run in — what `-e` code resolves `import ./x` against. */
  cwd?: string;
  /** Variables to set on top of this process's environment (`PETAL_SEED`, …). */
  env?: Record<string, string>;
}

/**
 * Run the built binary with arbitrary arguments, capturing stdout, stderr and
 * the exit code. `input`, when given, is written to the child's stdin (for
 * `--ir -`). For subcommands whose exit code is part of the contract
 * (`ir-equal`, `lint --verify`), and the base of every helper below.
 *
 * Arguments are passed as an argv (no shell), so code snippets need no
 * escaping.
 */
export function petalCapture(args: string[], input?: string, opts: CaptureOptions = {}): CliResult {
  const env = opts.env ? { ...process.env, ...opts.env } : undefined;
  const r = spawnSync(PETAL, args, { encoding: "utf-8", timeout: 10000, input, cwd: opts.cwd, env });
  return {
    stdout: (r.stdout || "").toString(),
    stderr: (r.stderr || "").toString(),
    code: typeof r.status === "number" ? r.status : 1,
  };
}

/**
 * `petalCapture` without blocking the worker: resolves once the child exits.
 * A file with hundreds of back-to-back `spawnSync` calls starves the vitest
 * worker's event loop for minutes, and its RPC to the main process then times
 * out ("Timeout calling onTaskUpdate") even though every test passed. Such
 * files use this, which also lets their tests run concurrently.
 */
export function petalCaptureAsync(args: string[]): Promise<CliResult> {
  return new Promise((resolvePromise) => {
    execFile(PETAL, args, { encoding: "utf-8", timeout: 10000 }, (err, stdout, stderr) => {
      const code = err ? (typeof err.code === "number" ? err.code : 1) : 0;
      resolvePromise({ stdout: stdout ?? "", stderr: stderr ?? "", code });
    });
  });
}

/** Run the binary expecting success; returns trimmed stdout, throws on failure. */
export function petalOk(args: string[], opts: CaptureOptions & { input?: string } = {}): string {
  const r = petalCapture(args, opts.input, opts);
  if (r.code !== 0) {
    throw new Error(`petal ${args.join(" ")} exited ${r.code}: ${r.stderr.trim()}`);
  }
  return r.stdout.trim();
}

/** Run the binary expecting failure; returns trimmed stderr, throws on success. */
export function petalError(args: string[], opts: CaptureOptions = {}): string {
  const r = petalCapture(args, undefined, opts);
  if (r.code === 0) throw new Error("Expected petal to fail but it succeeded");
  return r.stderr.trim();
}

const run = (args: string[], input?: string) => petalOk(args, { input });

export function showIrJson(code: string): any {
  return JSON.parse(run(["show", "ir", "--json", "-e", code]));
}

export function showAstJson(code: string): any {
  return JSON.parse(run(["show", "ast", "--json", "-e", code]));
}

export function showTokensJson(code: string): any {
  return JSON.parse(run(["show", "tokens", "--json", "-e", code]));
}

/** `petal show tokens -e <code>` — the text form, one token per line. */
export function showTokensText(code: string): string {
  return run(["show", "tokens", "-e", code]);
}

/** Map show tokens JSON rows to their kind names. */
export function tokenKinds(tokens: any[]): string[] {
  return tokens.map((t: any) => t.kind);
}

export function showBytecodeJson(code: string): any {
  return JSON.parse(run(["show", "bytecode", "--json", "-e", code]));
}

/** `petal show bytecode -e <code>` (text form), raw stdout. */
export function showBytecodeText(code: string): string {
  return run(["show", "bytecode", "-e", code]);
}

export function runPetal(code: string): string {
  return run(["run", "-e", code]);
}

/** Run a .ptl file, expecting success; returns trimmed stdout. */
export function runPetalFile(path: string): string {
  return run(["run", path]);
}

/** Run a .ptl file that must fail; returns trimmed stderr. */
export function runPetalFileError(path: string): string {
  return petalError(["run", path]);
}

/** `petal lint --json -e <code>`, parsed. */
export function checkJson(code: string): any {
  return JSON.parse(run(["lint", "--single-file", "--json", "-e", code]));
}

/** `petal lint --json <path>`, parsed, tolerating a non-zero exit. */
export function checkFileJson(path: string): any {
  return JSON.parse(petalCapture(["lint", "--single-file", "--json", path]).stdout);
}

// ---------------------------------------------------------------------------
// Dataflow-query helpers. Shared rather than redefined per suite so the cell
// frontier (docs/standard-docs/syntax/var.md, Provenance) is asserted the same way
// everywhere it surfaces.
// ---------------------------------------------------------------------------

/**
 * `petal graph --json [--direction <dir>] [--slice] --term <t>...`, parsed.
 * One result shape for every query:
 * `{direction, targets, target_terms, terms, edges, frontier, complete, minimal}`.
 */
export function graphJson(
  code: string,
  terms: string[],
  direction?: "back" | "forward",
  slice = false
): any {
  const termArgs = terms.flatMap((t) => ["--term", t]);
  const dirArgs = direction ? ["--direction", direction] : [];
  const sliceArgs = slice ? ["--slice"] : [];
  return JSON.parse(run(["graph", "--json", ...dirArgs, ...sliceArgs, ...termArgs, "-e", code]));
}

/** Backward from one term: `terms` are its ancestors, `target_terms[0]` the term. */
export function showProvenanceJson(code: string, term: string): any {
  return graphJson(code, [term]);
}

/** Forward from one term: `terms` are its dependents. */
export function showDependentsJson(code: string, term: string): any {
  return graphJson(code, [term], "forward");
}

/** The slice for `terms`, also when there is only one. */
export function showSliceJson(code: string, terms: string[]): any {
  return graphJson(code, terms, "back", true);
}

/** `petal explain --json --term <term>`, parsed. Runs the program. */
export function explainJson(code: string, term: string): any {
  return JSON.parse(run(["explain", "--json", "--term", term, "-e", code]));
}

/** `petal <cmd> [flags] --term <term>` in text mode, raw stdout. */
export function dataflowText(
  cmd: string,
  code: string,
  terms: string[],
  flags: string[] = []
): string {
  const termArgs = terms.flatMap((t) => ["--term", t]);
  return run([cmd, ...flags, ...termArgs, "-e", code]);
}

/**
 * `petal lint --json -e <code>`, parsed, tolerating a non-zero exit — unlike
 * [`checkJson`], which throws. Use when the failure object *is* the assertion.
 */
export function checkJsonAllowFail(code: string): any {
  return JSON.parse(petalCapture(["lint", "--single-file", "--json", "-e", code]).stdout);
}

/** `petal lint -e <code>` (text mode): capture stdout/stderr/exit code. */
export function checkText(code: string): CliResult {
  return petalCapture(["lint", "--single-file", "-e", code]);
}

/** `petal lint --strict -e <code>`: capture stdout/stderr/exit code. */
export function checkStrict(code: string): CliResult {
  return petalCapture(["lint", "--single-file", "--strict", "-e", code]);
}

/** `petal run -e <code>`: capture both stdout and stderr (expects success). */
export function runWithStderr(code: string): {
  stdout: string;
  stderr: string;
} {
  const { stdout, stderr } = petalCapture(["run", "-e", code]);
  return { stdout, stderr };
}

/** Raw `show ir --json` output as a JSON string (not parsed). */
export function showIrJsonRaw(code: string): string {
  return run(["show", "ir", "--json", "-e", code]);
}

/**
 * `petal lint --json --ir -` on a JSON IR string (IR read from stdin),
 * parsed, tolerating a non-zero exit — the failure object *is* the assertion.
 */
export function checkIrJsonAllowFail(irJson: string): any {
  return JSON.parse(petalCapture(["lint", "--single-file", "--json", "--ir", "-"], irJson).stdout);
}

/** `petal lint --ir -` (text mode) on a JSON IR string read from stdin. */
export function checkIrText(irJson: string): CliResult {
  return petalCapture(["lint", "--single-file", "--ir", "-"], irJson);
}

/** Run a JSON IR string through `petal run --ir -` (IR read from stdin). */
export function runIr(irJson: string): string {
  return run(["run", "--ir", "-"], irJson);
}

/** Run a JSON IR file through `petal run --ir <path>`. */
export function runIrFile(path: string): string {
  return run(["run", "--ir", path]);
}

/** Expect `petal run --ir -` to fail; return its stderr. */
export function runIrError(irJson: string): string {
  const r = petalCapture(["run", "--ir", "-"], irJson);
  if (r.code === 0) throw new Error("Expected petal to fail but it succeeded");
  return r.stderr.trim();
}

/** Run petal code that's expected to fail, return stderr. */
export function runPetalError(code: string): string {
  return petalError(["run", "-e", code]);
}

/** Get only the "user" terms (after builtins) from IR JSON.
 *  Builtin phantom terms are Copy ops with no inputs and a name.
 *  Note: since schema 0.2 empty `inputs` is omitted on the wire. */
export function userTerms(ir: any): any[] {
  return ir.terms.filter(
    (t: any) =>
      !(t.op === "Copy" && (t.inputs ?? []).length === 0 && t.name != null)
  );
}

/** Find a term by name */
export function termByName(ir: any, name: string): any {
  return ir.terms.find((t: any) => t.name === name);
}

/** Find terms by op (string match for simple ops, or object key for complex) */
export function termsByOp(ir: any, op: string): any[] {
  return ir.terms.filter(
    (t: any) => t.op === op || (typeof t.op === "object" && op in t.op)
  );
}

/** Get a term by its id */
export function termById(ir: any, id: number): any {
  return ir.terms.find((t: any) => t.id === id);
}

// ---------------------------------------------------------------------------
// The petal-ui headless driver, for tests that need the real `ui` host.
// ---------------------------------------------------------------------------

/** The headless petal-ui driver (built by global-setup.ts). */
export const UI_RUN = resolve(__dirname, "../../core-sdk/petal-ui-headless/target/debug/petal-ui-run");

/** One frame as the headless driver reports it. */
export interface UiFrame {
  commands: any[];
  error: string | null;
  prints: string[];
}

/**
 * One headless frame of the petal-ui app `file` in `fixtures` (also its
 * module search path), parsed from the driver's JSONL. Throws when the driver
 * fails.
 */
export function runUiApp(fixtures: string, file: string): UiFrame {
  const r = spawnSync(
    UI_RUN,
    [resolve(fixtures, file), "--frames", "1", "--seed", "1", "-I", fixtures],
    { encoding: "utf-8", timeout: 20000 }
  );
  if (r.status !== 0) {
    throw new Error(`petal-ui-run exited ${r.status}: ${r.stderr}`);
  }
  return JSON.parse((r.stdout || "").trim().split("\n")[0]);
}

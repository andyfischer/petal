// Smoke tests for the dev MCP server's ProposeEdit tool (tools/petal-mcp.ts).
// The tool's input → argv mapping lives in tools/petal-mcp-propose.ts so it
// can run here without the MCP SDK; each test builds the argv the tool would
// and runs the built `petal` on it, as the tool does.

import { describe, expect, it } from "vitest";
import { mkdtempSync, writeFileSync } from "fs";
import { tmpdir } from "os";
import { join } from "path";
import { proposeEditArgs, type ProposeInput } from "../../tools/petal-mcp-propose.ts";
import { petalCapture } from "./helpers";

const HELPER = `import io
let gap = tunable(30.0)
fn place(i)
  return 20 + i * gap
end
for i in range(0, 4) do
  push_output(symbol("shapes"), place(i))
end
`;

function propose(input: ProposeInput, code: string): any {
  const built = proposeEditArgs(input);
  if ("error" in built) throw new Error(built.error);
  const file = join(mkdtempSync(join(tmpdir(), "petal-mcp-")), "sketch.ptl");
  writeFileSync(file, code);
  const r = petalCapture([...built.args, file]);
  expect(r.code, r.stderr || r.stdout).toBe(0);
  return JSON.parse(r.stdout);
}

describe("ProposeEdit (MCP)", () => {
  it("v2 solves through a helper function", () => {
    const out = propose(
      { channel: "shapes", emit: 2, engine: "v2", nativeArg: 1, by: 25, explain: true },
      HELPER,
    );
    expect(out.engine).toBe("v2");
    const top = out.alternatives[0];
    expect(top.verified).toBe(true);
    expect(top.changes[0].binding).toBe("gap");
    expect(top.changes[0].new_text).toBe("42.5");
    expect(top.achieved[0]).toBe(105);
    expect(out.candidates.length).toBeGreaterThan(0);
    expect(out.explain.length).toBeGreaterThan(0);
  });

  it("re-asking with allow moves the named literal instead", () => {
    const out = propose(
      { channel: "shapes", emit: 2, arg: 1, to: 105, allow: ["fn:place"] },
      HELPER,
    );
    expect(out.engine).toBe("v2");
    expect(out.alternatives).toHaveLength(1);
    expect(out.alternatives[0].changes[0].function).toBe("place");
  });

  const V1_SKETCH = `import io
let offset = 10
let x = 20
push_output(symbol("shapes"), x + offset)
`;

  it("arg + to with no engine gets v2", () => {
    const out = propose({ channel: "shapes", emit: 0, arg: 1, to: 42 }, V1_SKETCH);
    expect(out.engine).toBe("v2");
    expect(out.alternatives[0].verified).toBe(true);
    expect(out.alternatives.map((a: any) => a.changes[0].binding).slice(0, 2)).toEqual(["x", "offset"]);
  });

  it("policy best_effort gives one answer, split equally between tied literals", () => {
    const out = propose({ channel: "shapes", emit: 0, arg: 1, to: 42, policy: "best_effort" }, V1_SKETCH);
    expect(out.policy).toBe("best_effort");
    expect(out.alternatives).toHaveLength(1);
    const top = out.alternatives[0];
    expect(top.verified).toBe(true);
    const edits = top.changes.map((c: any) => `${c.binding}: ${c.old_text}→${c.new_text}`).sort();
    expect(edits).toEqual(["offset: 10→16", "x: 20→26"]);
  });

  it("engine v1 keeps the legacy answer and shape", () => {
    const out = propose({ channel: "shapes", emit: 0, engine: "v1", arg: 1, to: "42.5" }, V1_SKETCH);
    expect(out.proposals.map((p: any) => p.variable)).toEqual(["x", "offset"]);
  });

  it("builds multi-goal argv across emits", () => {
    const built = proposeEditArgs({
      channel: "shapes",
      emit: 0,
      goals: [
        { arg: 1, to: 3 },
        { emit: 1, arg: 1, to: 5 },
      ],
    });
    expect(built).toEqual({
      args: [
        "propose-edit", "--json",
        "--channel", "shapes", "--emit", "0", "--arg", "1", "--to", "3",
        "--emit", "1", "--arg", "1", "--to", "5",
      ],
    });
  });

  it("rejects malformed goals", () => {
    expect(proposeEditArgs({ channel: "s", emit: 0 })).toHaveProperty("error");
    expect(proposeEditArgs({ channel: "s", emit: 0, arg: 1 })).toHaveProperty("error");
    expect(proposeEditArgs({ channel: "s", emit: 0, arg: 1, nativeArg: 1, to: 1 })).toHaveProperty("error");
  });
});

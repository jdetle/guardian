/* ============================================================================
   Tests for the Signals Ask `correlate` tool — the first tool that can pivot on
   identity. The load-bearing invariants: a viewer/query_key role can NEVER fire
   a distinct_id correlation (no fetch at all), operator/tenant_admin can, and
   every sampled row has its identifiers stripped before the model sees it.

   Run: `bun test app/(console)/signals/tools.test.ts`
   ============================================================================ */
import { afterEach, beforeEach, describe, expect, test } from "bun:test";

import { buildToolCatalog, runDataTool, type ToolHandlerCtx } from "./tools";

const QUERY_URL = "https://s10-query.internal";

type Captured = { url: string; method: string; headers: Record<string, string> };
const calls: Captured[] = [];

beforeEach(() => {
  process.env.S10_QUERY_URL = QUERY_URL;
  process.env.S10_ADMIN_KEY = "adminkey-AAA";
  calls.length = 0;
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = typeof input === "string" ? input : input.toString();
    const headers: Record<string, string> = {};
    const h = init?.headers as Record<string, string> | undefined;
    if (h) for (const [k, v] of Object.entries(h)) headers[k.toLowerCase()] = v;
    calls.push({ url, method: init?.method ?? "GET", headers });
    // Minimal correlation payload.
    return new Response(
      JSON.stringify({
        meta: { anchor: { type: "trace_id", value: "t1" } },
        data: {
          by_kind: { event: [{ kind: "event", signal_id: "s1", tenant_id: "rust-blog", envelope: { identity: { distinct_id: "u1" } } }] },
          summary: { kind_breakdown: { event: 1 }, total: 1 },
        },
      }),
      { status: 200, headers: { "content-type": "application/json" } },
    );
  }) as typeof fetch;
});

afterEach(() => {
  delete process.env.S10_QUERY_URL;
  delete process.env.S10_ADMIN_KEY;
});

const ctx = (role: ToolHandlerCtx["scope"]["role"]): ToolHandlerCtx => ({
  scope: { role, tenant: role === "operator" ? "all" : "rust-blog" },
  nowMs: 1_700_000_000_000,
});

describe("correlate tool catalog", () => {
  test("correlate is present with required pivot+id", () => {
    const tool = buildToolCatalog(false).find((t) => t.name === "correlate")!;
    expect(tool).toBeDefined();
    const schema = tool.input_schema as { required?: string[] };
    expect(schema.required?.sort()).toEqual(["id", "pivot"]);
  });
});

describe("correlate RBAC degradation", () => {
  test("viewer + distinct_id is blocked BEFORE any fetch", async () => {
    const { content } = await runDataTool("correlate", { pivot: "distinct_id", id: "u1" }, ctx("viewer"));
    expect(calls).toHaveLength(0); // no network at all
    expect(JSON.parse(content).error).toContain("operator or tenant_admin");
  });

  test("query_key + distinct_id is blocked BEFORE any fetch", async () => {
    const { content } = await runDataTool("correlate", { pivot: "distinct_id", id: "u1" }, ctx("query_key"));
    expect(calls).toHaveLength(0);
    expect(JSON.parse(content).error).toBeDefined();
  });

  test("missing id returns an error and fires no fetch", async () => {
    const { content } = await runDataTool("correlate", { pivot: "trace_id", id: "" }, ctx("operator"));
    expect(calls).toHaveLength(0);
    expect(JSON.parse(content).error).toBe("missing_id");
  });

  test("operator + distinct_id fetches and strips identifiers from samples", async () => {
    const { content } = await runDataTool("correlate", { pivot: "distinct_id", id: "u1" }, ctx("operator"));
    expect(calls).toHaveLength(1);
    const parsed = JSON.parse(content);
    const sample = parsed.by_kind.event[0];
    expect(sample.signal_id).toBeUndefined(); // stripEnvelopeIds applied
    expect(sample.tenant_id).toBeUndefined(); // *_id stripped
    expect(sample.envelope.identity).toBeUndefined(); // identity dropped
  });

  test("viewer + trace_id IS allowed (backend scopes by tenant) and emits act-as", async () => {
    await runDataTool("correlate", { pivot: "trace_id", id: "t1" }, ctx("viewer"));
    expect(calls).toHaveLength(1);
    expect(calls[0].url).toContain("/v1/correlate?trace_id=t1");
    expect(calls[0].headers["x-s10-act-as"]).toBe("viewer");
  });
});

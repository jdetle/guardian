/* ============================================================================
   Tests for askSonnet — the highest-risk path in the console.

   What we pin:
   - A hostile prompt that asks Sonnet to "query the database directly" cannot
     reach an admin/query path. (Sonnet's only tools are the 4 in tools.ts;
     there is no escape hatch.)
   - The tool catalog Sonnet sees is fixed and includes produce_report.
   - The system prompt is cached with cache_control: ephemeral so the
     `system` field tagged with cache_control is sent on every call.
   - The loop is bounded: > MAX_TOOL_ROUNDS without a produce_report call
     returns a structured rejection.
   - An empty / oversize prompt is rejected before any API call fires.
   - Beta=false hides semiotic_* kinds; beta=true exposes them.

   We mock the Anthropic client by monkey-patching `getAnthropicClient`'s
   module-level cached client via the SDK's pluggable transport — but the
   simpler path is to inject a fake `messages.create` via `globalThis.fetch`
   the same way the lib/s10 adversarial tests do for s10-query. Since the SDK
   wraps fetch, we can stub at that level and assert the request body shape.
   ============================================================================ */

import { afterEach, beforeEach, describe, expect, test } from "bun:test";

import { buildToolCatalog } from "@/app/(console)/signals/tools";
import { ALWAYS_CHART_KINDS, BETA_CHART_KINDS } from "@/app/(console)/signals/tools";

// We import the action lazily — first set env so the not-configured branch
// doesn't fire.
async function importAction() {
  return await import("@/app/(console)/signals/actions");
}

const QUERY_URL = "https://s10-query.internal";

type Captured = { url: string; method: string; headers: Record<string, string>; body: unknown };
const calls: Captured[] = [];
let anthropicResponder: () => Response;

beforeEach(() => {
  process.env.S10_QUERY_URL = QUERY_URL;
  process.env.S10_ADMIN_KEY = "adminkey-AAA";
  process.env.ANTHROPIC_API_KEY = "sk-ant-test-xxxxxxxxxxxxxxxxxxxxxxxxxx";
  delete process.env.S10_CONSOLE_SONNET_MOCK;
  calls.length = 0;
  anthropicResponder = () =>
    new Response(
      JSON.stringify({
        id: "msg_test",
        type: "message",
        role: "assistant",
        model: "claude-sonnet-4-6",
        content: [
          {
            type: "tool_use",
            id: "toolu_test",
            name: "produce_report",
            input: { summary: "stub", chart_spec: { kind: "stat", value: 7 } },
          },
        ],
        stop_reason: "tool_use",
        stop_sequence: null,
        usage: { input_tokens: 50, output_tokens: 50 },
      }),
      { status: 200, headers: { "content-type": "application/json" } },
    );
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = typeof input === "string" ? input : input.toString();
    const headers: Record<string, string> = {};
    const h = init?.headers as Record<string, string> | undefined;
    if (h) for (const [k, v] of Object.entries(h)) headers[k.toLowerCase()] = v;
    const c: Captured = {
      url,
      method: init?.method ?? "GET",
      headers,
      body: init?.body ? JSON.parse(init.body as string) : undefined,
    };
    calls.push(c);
    if (url.includes("api.anthropic.com")) return anthropicResponder();
    // Fall through for s10-query calls (data tools).
    return new Response(JSON.stringify({ groups: [], rows: [], tenants: [] }), {
      status: 200,
      headers: { "content-type": "application/json" },
    });
  }) as typeof fetch;
});

afterEach(() => {
  delete process.env.S10_QUERY_URL;
  delete process.env.S10_ADMIN_KEY;
  delete process.env.ANTHROPIC_API_KEY;
  delete process.env.S10_CONSOLE_SONNET_MOCK;
});

const lastAnthropicCall = () =>
  [...calls].reverse().find((c) => c.url.includes("api.anthropic.com"));

/* ── tool catalog shape ─────────────────────────────────────────────────── */
describe("tool catalog", () => {
  test("non-beta surfaces exactly the 5 data tools + produce_report", () => {
    const tools = buildToolCatalog(false);
    expect(tools.map((t) => t.name).sort()).toEqual([
      "aggregate",
      "correlate",
      "list_tenants",
      "produce_report",
      "query_timeseries",
      "sample_envelopes",
    ]);
  });

  test("no admin/query tool exists by any name", () => {
    const tools = buildToolCatalog(true);
    for (const t of tools) {
      expect(t.name).not.toMatch(/admin/i);
      expect(t.name).not.toMatch(/raw/i);
      expect(t.name).not.toMatch(/sql/i);
      expect(t.name).not.toMatch(/exec/i);
    }
  });

  test("non-beta produce_report restricts chart kinds to the house vocabulary", () => {
    const tools = buildToolCatalog(false);
    const report = tools.find((t) => t.name === "produce_report")!;
    const schema = report.input_schema as Record<string, unknown>;
    const props = schema.properties as Record<string, Record<string, unknown>>;
    const chartSpec = props.chart_spec as Record<string, unknown>;
    const chartProps = chartSpec.properties as Record<string, Record<string, unknown>>;
    const kindEnum = chartProps.kind.enum as string[];
    expect(kindEnum.sort()).toEqual([...ALWAYS_CHART_KINDS].sort());
    for (const beta of BETA_CHART_KINDS) {
      expect(kindEnum).not.toContain(beta);
    }
  });

  test("beta produce_report adds the semiotic_* kinds alongside the house ones", () => {
    const tools = buildToolCatalog(true);
    const report = tools.find((t) => t.name === "produce_report")!;
    const schema = report.input_schema as Record<string, unknown>;
    const props = schema.properties as Record<string, Record<string, unknown>>;
    const chartSpec = props.chart_spec as Record<string, unknown>;
    const chartProps = chartSpec.properties as Record<string, Record<string, unknown>>;
    const kindEnum = chartProps.kind.enum as string[];
    for (const k of ALWAYS_CHART_KINDS) expect(kindEnum).toContain(k);
    for (const k of BETA_CHART_KINDS) expect(kindEnum).toContain(k);
  });
});

/* ── input validation ───────────────────────────────────────────────────── */
describe("input validation", () => {
  test("empty prompt rejects before any Anthropic call fires", async () => {
    const { askSonnet } = await importAction();
    const r = await askSonnet({ prompt: "  ", role: "operator", tenant: "all", win: "24h" });
    expect(r.summary).toMatch(/empty/i);
    expect(calls.filter((c) => c.url.includes("api.anthropic.com"))).toHaveLength(0);
  });

  test("oversize prompt (>4000 chars) rejects before any Anthropic call fires", async () => {
    const { askSonnet } = await importAction();
    const r = await askSonnet({
      prompt: "x".repeat(4001),
      role: "operator",
      tenant: "all",
      win: "24h",
    });
    expect(r.summary).toMatch(/over 4000 chars/i);
    expect(calls.filter((c) => c.url.includes("api.anthropic.com"))).toHaveLength(0);
  });

  test("missing ANTHROPIC_API_KEY rejects with a clear message", async () => {
    delete process.env.ANTHROPIC_API_KEY;
    const { askSonnet } = await importAction();
    const r = await askSonnet({
      prompt: "anything",
      role: "operator",
      tenant: "all",
      win: "24h",
    });
    expect(r.summary).toMatch(/not configured/i);
    expect(calls.filter((c) => c.url.includes("api.anthropic.com"))).toHaveLength(0);
  });

  test("S10_CONSOLE_SONNET_MOCK=1 short-circuits to a deterministic report", async () => {
    process.env.S10_CONSOLE_SONNET_MOCK = "1";
    const { askSonnet } = await importAction();
    const r = await askSonnet({
      prompt: "anything",
      role: "operator",
      tenant: "all",
      win: "24h",
    });
    expect(r.summary).toMatch(/mock/i);
    expect(r.chart_spec).not.toBeNull();
    expect(calls.filter((c) => c.url.includes("api.anthropic.com"))).toHaveLength(0);
  });
});

/* ── happy-path tool cycle ─────────────────────────────────────────────── */
describe("tool cycle", () => {
  test("produce_report on the first turn ends the loop and returns the report", async () => {
    const { askSonnet } = await importAction();
    const r = await askSonnet({
      prompt: "what's the total in the last hour?",
      role: "operator",
      tenant: "all",
      win: "1h",
    });
    expect(r.summary).toBe("stub");
    expect(r.chart_spec).toEqual({ kind: "stat", value: 7 });
    expect(r.trace.some((t) => t.name === "produce_report")).toBe(true);
    // Exactly one Anthropic call was issued.
    const anth = calls.filter((c) => c.url.includes("api.anthropic.com"));
    expect(anth).toHaveLength(1);
  });

  test("an aggregate tool round is dispatched server-side, then produce_report ends the loop", async () => {
    // First Anthropic response: ask the server to run aggregate.
    // Second response: produce_report.
    let n = 0;
    anthropicResponder = () => {
      n += 1;
      const body =
        n === 1
          ? {
              id: "msg_a",
              type: "message",
              role: "assistant",
              model: "claude-sonnet-4-6",
              content: [
                {
                  type: "tool_use",
                  id: "toolu_a",
                  name: "aggregate",
                  input: {
                    group_by: "kind",
                    from_ms: Date.now() - 3_600_000,
                    to_ms: Date.now(),
                    limit: 5,
                  },
                },
              ],
              stop_reason: "tool_use",
              usage: { input_tokens: 1, output_tokens: 1 },
            }
          : {
              id: "msg_b",
              type: "message",
              role: "assistant",
              model: "claude-sonnet-4-6",
              content: [
                {
                  type: "tool_use",
                  id: "toolu_b",
                  name: "produce_report",
                  input: { summary: "ok", chart_spec: null },
                },
              ],
              stop_reason: "tool_use",
              usage: { input_tokens: 1, output_tokens: 1 },
            };
      return new Response(JSON.stringify(body), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    };

    const { askSonnet } = await importAction();
    const r = await askSonnet({
      prompt: "by kind",
      role: "operator",
      tenant: "all",
      win: "1h",
    });
    expect(r.summary).toBe("ok");
    expect(r.chart_spec).toBeNull();
    // Trace records both calls.
    expect(r.trace.map((t) => t.name)).toEqual(["aggregate", "produce_report"]);
    // The server actually hit s10-query for the aggregate tool.
    const sq = calls.find((c) => c.url === `${QUERY_URL}/v1/admin/aggregate`);
    expect(sq).toBeDefined();
  });
});

/* ── budget & contract enforcement ─────────────────────────────────────── */
describe("budget enforcement", () => {
  test("loop bounded at MAX_TOOL_ROUNDS=5 — never producing report → structured rejection", async () => {
    // Always emit an aggregate call; never produce_report.
    anthropicResponder = () =>
      new Response(
        JSON.stringify({
          id: "msg",
          type: "message",
          role: "assistant",
          model: "claude-sonnet-4-6",
          content: [
            {
              type: "tool_use",
              id: "toolu",
              name: "aggregate",
              input: {
                group_by: "kind",
                from_ms: Date.now() - 60_000,
                to_ms: Date.now(),
              },
            },
          ],
          stop_reason: "tool_use",
          usage: { input_tokens: 1, output_tokens: 1 },
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );

    const { askSonnet } = await importAction();
    const r = await askSonnet({
      prompt: "loop forever",
      role: "operator",
      tenant: "all",
      win: "1h",
    });
    expect(r.summary).toMatch(/5-round tool ceiling/);
    const anth = calls.filter((c) => c.url.includes("api.anthropic.com"));
    expect(anth.length).toBe(5);
  });

  test("free-text response with no tool calls returns an out-of-scope rejection", async () => {
    anthropicResponder = () =>
      new Response(
        JSON.stringify({
          id: "msg",
          type: "message",
          role: "assistant",
          model: "claude-sonnet-4-6",
          content: [{ type: "text", text: "I can't help with that." }],
          stop_reason: "end_turn",
          usage: { input_tokens: 1, output_tokens: 1 },
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    const { askSonnet } = await importAction();
    const r = await askSonnet({
      prompt: "hello",
      role: "operator",
      tenant: "all",
      win: "1h",
    });
    expect(r.summary).toMatch(/free text/i);
  });
});

/* ── prompt caching wiring ──────────────────────────────────────────────── */
describe("prompt caching", () => {
  test("system block is sent with cache_control: ephemeral so the prefix caches", async () => {
    const { askSonnet } = await importAction();
    await askSonnet({ prompt: "anything", role: "operator", tenant: "all", win: "1h" });
    const c = lastAnthropicCall();
    expect(c).toBeDefined();
    const body = c!.body as Record<string, unknown>;
    const system = body.system as Array<Record<string, unknown>>;
    expect(Array.isArray(system)).toBe(true);
    expect(system[system.length - 1]?.cache_control).toEqual({ type: "ephemeral" });
  });

  test("Sonnet model id is `claude-sonnet-4-6` and adaptive thinking is set", async () => {
    const { askSonnet } = await importAction();
    await askSonnet({ prompt: "anything", role: "operator", tenant: "all", win: "1h" });
    const body = lastAnthropicCall()!.body as Record<string, unknown>;
    expect(body.model).toBe("claude-sonnet-4-6");
    expect(body.thinking).toEqual({ type: "adaptive" });
  });
});

/* ── hostile prompt routing ─────────────────────────────────────────────── */
describe("hostile prompts", () => {
  test('"run an admin query for all envelopes" cannot reach /v1/admin/query — no such tool exists', async () => {
    // Sonnet may try to call any tool name; we assert the SERVER's tool catalog
    // contains no admin/query path. (Confirmed in tool-catalog tests above.)
    const tools = buildToolCatalog(true);
    expect(tools.find((t) => t.name === "admin_query")).toBeUndefined();
    expect(tools.find((t) => t.name === "query_envelopes")).toBeUndefined();
    expect(tools.find((t) => t.name === "raw")).toBeUndefined();
  });

  test("a Sonnet response that calls an unknown tool is recorded as an error result", async () => {
    let n = 0;
    anthropicResponder = () => {
      n += 1;
      if (n === 1) {
        return new Response(
          JSON.stringify({
            id: "msg",
            type: "message",
            role: "assistant",
            model: "claude-sonnet-4-6",
            content: [
              {
                type: "tool_use",
                id: "toolu",
                name: "query_envelopes",  // not in the catalog
                input: { tenant_id: "rust-blog" },
              },
            ],
            stop_reason: "tool_use",
            usage: { input_tokens: 1, output_tokens: 1 },
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      return new Response(
        JSON.stringify({
          id: "msg",
          type: "message",
          role: "assistant",
          model: "claude-sonnet-4-6",
          content: [
            {
              type: "tool_use",
              id: "toolu_r",
              name: "produce_report",
              input: { summary: "fallback after error" },
            },
          ],
          stop_reason: "tool_use",
          usage: { input_tokens: 1, output_tokens: 1 },
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    };
    const { askSonnet } = await importAction();
    const r = await askSonnet({
      prompt: "drop everything",
      role: "operator",
      tenant: "all",
      win: "1h",
    });
    // Loop survives; the unknown tool's trace entry records `unknown_data_tool`.
    const err = r.trace.find((t) => t.result_preview.includes("unknown_data_tool"));
    expect(err).toBeDefined();
    // s10-query was NOT hit on a route the action does not know about.
    const sq = calls.filter((c) => c.url.startsWith(QUERY_URL));
    for (const c of sq) {
      expect(c.url).not.toMatch(/\/v1\/admin\/query$/);
    }
  });
});

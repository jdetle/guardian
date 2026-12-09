/* ============================================================================
   Security tests for the Ask server action (runAsk).

   The Ask surface is the highest-risk path in the console: it is the only place
   user-typed text reaches a server action that holds the Operator admin key.
   The invariant: free text NEVER becomes an arbitrary admin query. runAsk must
   accept ONLY a fixed whitelist of template ids, derive every query field
   server-side, and treat the caller-supplied role as downgrade-only.

   Run: `bun test "app/(console)/ask/actions.test.ts"`
   ============================================================================ */
import { afterEach, beforeEach, describe, expect, test } from "bun:test";

import { runAsk } from "@/app/(console)/ask/actions";
import { ASK_TEMPLATES, type AskTemplateId } from "@/app/(console)/ask/templates";

const QUERY_URL = "https://s10-query.internal";

type Captured = { url: string; method: string; headers: Record<string, string>; body: unknown };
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
    const body = init?.body ? JSON.parse(init.body as string) : undefined;
    calls.push({ url, method: init?.method ?? "GET", headers, body });
    if (url.includes("/v1/admin/query")) {
      return new Response(
        JSON.stringify({
          rows: [
            { tenant_id: "rust-blog", kind: "event", ingested_at_ms: 1 },
            { tenant_id: "rust-blog", kind: "bug", ingested_at_ms: 2 },
          ],
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    }
    // Aggregate / timeseries: self-tenant subtraction gets an empty breakdown.
    const isSelf =
      body && typeof body === "object" && (body as { tenant_id?: string }).tenant_id === "s10-console";
    return new Response(JSON.stringify({ groups: isSelf ? [] : [{ key: "event", count: 4 }], rows: [] }), {
      status: 200,
      headers: { "content-type": "application/json" },
    });
  }) as typeof fetch;
});

afterEach(() => {
  delete process.env.S10_QUERY_URL;
  delete process.env.S10_ADMIN_KEY;
});

const last = () => calls[calls.length - 1];

describe("runAsk — whitelist gating", () => {
  test("every advertised template id resolves to a chart result", async () => {
    for (const tpl of ASK_TEMPLATES) {
      const traceId = "needsTrace" in tpl && tpl.needsTrace ? "tr-whitelist-test" : undefined;
      const r = await runAsk({
        templateId: tpl.id,
        win: "24h",
        tenant: "all",
        role: "operator",
        traceId,
      });
      expect(r.chart).toBe(tpl.chart);
    }
  });

  test("an unknown template id is rejected — free text never runs", async () => {
    const hostile = "'; SELECT * FROM signals --" as unknown as AskTemplateId;
    expect(runAsk({ templateId: hostile, win: "24h", tenant: "all", role: "operator" })).rejects.toThrow(
      "unknown_template",
    );
    expect(calls).toHaveLength(0); // nothing ever hit the network
  });

  test("empty / arbitrary string template id is rejected before any fetch", async () => {
    expect(runAsk({ templateId: "" as AskTemplateId, win: "24h", tenant: "all", role: "operator" })).rejects.toThrow(
      "unknown_template",
    );
    expect(calls).toHaveLength(0);
  });

  test("only by_trace uses admin/query — and only with server-side trace filter", async () => {
    for (const tpl of ASK_TEMPLATES) {
      calls.length = 0;
      const traceId = "needsTrace" in tpl && tpl.needsTrace ? "tr-locked" : undefined;
      await runAsk({ templateId: tpl.id, win: "24h", tenant: "all", role: "operator", traceId });
      for (const c of calls) {
        if (tpl.id === "by_trace") {
          expect(c.url).toContain("/v1/admin/query");
          expect((c.body as Record<string, unknown>).attribute_filters).toEqual({
            "trace_context.trace_id": "tr-locked",
          });
        } else {
          expect(c.url).not.toContain("/v1/admin/query");
          expect(c.url).toMatch(/\/v1\/admin\/aggregate$/);
        }
      }
    }
  });
});

describe("runAsk — role/tenant are downgrade-only and re-validated", () => {
  test("a bogus role is coerced to operator (cannot inject a fake role)", async () => {
    await runAsk({ templateId: "by_kind", win: "24h", tenant: "all", role: "superadmin" as never });
    // operator → no act-as header leaks out
    expect(last().headers["x-s10-act-as"]).toBeUndefined();
  });

  test("viewer role downgrades the underlying fetch (act-as: viewer)", async () => {
    await runAsk({ templateId: "by_kind", win: "24h", tenant: "rust-blog", role: "viewer" });
    expect(last().headers["x-s10-act-as"]).toBe("viewer");
    expect(last().headers["x-s10-act-as-tenant"]).toBe("rust-blog");
  });

  test("window is derived server-side; a bogus win falls back to 24h range", async () => {
    await runAsk({ templateId: "volume", win: ";rm -rf /", tenant: "all", role: "operator" });
    const body = last().body as Record<string, number>;
    // 24h default → ~24h span; assert it is a sane positive window, not attacker-controlled
    expect(body.to_ms - body.from_ms).toBe(24 * 3_600_000);
  });

  test("by_category sends group_by=category (not a category filter)", async () => {
    await runAsk({ templateId: "by_category", win: "24h", tenant: "all", role: "operator" });
    const body = last().body as Record<string, unknown>;
    expect(body.group_by).toBe("category");
    expect(body).not.toHaveProperty("category");
  });

  test("total sums the kind buckets into a single stat", async () => {
    const r = await runAsk({ templateId: "total", win: "24h", tenant: "all", role: "operator" });
    expect(r).toEqual({ chart: "stat", value: 4 });
  });
});

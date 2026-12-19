/* ============================================================================
   Adversarial tests for lib/s10.ts — hostile / malformed inputs, RBAC leakage,
   non-2xx upstreams, and injection-safety of the request builder.

   The threat model: the console holds a single Operator admin key. A bug that
   (a) leaks the key into a URL, (b) forgets an act-as downgrade header, or
   (c) interpolates an attacker-controlled tenant/name into the request path
   would all be privilege/SSRF problems. These tests pin the behaviour that
   prevents them.

   Run: `bun test lib/s10.adversarial.test.ts`
   ============================================================================ */
import { afterEach, beforeEach, describe, expect, test } from "bun:test";

import {
  aggregateEnvelopes,
  fetchCorrelation,
  fetchLlmCost,
  evalTile,
  fetchTrace,
  health,
  listTenants,
  queryEnvelopes,
  type Scope,
} from "@/lib/s10";

const QUERY_URL = "https://s10-query.internal";

type Captured = { url: string; method: string; headers: Record<string, string>; body: unknown };
const calls: Captured[] = [];
let responder: (c: Captured) => Response | Promise<Response>;

function jsonResponse(value: unknown, status = 200): Response {
  return new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });
}

beforeEach(() => {
  process.env.S10_QUERY_URL = QUERY_URL;
  process.env.S10_ADMIN_KEY = "adminkey-AAA,adminkey-BBB";
  calls.length = 0;
  responder = () => jsonResponse({ rows: [], groups: [], tenants: [] });
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = typeof input === "string" ? input : input.toString();
    const headers: Record<string, string> = {};
    const h = init?.headers as Record<string, string> | undefined;
    if (h) for (const [k, v] of Object.entries(h)) headers[k.toLowerCase()] = v;
    const c: Captured = { url, method: init?.method ?? "GET", headers, body: init?.body ? JSON.parse(init.body as string) : undefined };
    calls.push(c);
    return responder(c);
  }) as typeof fetch;
});

afterEach(() => {
  delete process.env.S10_QUERY_URL;
  delete process.env.S10_ADMIN_KEY;
});

const last = () => calls[calls.length - 1];

/* ── non-2xx upstreams surface, never silently succeed ───────────────────── */
describe("error propagation", () => {
  test("503 from /v1/admin/query throws with status + truncated detail", async () => {
    responder = () => new Response("upstream_unavailable", { status: 503 });
    let err: unknown;
    try {
      await queryEnvelopes({}, { role: "operator", tenant: "all" });
    } catch (e) {
      err = e;
    }
    expect(err).toBeInstanceOf(Error);
    expect((err as Error).message).toContain("503");
    expect((err as Error).message).toContain("/v1/admin/query");
    expect((err as Error).message).toContain("upstream_unavailable");
  });

  test("403 act_as_escalation from a tampered downgrade throws (not swallowed)", async () => {
    // Mirrors handlers.rs apply_act_as → FORBIDDEN {error:"act_as_escalation"}
    responder = () => jsonResponse({ error: "act_as_escalation" }, 403);
    expect(queryEnvelopes({}, { role: "viewer", tenant: "rust-blog" })).rejects.toThrow("403");
  });

  test("detail longer than 200 chars is truncated in the thrown message", async () => {
    const huge = "x".repeat(5000);
    responder = () => new Response(huge, { status: 500 });
    let msg = "";
    try {
      await aggregateEnvelopes({}, "kind", { role: "operator", tenant: "all" });
    } catch (e) {
      msg = (e as Error).message;
    }
    // message = `s10-query /path → 500 ` + first 200 chars
    expect(msg).toContain("500");
    expect(msg.length).toBeLessThan(260);
  });

  test("health NEVER throws — a dead DB collapses to 'unreachable'", async () => {
    responder = () => {
      throw new Error("ECONNREFUSED");
    };
    expect(await health()).toEqual({ status: "unreachable", db: "unreachable" });
  });

  test("health on a 500 also collapses to 'unreachable'", async () => {
    responder = () => new Response("boom", { status: 500 });
    expect(await health()).toEqual({ status: "unreachable", db: "unreachable" });
  });
});

/* ── injection / SSRF safety ─────────────────────────────────────────────── */
describe("injection safety", () => {
  test("a hostile tenant value is carried in the JSON body, never the URL", async () => {
    const hostile = 'rust-blog"; DROP TABLE signals;--';
    await queryEnvelopes({ tenantId: hostile }, { role: "operator", tenant: "all" });
    const c = last();
    expect(c.url).toBe(`${QUERY_URL}/v1/admin/query`); // path is constant
    expect((c.body as Record<string, unknown>).tenant_id).toBe(hostile); // verbatim in body
  });

  test("path-traversal in a name filter does not escape the endpoint path", async () => {
    await queryEnvelopes({ name: "../../v1/admin/tenants" }, { role: "operator", tenant: "all" });
    expect(last().url).toBe(`${QUERY_URL}/v1/admin/query`);
    expect((last().body as Record<string, unknown>).name).toBe("../../v1/admin/tenants");
  });

  test("CRLF in a tenant value cannot inject a request line into the path", async () => {
    const crlf = "rust-blog\r\nX-Injected: 1";
    await queryEnvelopes({ tenantId: crlf }, { role: "operator", tenant: "all" });
    expect(last().url).toBe(`${QUERY_URL}/v1/admin/query`);
    expect((last().body as Record<string, unknown>).tenant_id).toBe(crlf);
  });

  test("admin key is never placed in a URL (no GET-query key leak)", async () => {
    await listTenants({ role: "operator", tenant: "all" });
    expect(last().url).not.toContain("adminkey");
    expect(last().headers["authorization"]).toBe("Bearer adminkey-AAA");
  });
});

/* ── RBAC: a downgraded scope must always carry its act-as header ────────── */
describe("RBAC header invariants", () => {
  test("every non-operator role emits an x-s10-act-as header", async () => {
    for (const role of ["tenant_admin", "viewer", "query_key"] as const) {
      calls.length = 0;
      await queryEnvelopes({}, { role, tenant: "rust-blog" } as Scope);
      expect(last().headers["x-s10-act-as"]).toBeDefined();
    }
  });

  test("operator NEVER emits an act-as header (full privilege is the default)", async () => {
    await queryEnvelopes({}, { role: "operator", tenant: "rust-blog" });
    // even with a concrete tenant, operator stays headerless — scoping is via body
    expect(last().headers["x-s10-act-as"]).toBeUndefined();
    expect(last().headers["x-s10-act-as-tenant"]).toBeUndefined();
    expect((last().body as Record<string, unknown>).tenant_id).toBe("rust-blog");
  });

  test("malformed group counts (missing fields) are passed through, not crashed on", async () => {
    responder = () => jsonResponse({ groups: [{ key: "event" }, { count: 3 }, {}] });
    // includeSelf avoids the self-subtraction pass so we test raw pass-through.
    const groups = await aggregateEnvelopes({}, "kind", {
      role: "operator",
      tenant: "all",
      includeSelf: true,
    });
    expect(groups).toHaveLength(3); // client is a thin pass-through; UI guards shape
  });
});

/* ── LLM cost / trace / correlate — new endpoints ────────────────────────── */
describe("fetchLlmCost", () => {
  const okRollup = () =>
    jsonResponse({ data: { dimension: "model", rows: [], totals: { calls: 0, total_tokens: 0, cost_usd: 0 } } });

  test("admin key never appears in the URL; query carries window params", async () => {
    responder = okRollup;
    await fetchLlmCost({ fromMs: 1000, toMs: 2000 }, { role: "operator", tenant: "all" });
    expect(last().url).toContain("/v1/llm/cost?");
    expect(last().url).not.toContain("adminkey");
    expect(last().url).toContain("from_ms=1000");
    expect(last().headers["authorization"]).toBe("Bearer adminkey-AAA");
  });

  test("non-operator scope pins tenant_id and emits act-as", async () => {
    responder = okRollup;
    await fetchLlmCost({ fromMs: 1, toMs: 2 }, { role: "tenant_admin", tenant: "rust-blog" });
    expect(last().url).toContain("tenant_id=rust-blog");
    expect(last().headers["x-s10-act-as"]).toBe("tenant_admin");
  });
});

describe("fetchTrace", () => {
  test("hostile trace id is URL-encoded and stays under /v1/trace/", async () => {
    responder = () => jsonResponse({ data: { nodes: [] } });
    const hostile = "../../v1/admin/tenants?x=1";
    await fetchTrace(hostile, { role: "operator", tenant: "all" });
    expect(last().url).toBe(`${QUERY_URL}/v1/trace/${encodeURIComponent(hostile)}`);
    expect(last().url).not.toContain("/v1/admin/tenants");
  });

  test("foreign-tenant spans are dropped for a non-operator, kept for operator", async () => {
    responder = () =>
      jsonResponse({
        data: {
          nodes: [
            { kind: "span", tenant_id: "rust-blog", ingested_at_ms: 1 },
            { kind: "span", tenant_id: "other-tenant", ingested_at_ms: 2 },
            { kind: "span", ingested_at_ms: 3 },
          ],
        },
      });
    const asViewer = await fetchTrace("t1", { role: "viewer", tenant: "rust-blog" });
    expect(asViewer).toHaveLength(1);
    expect(asViewer[0].tenant_id).toBe("rust-blog");
    const asOperator = await fetchTrace("t1", { role: "operator", tenant: "all" });
    expect(asOperator).toHaveLength(3);
  });
});

describe("fetchCorrelation", () => {
  const okPivot = () =>
    jsonResponse({ meta: { anchor: { type: "trace_id", value: "t1" } }, data: { by_kind: {}, summary: { kind_breakdown: {}, total: 0 } } });

  test("hostile anchor id is URL-encoded into the query string, never the path", async () => {
    responder = okPivot;
    const hostile = "t1/../../admin";
    await fetchCorrelation({ pivot: "trace_id", id: hostile }, { role: "operator", tenant: "all" });
    expect(last().url.startsWith(`${QUERY_URL}/v1/correlate?`)).toBe(true);
    expect(last().url).toContain(`trace_id=${encodeURIComponent(hostile)}`);
    expect(last().url).not.toContain("/admin");
  });

  test("non-operator scope pins tenant_id and emits act-as", async () => {
    responder = okPivot;
    await fetchCorrelation({ pivot: "trace_id", id: "t1" }, { role: "viewer", tenant: "rust-blog" });
    expect(last().url).toContain("tenant_id=rust-blog");
    expect(last().headers["x-s10-act-as"]).toBe("viewer");
  });
});

/* ── anonymized rows (viewer redaction) survive the client unchanged ─────── */
describe("redacted-row handling", () => {
  test("viewer anonymized rows (no signal_id/envelope) parse without error", async () => {
    responder = () =>
      jsonResponse({
        rows: [
          { tenant_id: "rust-blog", kind: "page", ingested_at_ms: 10, anonymized: true, route: "/u/:id" },
        ],
      });
    const rows = await queryEnvelopes({}, { role: "viewer", tenant: "rust-blog" });
    expect(rows[0].anonymized).toBe(true);
    expect(rows[0].signal_id).toBeUndefined();
    expect(rows[0].envelope).toBeUndefined();
    expect(rows[0].route).toBe("/u/:id");
  });
});

test("eval summary distinguishes missing data, outage and the full window", async () => {
  const load = () => evalTile({ fromMs: 1, toMs: 2 }, { role: "tenant_admin", tenant: "rust-blog" });
  responder = () => jsonResponse({ passed: 250, failed: 50, unscored: 20, errors: 0 });
  expect(await load()).toMatchObject({ value: "83.3%", detail: expect.stringContaining("93.8% coverage") });
  expect(calls[0].url).toContain("tenant=rust-blog");
  responder = () => jsonResponse({ passed: 0, failed: 0, unscored: 0, errors: 0 });
  expect((await load()).value).toBe("—");
  responder = () => jsonResponse({}, 503);
  expect((await load()).value).toBe("Unavailable");
});

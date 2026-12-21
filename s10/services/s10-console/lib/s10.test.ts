/* ============================================================================
   Integration + adversarial tests for the s10-query client (lib/s10.ts).

   These are "integration" in the sense that they exercise the full request-
   construction → fetch → response-parsing path against a faithful in-memory
   model of every s10-query endpoint the console consumes, asserting the exact
   wire contract (path, method, auth + act-as headers, body shape, status-code
   handling) that the real Rust service in services/s10/s10-query enforces.

   Run: `bun test lib/s10.test.ts`  (from services/s10-console)
   ============================================================================ */
import { afterEach, beforeEach, describe, expect, test } from "bun:test";

import {
  aggregateEnvelopes,
  breakdown,
  fetchAdminLogs,
  fetchTimeseries,
  health,
  listRejections,
  listScrubEvents,
  listTenants,
  queryEnvelopes,
  type Scope,
} from "@/lib/s10";

const QUERY_URL = "https://s10-query.internal";

type Captured = {
  url: string;
  method: string;
  headers: Record<string, string>;
  body: unknown;
};

const calls: Captured[] = [];
// Receives the parsed request body so a mock can branch on it (e.g. answer the
// self-tenant subtraction query differently from the cross-tenant query).
let nextResponse: (body?: Record<string, unknown>) => Promise<Response> | Response;

function jsonResponse(value: unknown, status = 200): Response {
  return new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function textResponse(text: string, status: number): Response {
  return new Response(text, { status });
}

beforeEach(() => {
  // env.ts reads lazily, so setting these per-test is enough.
  process.env.S10_QUERY_URL = QUERY_URL + "/"; // trailing slash trimmed by env.ts
  // comma-separated; only the first token, trimmed, is used.
  process.env.S10_ADMIN_KEY = " adminkey-AAA , adminkey-BBB ";

  calls.length = 0;
  nextResponse = () => jsonResponse({});

  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = typeof input === "string" ? input : input.toString();
    const headers: Record<string, string> = {};
    const h = init?.headers as Record<string, string> | undefined;
    if (h) for (const [k, v] of Object.entries(h)) headers[k.toLowerCase()] = v;
    const body = init?.body ? JSON.parse(init.body as string) : undefined;
    calls.push({ url, method: init?.method ?? "GET", headers, body });
    return nextResponse(body);
  }) as typeof fetch;
});

afterEach(() => {
  delete process.env.S10_QUERY_URL;
  delete process.env.S10_ADMIN_KEY;
});

const last = () => calls[calls.length - 1];

/* ── operator: cross-tenant, no act-as headers ───────────────────────────── */
describe("queryEnvelopes — operator", () => {
  test("posts to /v1/admin/query with bearer auth and NO act-as headers", async () => {
    nextResponse = () => jsonResponse({ rows: [{ tenant_id: "rust-blog", kind: "event", ingested_at_ms: 1 }] });

    const scope: Scope = { role: "operator", tenant: "all" };
    const rows = await queryEnvelopes({ fromMs: 100, toMs: 200, limit: 25 }, scope);

    const c = last();
    expect(c.url).toBe(`${QUERY_URL}/v1/admin/query`);
    expect(c.method).toBe("POST");
    expect(c.headers["content-type"]).toBe("application/json");
    expect(c.headers["authorization"]).toBe("Bearer adminkey-AAA"); // first token, trimmed
    expect(c.headers["x-s10-act-as"]).toBeUndefined();
    expect(c.headers["x-s10-act-as-tenant"]).toBeUndefined();
    // tenant "all" → tenant_id omitted (cross-tenant)
    expect((c.body as Record<string, unknown>).tenant_id).toBeUndefined();
    expect(c.body).toMatchObject({ from_ms: 100, to_ms: 200, limit: 25 });
    expect(rows).toHaveLength(1);
  });

  test("default limit is 100 when unspecified", async () => {
    nextResponse = () => jsonResponse({ rows: [] });
    await queryEnvelopes({}, { role: "operator", tenant: "all" });
    expect((last().body as Record<string, unknown>).limit).toBe(100);
  });

  test("forwards attribute_filters for correlation queries", async () => {
    nextResponse = () => jsonResponse({ rows: [] });
    await queryEnvelopes(
      { attributeFilters: { "trace_context.trace_id": "tr-abc" } },
      { role: "operator", tenant: "all" },
    );
    expect((last().body as Record<string, unknown>).attribute_filters).toEqual({
      "trace_context.trace_id": "tr-abc",
    });
  });

  test("undefined scope behaves like operator (no act-as, no tenant)", async () => {
    nextResponse = () => jsonResponse({ rows: [] });
    await queryEnvelopes({ kind: "bug" });
    const c = last();
    expect(c.headers["x-s10-act-as"]).toBeUndefined();
    expect((c.body as Record<string, unknown>).tenant_id).toBeUndefined();
  });

  test("drops self-tenant (s10-console) rows from cross-tenant results by default", async () => {
    nextResponse = () =>
      jsonResponse({
        rows: [
          { tenant_id: "rust-blog", kind: "event", ingested_at_ms: 1 },
          { tenant_id: "s10-console", kind: "bug", ingested_at_ms: 2 },
        ],
      });
    const rows = await queryEnvelopes({}, { role: "operator", tenant: "all" });
    expect(rows.map((r) => r.tenant_id)).toEqual(["rust-blog"]);
  });

  test("includeSelf keeps self-tenant rows", async () => {
    nextResponse = () =>
      jsonResponse({
        rows: [
          { tenant_id: "rust-blog", kind: "event", ingested_at_ms: 1 },
          { tenant_id: "s10-console", kind: "bug", ingested_at_ms: 2 },
        ],
      });
    const rows = await queryEnvelopes({}, { role: "operator", tenant: "all", includeSelf: true });
    expect(rows.map((r) => r.tenant_id)).toEqual(["rust-blog", "s10-console"]);
  });

  test("a self-tenant view (explicit) is not filtered", async () => {
    nextResponse = () =>
      jsonResponse({ rows: [{ tenant_id: "s10-console", kind: "bug", ingested_at_ms: 2 }] });
    const rows = await queryEnvelopes({}, { role: "operator", tenant: "s10-console" });
    expect(rows).toHaveLength(1);
  });
});

/* ── downgraded roles: act-as headers ────────────────────────────────────── */
describe("queryEnvelopes — act-as downgrade", () => {
  test("tenant_admin sends x-s10-act-as + tenant header and scopes body", async () => {
    nextResponse = () => jsonResponse({ rows: [] });
    await queryEnvelopes({}, { role: "tenant_admin", tenant: "rust-blog" });
    const c = last();
    expect(c.headers["x-s10-act-as"]).toBe("tenant_admin");
    expect(c.headers["x-s10-act-as-tenant"]).toBe("rust-blog");
    expect((c.body as Record<string, unknown>).tenant_id).toBe("rust-blog");
  });

  test("viewer sends x-s10-act-as: viewer", async () => {
    nextResponse = () => jsonResponse({ rows: [] });
    await queryEnvelopes({}, { role: "viewer", tenant: "rust-blog" });
    expect(last().headers["x-s10-act-as"]).toBe("viewer");
  });

  test("query_key maps to the server-side viewer act-as role", async () => {
    nextResponse = () => jsonResponse({ rows: [] });
    await queryEnvelopes({}, { role: "query_key", tenant: "rust-blog" });
    // query_key is NOT a server role; it must downgrade to viewer for fetching.
    expect(last().headers["x-s10-act-as"]).toBe("viewer");
  });

  test("non-operator with tenant 'all' omits the act-as-tenant header", async () => {
    nextResponse = () => jsonResponse({ rows: [] });
    await queryEnvelopes({}, { role: "viewer", tenant: "all" });
    const c = last();
    expect(c.headers["x-s10-act-as"]).toBe("viewer");
    expect(c.headers["x-s10-act-as-tenant"]).toBeUndefined();
  });

  test("explicit filter tenantId overrides scope tenant in the body", async () => {
    nextResponse = () => jsonResponse({ rows: [] });
    await queryEnvelopes({ tenantId: "other-tenant" }, { role: "operator", tenant: "all" });
    expect((last().body as Record<string, unknown>).tenant_id).toBe("other-tenant");
  });
});

/* ── aggregate / timeseries ──────────────────────────────────────────────── */
describe("aggregateEnvelopes", () => {
  test("posts to /v1/admin/aggregate with group_by and parses groups", async () => {
    // self-tenant has no contribution here, so the subtraction is a no-op.
    nextResponse = (b) =>
      jsonResponse(
        b?.tenant_id === "s10-console"
          ? { groups: [] }
          : { groups: [{ key: "event", count: 9 }, { key: "bug", count: 2 }] },
      );
    const groups = await aggregateEnvelopes({ fromMs: 1, toMs: 2 }, "kind", { role: "operator", tenant: "all" });
    expect(calls[0].url).toBe(`${QUERY_URL}/v1/admin/aggregate`);
    expect((calls[0].body as Record<string, unknown>).group_by).toBe("kind");
    expect(groups).toEqual([{ key: "event", count: 9 }, { key: "bug", count: 2 }]);
  });

  test("subtracts the self-tenant (s10-console) contribution from each bucket by default", async () => {
    // cross-tenant totals include self; self breakdown is queried and removed.
    nextResponse = (b) =>
      jsonResponse(
        b?.tenant_id === "s10-console"
          ? { groups: [{ key: "event", count: 4 }, { key: "page", count: 5 }] }
          : { groups: [{ key: "event", count: 9 }, { key: "page", count: 5 }, { key: "bug", count: 2 }] },
      );
    const groups = await aggregateEnvelopes({ fromMs: 1, toMs: 2 }, "kind", { role: "operator", tenant: "all" });
    // page drops to zero (fully self) and is removed; event nets to 5.
    expect(groups).toEqual([{ key: "event", count: 5 }, { key: "bug", count: 2 }]);
    // two calls: cross-tenant, then the self-only breakdown.
    expect(calls).toHaveLength(2);
    expect((calls[1].body as Record<string, unknown>).tenant_id).toBe("s10-console");
  });

  test("group_by tenant drops the self bucket instead of subtracting", async () => {
    nextResponse = () =>
      jsonResponse({ groups: [{ key: "rust-blog", count: 9 }, { key: "s10-console", count: 7 }] });
    const groups = await aggregateEnvelopes({}, "tenant", { role: "operator", tenant: "all" });
    expect(groups).toEqual([{ key: "rust-blog", count: 9 }]);
    expect(calls).toHaveLength(1); // no second self query needed for tenant grouping
  });

  test("includeSelf keeps the self contribution and makes no extra query", async () => {
    nextResponse = () =>
      jsonResponse({ groups: [{ key: "event", count: 9 }, { key: "bug", count: 2 }] });
    const groups = await aggregateEnvelopes({}, "kind", {
      role: "operator",
      tenant: "all",
      includeSelf: true,
    });
    expect(groups).toEqual([{ key: "event", count: 9 }, { key: "bug", count: 2 }]);
    expect(calls).toHaveLength(1);
  });

  test("category group_by is sent as group_by (not as a filter)", async () => {
    nextResponse = () => jsonResponse({ groups: [] });
    await aggregateEnvelopes({}, "category", { role: "operator", tenant: "all" });
    const body = last().body as Record<string, unknown>;
    expect(body.group_by).toBe("category");
    expect(body).not.toHaveProperty("category"); // category is group_by-only server-side
  });

  test("reportOnly is sent as report_only, and only when asked for", async () => {
    nextResponse = () => jsonResponse({ groups: [] });
    const scope = { role: "operator" as const, tenant: "acme" };
    await aggregateEnvelopes({ kind: "event", reportOnly: true }, "name", scope);
    expect((last().body as Record<string, unknown>).report_only).toBe(true);
    await aggregateEnvelopes({ kind: "event" }, "name", scope);
    expect(last().body).not.toHaveProperty("report_only");
  });
});

describe("fetchTimeseries", () => {
  test("daily bucket: gap-fills zeros across the aligned range and sorts ascending", async () => {
    const day = 86_400_000;
    const d0 = Date.UTC(2026, 0, 1); // 2026-01-01
    const d2 = Date.UTC(2026, 0, 3); // 2026-01-03
    // aggregate returns count-ordered, sparse buckets (missing 2026-01-02)
    nextResponse = (b) =>
      jsonResponse(
        b?.tenant_id === "s10-console"
          ? { groups: [] }
          : { groups: [{ key: "2026-01-03", count: 7 }, { key: "2026-01-01", count: 3 }] },
      );

    const points = await fetchTimeseries({ fromMs: d0, toMs: d2, bucket: "day" }, { role: "operator", tenant: "all" });

    expect(calls[0].url).toBe(`${QUERY_URL}/v1/admin/aggregate`);
    expect((calls[0].body as Record<string, unknown>).group_by).toBe("day");
    expect(points).toEqual([
      { t: d0, count: 3 },
      { t: d0 + day, count: 0 }, // gap-filled
      { t: d0 + 2 * day, count: 7 },
    ]);
  });

  test("hourly bucket parses ISO keys and forwards the kind filter", async () => {
    const h = 3_600_000;
    const t0 = Date.UTC(2026, 0, 1, 0);
    const t1 = Date.UTC(2026, 0, 1, 1);
    nextResponse = (b) =>
      jsonResponse(
        b?.tenant_id === "s10-console"
          ? { groups: [] }
          : { groups: [{ key: new Date(t1).toISOString(), count: 5 }] },
      );
    const points = await fetchTimeseries(
      { fromMs: t0, toMs: t1, bucket: "hour", kind: "bug" },
      { role: "operator", tenant: "all" },
    );
    expect((calls[0].body as Record<string, unknown>).kind).toBe("bug");
    expect((calls[0].body as Record<string, unknown>).group_by).toBe("hour");
    expect(points).toEqual([
      { t: t0, count: 0 },
      { t: t0 + h, count: 5 },
    ]);
  });

  test("requests a 1000-row cap so the chart sees the full window", async () => {
    nextResponse = () => jsonResponse({ groups: [] });
    await fetchTimeseries({ fromMs: 0, toMs: 0, bucket: "day" }, { role: "operator", tenant: "all" });
    expect((last().body as Record<string, unknown>).limit).toBe(1000);
  });
});

/* ── GET admin endpoints ─────────────────────────────────────────────────── */
describe("listTenants / listRejections / listScrubEvents", () => {
  test("listTenants GETs /v1/admin/tenants and unwraps tenants", async () => {
    nextResponse = () =>
      jsonResponse({ tenants: [{ tenant_id: "rust-blog", count: 4, first_seen_ms: 1, last_seen_ms: 2 }] });
    const t = await listTenants({ role: "operator", tenant: "all" });
    expect(last().url).toBe(`${QUERY_URL}/v1/admin/tenants`);
    expect(last().method).toBe("GET");
    expect(t).toHaveLength(1);
  });

  test("listRejections uses ?limit and operator auth (no act-as)", async () => {
    nextResponse = () => jsonResponse({ rejections: [] });
    await listRejections(200);
    const c = last();
    expect(c.url).toBe(`${QUERY_URL}/v1/admin/rejections?limit=200`);
    expect(c.headers["authorization"]).toBe("Bearer adminkey-AAA");
    expect(c.headers["x-s10-act-as"]).toBeUndefined();
  });

  test("listScrubEvents uses ?limit and unwraps scrub_events", async () => {
    nextResponse = () => jsonResponse({ scrub_events: [{ tenant_id: "x", kind: "log", signal_id: "s", rule_label: "email", hits: 1, occurred_at_ms: 1 }] });
    const ev = await listScrubEvents(50);
    expect(last().url).toBe(`${QUERY_URL}/v1/admin/scrub-events?limit=50`);
    expect(ev).toHaveLength(1);
  });
});

/* ── breakdown ───────────────────────────────────────────────────────────── */
describe("breakdown", () => {
  test("GETs /v1/breakdown with kind/dim/window and pins tenant from scope", async () => {
    nextResponse = () =>
      jsonResponse({
        shape: "categorical",
        meta: { tenant: "rust-blog" },
        data: { dimension: "context.pathname", rows: [{ key: "/posts/a", count: 12 }] },
      });
    const rows = await breakdown(
      { kind: "page", dim: "context.pathname", fromMs: 100, toMs: 200, limit: 12 },
      { role: "operator", tenant: "rust-blog" },
    );
    const c = last();
    const url = new URL(c.url);
    expect(url.pathname).toBe("/v1/breakdown");
    expect(c.method).toBe("GET");
    expect(c.headers["authorization"]).toBe("Bearer adminkey-AAA");
    expect(url.searchParams.get("kind")).toBe("page");
    expect(url.searchParams.get("dim")).toBe("context.pathname");
    expect(url.searchParams.get("from_ms")).toBe("100");
    expect(url.searchParams.get("to_ms")).toBe("200");
    expect(url.searchParams.get("limit")).toBe("12");
    // operator pinned to a concrete tenant → tenant_id travels as a query param.
    expect(url.searchParams.get("tenant_id")).toBe("rust-blog");
    expect(rows).toEqual([{ key: "/posts/a", count: 12 }]);
  });

  test("default limit is 25 and an empty rows payload returns []", async () => {
    nextResponse = () => jsonResponse({ data: { dimension: "context.referrer", rows: [] } });
    const rows = await breakdown(
      { kind: "page", dim: "context.referrer", fromMs: 0, toMs: 1 },
      { role: "tenant_admin", tenant: "rust-blog" },
    );
    const url = new URL(last().url);
    expect(url.searchParams.get("limit")).toBe("25");
    // scoped role sends the act-as downgrade headers.
    expect(last().headers["x-s10-act-as"]).toBe("tenant_admin");
    expect(last().headers["x-s10-act-as-tenant"]).toBe("rust-blog");
    expect(rows).toEqual([]);
  });

  test("measure=uniques is forwarded for exact distinct-visitor counts", async () => {
    nextResponse = () =>
      jsonResponse({ data: { dimension: "context.pathname", rows: [{ key: "/", count: 7 }] } });
    const rows = await breakdown(
      { kind: "page", dim: "context.pathname", measure: "uniques", fromMs: 0, toMs: 1 },
      { role: "operator", tenant: "rust-blog" },
    );
    expect(new URL(last().url).searchParams.get("measure")).toBe("uniques");
    expect(rows).toEqual([{ key: "/", count: 7 }]);
  });

  test("measure is omitted by default (events)", async () => {
    nextResponse = () => jsonResponse({ data: { dimension: "kind", rows: [] } });
    await breakdown(
      { kind: "page", dim: "kind", fromMs: 0, toMs: 1 },
      { role: "operator", tenant: "rust-blog" },
    );
    expect(new URL(last().url).searchParams.has("measure")).toBe(false);
  });

  test("a tenant 'all' scope omits tenant_id (caller must guard this case)", async () => {
    nextResponse = () => jsonResponse({ data: { dimension: "context.pathname", rows: [] } });
    await breakdown(
      { kind: "page", dim: "context.pathname", fromMs: 0, toMs: 1 },
      { role: "operator", tenant: "all" },
    );
    expect(new URL(last().url).searchParams.has("tenant_id")).toBe(false);
  });
});

/* ── health ──────────────────────────────────────────────────────────────── */
describe("health", () => {
  test("returns parsed status/db on success", async () => {
    nextResponse = () => jsonResponse({ status: "ok", db: "ok" });
    expect(await health()).toEqual({ status: "ok", db: "ok" });
    expect(last().url).toBe(`${QUERY_URL}/health`);
  });
});

/* ── fetchAdminLogs ──────────────────────────────────────────────────────── */
describe("fetchAdminLogs", () => {
  test("POSTs the curated query to /v1/admin/logs with operator auth", async () => {
    nextResponse = () =>
      jsonResponse({
        query_id: "container_app_stdout",
        workspace_id: "ws-deadbeef",
        row_count: 2,
        rows: [
          { time: "2026-06-01T10:00:00Z", service: "ca-s10-query", message: "GET /health 200" },
          { time: "2026-06-01T10:00:01Z", service: "ca-s10-ingest", message: "accepted 1 envelope" },
        ],
      });
    const r = await fetchAdminLogs({ query_id: "container_app_stdout", hours: 1, limit: 5 });
    const c = last();
    expect(c.url).toBe(`${QUERY_URL}/v1/admin/logs`);
    expect(c.method).toBe("POST");
    expect(c.headers["authorization"]).toBe("Bearer adminkey-AAA");
    // act-as is not set when fetchAdminLogs is called from the operator path
    expect(c.headers["x-s10-act-as"]).toBeUndefined();
    expect(c.body).toEqual({ query_id: "container_app_stdout", hours: 1, limit: 5 });
    expect(r.rows).toHaveLength(2);
  });

  test("`no_log_source` (404) collapses to an empty result, not a throw", async () => {
    nextResponse = () => jsonResponse({ error: "no_log_source" }, 404);
    const r = await fetchAdminLogs({ query_id: "activity_log_errors" });
    expect(r.rows).toEqual([]);
    expect(r.row_count).toBe(0);
    expect(r.workspace_id).toBe("");
  });

  test("other errors still throw with the upstream status in the message", async () => {
    nextResponse = () => new Response("upstream_down", { status: 502 });
    let caught: unknown;
    try {
      await fetchAdminLogs({ query_id: "container_app_errors" });
    } catch (e) {
      caught = e;
    }
    expect(caught).toBeInstanceOf(Error);
    expect((caught as Error).message).toContain("502");
  });

  test("passes through service filter + hours + limit verbatim in body", async () => {
    nextResponse = () =>
      jsonResponse({ query_id: "container_app_errors", workspace_id: "ws", row_count: 0, rows: [] });
    await fetchAdminLogs({
      query_id: "container_app_errors",
      hours: 168,
      service: "ca-s10-query",
      limit: 999,
    });
    expect(last().body).toEqual({
      query_id: "container_app_errors",
      hours: 168,
      service: "ca-s10-query",
      limit: 999,
    });
  });
});

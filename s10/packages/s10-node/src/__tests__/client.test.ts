import { gunzipSync } from "node:zlib";

import { afterEach, beforeEach, describe, expect, test } from "bun:test";

import { createS10Node } from "../index";

type FetchCapture = {
  url: string;
  method: string;
  headers: Record<string, string>;
  body: ArrayBuffer;
};

let captures: FetchCapture[] = [];

function resetFetch(): void {
  captures = [];
}

async function mockFetch(
  url: string | URL,
  init?: RequestInit,
): Promise<Response> {
  let buf: ArrayBuffer;
  const raw = init?.body;
  if (raw === undefined || raw === null) {
    buf = new ArrayBuffer(0);
  } else if (typeof raw === "string") {
    buf = new TextEncoder().encode(raw).buffer;
  } else if (raw instanceof ArrayBuffer) {
    buf = raw;
  } else if (ArrayBuffer.isView(raw)) {
    const view = raw as ArrayBufferView;
    buf = view.buffer.slice(
      view.byteOffset,
      view.byteOffset + view.byteLength,
    );
  } else {
    buf = await new Response(raw).arrayBuffer();
  }

  captures.push({
    url: typeof url === "string" ? url : url.href,
    method: init?.method ?? "GET",
    headers: Object.fromEntries(
      new Headers(init?.headers ?? {}).entries(),
    ) as Record<string, string>,
    body: buf,
  });

  return new Response(null, { status: 202 });
}

beforeEach(() => {
  resetFetch();
  globalThis.fetch = mockFetch as typeof fetch;
});

afterEach(() => {
  captures = [];
});

function makeClient(
  overrides: Partial<Parameters<typeof createS10Node>[0]> = {},
) {
  return createS10Node({
    ingestUrl: "http://mock-s10:9999",
    key: "s10_ingest_test_abc123",
    flushIntervalMs: 0,
    batchSize: 10,
    ...overrides,
  });
}

describe("createS10Node", () => {
  test("posts NDJSON to /v2/envelopes with bearer auth", async () => {
    const client = makeClient();
    client.event("server_job", { ok: true });
    await client.flush();

    expect(captures).toHaveLength(1);
    const { url, method, headers } = captures[0];
    expect(url).toBe("http://mock-s10:9999/v2/envelopes");
    expect(method).toBe("POST");
    expect(headers.authorization).toBe("Bearer s10_ingest_test_abc123");
    expect(headers["content-type"]).toBe("application/x-ndjson");

    const enc = headers["content-encoding"];
    let text: string;
    if (enc === "gzip") {
      text = gunzipSync(Buffer.from(captures[0].body)).toString("utf8");
    } else {
      text = new TextDecoder().decode(captures[0].body);
    }

    const lines = text.trim().split("\n");
    expect(lines.length).toBe(1);
    const row = JSON.parse(lines[0]) as Record<string, unknown>;
    expect(row.kind).toBe("event");
    expect(row.name).toBe("server_job");
    expect(row.identity).toMatchObject({
      anonymous_id: expect.any(String),
      session_id: expect.any(String),
    });

    client.destroy();
  });

  test("auto-flushes when batch fills", async () => {
    const client = makeClient({ batchSize: 3 });

    client.event("a");
    client.event("b");
    expect(captures).toHaveLength(0);

    client.event("c");
    await Bun.sleep(50);

    expect(captures.length).toBeGreaterThanOrEqual(1);

    client.destroy();
  });

  test("metric() emits kind=metric envelope with measurements", async () => {
    const client = makeClient();
    client.metric("runtime.heartbeat", { rss_mb: 142, uptime_s: 30 }, { host: "test" });
    await client.flush();

    expect(captures).toHaveLength(1);
    const { body, headers } = captures[0];
    const text =
      headers["content-encoding"] === "gzip"
        ? gunzipSync(Buffer.from(body)).toString("utf8")
        : new TextDecoder().decode(body);
    const row = JSON.parse(text.trim()) as Record<string, unknown>;
    expect(row.kind).toBe("metric");
    expect(row.name).toBe("runtime.heartbeat");
    expect(row.measurements).toEqual({ rss_mb: 142, uptime_s: 30 });
    expect(row.attributes).toMatchObject({ host: "test" });

    client.destroy();
  });

  test("metric() drops non-finite values and skips empty measurement sets", () => {
    const client = makeClient();
    client.metric("noisy", { ok: 1, bad: Number.NaN, worse: Infinity });
    expect(client.queueSize()).toBe(1);
    const [env] = client.peekQueue();
    expect(env.measurements).toEqual({ ok: 1 });

    client.metric("empty", { bad: Number.NaN });
    expect(client.queueSize()).toBe(1); // nothing new enqueued

    client.destroy();
  });

  test("bug() emits kind=bug envelope with category=error", async () => {
    const client = makeClient();
    client.bug(new Error("server exploded"));
    await client.flush();

    expect(captures).toHaveLength(1);
    const { body, headers } = captures[0];

    const enc = headers["content-encoding"];
    let text: string;
    if (enc === "gzip") {
      text = gunzipSync(Buffer.from(body)).toString("utf8");
    } else {
      text = new TextDecoder().decode(body);
    }

    const lines = text.trim().split("\n");
    expect(lines.length).toBe(1);
    const row = JSON.parse(lines[0]) as Record<string, unknown>;
    expect(row.kind).toBe("bug");
    expect(row.category).toBe("error");
    expect(row.name).toBe("server exploded");

    client.destroy();
  });

  test("B1: bug() snapshots breadcrumbs from prior events", async () => {
    const client = makeClient({ batchSize: 100 });
    client.event("db_query");
    client.event("cache_miss");
    client.page("dashboard");
    client.bug(new Error("handler crashed"));
    await client.flush();

    expect(captures).toHaveLength(1);
    const { body, headers } = captures[0];
    const enc = headers["content-encoding"];
    const text =
      enc === "gzip"
        ? gunzipSync(Buffer.from(body)).toString("utf8")
        : new TextDecoder().decode(body);

    const rows = text
      .trim()
      .split("\n")
      .map((l) => JSON.parse(l) as Record<string, unknown>);
    const bugRow = rows.find((r) => r.kind === "bug");
    expect(bugRow).toBeDefined();
    const breadcrumbs = (bugRow!.bug as Record<string, unknown>)
      .breadcrumbs as Array<Record<string, unknown>>;
    expect(breadcrumbs.length).toBe(3);
    expect(breadcrumbs[0].kind).toBe("event");
    expect(breadcrumbs[0].name).toBe("db_query");

    client.destroy();
  });

  test("B2: breadcrumb ring buffer caps at default limit of 20", async () => {
    const client = makeClient({ batchSize: 100 });
    for (let i = 0; i < 25; i++) {
      client.event(`evt_${i}`);
    }
    client.bug(new Error("overflow"));
    await client.flush();

    expect(captures).toHaveLength(1);
    const { body, headers } = captures[0];
    const enc = headers["content-encoding"];
    const text =
      enc === "gzip"
        ? gunzipSync(Buffer.from(body)).toString("utf8")
        : new TextDecoder().decode(body);

    const rows = text
      .trim()
      .split("\n")
      .map((l) => JSON.parse(l) as Record<string, unknown>);
    const bugRow = rows.find((r) => r.kind === "bug");
    expect(bugRow).toBeDefined();
    const breadcrumbs = (bugRow!.bug as Record<string, unknown>)
      .breadcrumbs as Array<Record<string, unknown>>;
    expect(breadcrumbs.length).toBe(20);
    expect(breadcrumbs[breadcrumbs.length - 1].name).toBe("evt_24");

    client.destroy();
  });

  test("B3: breadcrumbs never include kind=bug entries", async () => {
    const client = makeClient({ batchSize: 100 });
    client.event("normal");
    client.bug(new Error("first"));
    client.bug(new Error("second"));
    await client.flush();

    const { body, headers } = captures[0];
    const enc = headers["content-encoding"];
    const text =
      enc === "gzip"
        ? gunzipSync(Buffer.from(body)).toString("utf8")
        : new TextDecoder().decode(body);

    const rows = text
      .trim()
      .split("\n")
      .map((l) => JSON.parse(l) as Record<string, unknown>);
    for (const row of rows.filter((r) => r.kind === "bug")) {
      const breadcrumbs = (row.bug as Record<string, unknown>)
        .breadcrumbs as Array<Record<string, unknown>>;
      for (const crumb of breadcrumbs) {
        expect(crumb.kind).not.toBe("bug");
      }
    }

    client.destroy();
  });

  test("B4: bug() before any events yields empty breadcrumbs array", async () => {
    const client = makeClient({ batchSize: 100 });
    client.bug(new Error("cold start"));
    await client.flush();

    expect(captures).toHaveLength(1);
    const { body, headers } = captures[0];
    const enc = headers["content-encoding"];
    const text =
      enc === "gzip"
        ? gunzipSync(Buffer.from(body)).toString("utf8")
        : new TextDecoder().decode(body);

    const rows = text
      .trim()
      .split("\n")
      .map((l) => JSON.parse(l) as Record<string, unknown>);
    const bugRow = rows.find((r) => r.kind === "bug");
    expect(bugRow).toBeDefined();
    const breadcrumbs = (bugRow!.bug as Record<string, unknown>)
      .breadcrumbs as unknown[];
    expect(Array.isArray(breadcrumbs)).toBe(true);
    expect(breadcrumbs.length).toBe(0);

    client.destroy();
  });
});

// ── Helper: decode a capture ──────────────────────────────────────────────────

function decodeCapture(capture: FetchCapture): Array<Record<string, unknown>> {
  const enc = capture.headers["content-encoding"];
  const text =
    enc === "gzip"
      ? gunzipSync(Buffer.from(capture.body)).toString("utf8")
      : new TextDecoder().decode(capture.body);
  return text
    .trim()
    .split("\n")
    .map((l) => JSON.parse(l) as Record<string, unknown>);
}

describe("createRequestScope", () => {
  test("Scope-S1: scope breadcrumbs are isolated from parent breadcrumbs", async () => {
    const parent = makeClient({ batchSize: 100 });
    const scope = parent.createRequestScope();

    // 3 events on scope, 3 events on parent (interleaved)
    scope.event("scope_a");
    parent.event("parent_x");
    scope.event("scope_b");
    parent.event("parent_y");
    scope.event("scope_c");
    parent.event("parent_z");

    scope.bug(new Error("scope error"));
    await scope.flush();

    expect(captures).toHaveLength(1);
    const rows = decodeCapture(captures[0]);
    const bugRow = rows.find((r) => r.kind === "bug");
    expect(bugRow).toBeDefined();
    const breadcrumbs = (bugRow!.bug as Record<string, unknown>)
      .breadcrumbs as Array<Record<string, unknown>>;

    expect(breadcrumbs.length).toBe(3);
    expect(breadcrumbs.map((b) => b.name)).toEqual([
      "scope_a",
      "scope_b",
      "scope_c",
    ]);
    // Parent events must not appear
    for (const crumb of breadcrumbs) {
      expect(crumb.name as string).not.toMatch(/^parent_/);
    }

    scope.destroy();
    parent.destroy();
  });

  test("Scope-S2: sibling scopes don't contaminate each other", async () => {
    const parent = makeClient({ batchSize: 100 });
    const scopeA = parent.createRequestScope();
    const scopeB = parent.createRequestScope();

    scopeA.event("a_one");
    scopeB.event("b_one");
    scopeA.event("a_two");
    scopeB.event("b_two");

    scopeA.bug(new Error("err A"));
    await scopeA.flush();

    expect(captures).toHaveLength(1);
    const rowsA = decodeCapture(captures[0]);
    const bugA = rowsA.find((r) => r.kind === "bug");
    expect(bugA).toBeDefined();
    const crumbsA = (bugA!.bug as Record<string, unknown>)
      .breadcrumbs as Array<Record<string, unknown>>;
    expect(crumbsA.map((b) => b.name)).toEqual(["a_one", "a_two"]);
    for (const crumb of crumbsA) {
      expect(crumb.name as string).not.toMatch(/^b_/);
    }

    resetFetch();

    scopeB.bug(new Error("err B"));
    await scopeB.flush();

    expect(captures).toHaveLength(1);
    const rowsB = decodeCapture(captures[0]);
    const bugB = rowsB.find((r) => r.kind === "bug");
    expect(bugB).toBeDefined();
    const crumbsB = (bugB!.bug as Record<string, unknown>)
      .breadcrumbs as Array<Record<string, unknown>>;
    expect(crumbsB.map((b) => b.name)).toEqual(["b_one", "b_two"]);
    for (const crumb of crumbsB) {
      expect(crumb.name as string).not.toMatch(/^a_/);
    }

    scopeA.destroy();
    scopeB.destroy();
    parent.destroy();
  });

  test("Scope-S3: traceId is stamped on every envelope as trace_context.trace_id", async () => {
    const parent = makeClient({ batchSize: 100 });
    const scope = parent.createRequestScope("abc123");

    scope.event("traced_event");
    await scope.flush();

    expect(captures).toHaveLength(1);
    const rows = decodeCapture(captures[0]);
    expect(rows.length).toBe(1);
    const row = rows[0];
    expect((row.trace_context as Record<string, unknown>).trace_id).toBe(
      "abc123",
    );

    scope.destroy();
    parent.destroy();
  });

  test("Scope-S4: scope does not auto-flush without explicit flush()", async () => {
    const parent = makeClient({ flushIntervalMs: 50, batchSize: 100 });
    const scope = parent.createRequestScope();

    scope.event("no_auto_flush");
    // Wait longer than the parent's flush interval — scope must NOT flush on its own
    await Bun.sleep(150);

    expect(captures).toHaveLength(0);
    expect(scope.queueSize()).toBe(1);

    // Explicit flush works
    await scope.flush();
    expect(captures).toHaveLength(1);

    scope.destroy();
    parent.destroy();
  });
});

test("a burst shares one in-flight request and flush waits for the final partial batch", async () => {
  const client = makeClient({ batchSize: 16 });
  let release!: () => void;
  const stalled = new Promise<void>((resolve) => { release = resolve; });
  let active = 0;
  let peak = 0;
  globalThis.fetch = (async (url, init) => {
    peak = Math.max(peak, ++active);
    await stalled;
    active--;
    return mockFetch(url, init);
  }) as typeof fetch;
  try {
    for (let i = 0; i < 1025; i++) client.event("job-" + i);
    const pending = Promise.all([client.flush(), client.flush()]);
    release();
    await pending;
    expect(peak).toBe(1);
    expect(client.queueSize()).toBe(0);
    expect(captures).toHaveLength(65);
    const names = captures.flatMap(({ headers, body }) => {
      const bytes = headers["content-encoding"] === "gzip" ? gunzipSync(Buffer.from(body)) : body;
      return new TextDecoder().decode(bytes).trim().split("\n").map(line => JSON.parse(line).name);
    });
    expect(names).toEqual(Array.from({ length: 1025 }, (_, i) => "job-" + i));
  } finally {
    release();
    globalThis.fetch = mockFetch as typeof fetch;
    client.destroy();
  }
});

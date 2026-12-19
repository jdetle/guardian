/**
 * Web-vitals batching + delivery tests.
 *
 * The SDK partitions the five vitals across two delivery phases so each key
 * ships exactly once per pageview:
 *   - load batch: ttfb_ms, fcp_ms ship on a 1s debounce
 *   - hide batch: lcp_ms, cls, inp_ms ship on the terminal drain
 * The terminal drain is synchronous (uncompressed keepalive fetch) so it
 * survives page-hide. These tests mock `web-vitals` to capture the registered
 * callbacks and drive metric finalization by hand.
 *
 * mock.module is process-global, but `web-vitals` is third-party
 * infrastructure — no test file imports it as a subject under test, and
 * sdk.test.ts's autoWebVitals assertions hold with either the real or mocked
 * module, so cross-file ordering is safe.
 */

import { beforeEach, expect, jest, mock, test } from "bun:test";

// ── Capture web-vitals callbacks instead of using PerformanceObserver ─────────

type VitalCb = (metric: { value: number; rating: string; id: string }) => void;
const vitalCbs: Record<string, VitalCb> = {};

mock.module("web-vitals", () => ({
  onLCP: (cb: VitalCb) => {
    vitalCbs.lcp_ms = cb;
  },
  onINP: (cb: VitalCb) => {
    vitalCbs.inp_ms = cb;
  },
  onFCP: (cb: VitalCb) => {
    vitalCbs.fcp_ms = cb;
  },
  onTTFB: (cb: VitalCb) => {
    vitalCbs.ttfb_ms = cb;
  },
  onCLS: (cb: VitalCb) => {
    vitalCbs.cls = cb;
  },
}));

// ── Browser global shims with recording listeners ────────────────────────────

type Listener = (e?: unknown) => void;
let documentListeners: Record<string, Listener[]> = {};
let windowListeners: Record<string, Listener[]> = {};

const documentShim = {
  referrer: "",
  visibilityState: "visible" as "visible" | "hidden",
  addEventListener: (type: string, cb: Listener) => {
    (documentListeners[type] ??= []).push(cb);
  },
};

const windowShim = {
  location: { href: "http://localhost/", pathname: "/" },
  screen: { width: 1440, height: 900 },
  addEventListener: (type: string, cb: Listener) => {
    (windowListeners[type] ??= []).push(cb);
  },
};

Object.defineProperty(globalThis, "navigator", {
  value: { sendBeacon: () => false },
  writable: true,
});
Object.defineProperty(globalThis, "document", { value: documentShim, writable: true });
Object.defineProperty(globalThis, "window", { value: windowShim, writable: true });

function goHidden(): void {
  documentShim.visibilityState = "hidden";
  for (const cb of documentListeners.visibilitychange ?? []) cb();
}
function firePagehide(): void {
  for (const cb of windowListeners.pagehide ?? []) cb();
}
function firePageshow(persisted: boolean): void {
  for (const cb of windowListeners.pageshow ?? []) cb({ persisted });
}

// ── Mock fetch ────────────────────────────────────────────────────────────────

type FetchCapture = { headers: Record<string, string>; body: string | Uint8Array };
let fetchCaptures: FetchCapture[] = [];

globalThis.fetch = ((_url: string, init?: RequestInit) => {
  fetchCaptures.push({
    headers: Object.fromEntries(Object.entries((init?.headers as Record<string, string>) ?? {})),
    body: (init?.body as string | Uint8Array) ?? "",
  });
  return Promise.resolve(new Response(null, { status: 202 }));
}) as unknown as typeof fetch;

type Envelope = {
  name?: string;
  measurements?: Record<string, number>;
  attributes?: Record<string, string>;
  context?: Record<string, unknown>;
};

function sentEnvelopes(): Envelope[] {
  const out: Envelope[] = [];
  for (const capture of fetchCaptures) {
    // All deliveries in these tests go through the synchronous terminal flush,
    // which sends uncompressed ndjson strings.
    const text = typeof capture.body === "string" ? capture.body : new TextDecoder().decode(capture.body);
    for (const line of text.split("\n")) {
      if (line.trim().length > 0) out.push(JSON.parse(line) as Envelope);
    }
  }
  return out;
}

function vitalsSent(): Envelope[] {
  return sentEnvelopes().filter((e) => e.name === "web_vitals");
}

// Import AFTER mock.module so the SDK binds the mocked web-vitals.
const { createS10 } = await import("../index.js");

function makeClient() {
  return createS10({
    ingestUrl: "http://mock-s10:9999",
    key: "s10_ingest_test_abc123",
    autoPageViews: false,
    autoWebVitals: true,
    autoDomBreadcrumbs: false,
    flushIntervalMs: 999999,
    batchSize: 100,
  });
}

beforeEach(() => {
  fetchCaptures = [];
  documentListeners = {};
  windowListeners = {};
  documentShim.visibilityState = "visible";
  windowShim.location = { href: "http://localhost/", pathname: "/" };
});

// ── Tests ─────────────────────────────────────────────────────────────────────

test("hide drain ships lcp/cls/inp in one batch with per-key attributes", () => {
  makeClient();

  vitalCbs.lcp_ms({ value: 2100.6, rating: "needs-improvement", id: "v4-lcp-1" });
  vitalCbs.cls({ value: 0.05, rating: "good", id: "v4-cls-1" });
  vitalCbs.inp_ms({ value: 180.4, rating: "poor", id: "v4-inp-1" });

  // Buffered, not yet on the wire — hide is the delivery trigger.
  expect(vitalsSent().length).toBe(0);

  goHidden();

  const vitals = vitalsSent();
  expect(vitals.length).toBe(1);
  expect(vitals[0].measurements).toEqual({ lcp_ms: 2101, cls: 0.05, inp_ms: 180 });
  expect(vitals[0].attributes).toEqual({
    "web_vitals.lcp_ms.rating": "needs-improvement",
    "web_vitals.lcp_ms.id": "v4-lcp-1",
    "web_vitals.cls.rating": "good",
    "web_vitals.cls.id": "v4-cls-1",
    "web_vitals.inp_ms.rating": "poor",
    "web_vitals.inp_ms.id": "v4-inp-1",
  });
});

test("load metrics ship on the debounce, separate from the hide batch; no key ships twice", () => {
  jest.useFakeTimers();
  try {
    makeClient();

    vitalCbs.ttfb_ms({ value: 120, rating: "good", id: "v4-ttfb-1" });
    vitalCbs.fcp_ms({ value: 450, rating: "good", id: "v4-fcp-1" });
    // lcp/cls/inp arrive too but must NOT ride the load debounce.
    vitalCbs.lcp_ms({ value: 2000, rating: "good", id: "v4-lcp-1" });
    vitalCbs.cls({ value: 0.02, rating: "good", id: "v4-cls-1" });
    vitalCbs.inp_ms({ value: 90, rating: "good", id: "v4-inp-1" });

    jest.advanceTimersByTime(1001); // fire the load debounce
    goHidden(); // ship the hide batch (and the queued load batch) synchronously
  } finally {
    jest.useRealTimers();
  }

  const vitals = vitalsSent();
  expect(vitals.length).toBe(2);

  const loadBatch = vitals.find((v) => v.measurements && "ttfb_ms" in v.measurements);
  const hideBatch = vitals.find((v) => v.measurements && "lcp_ms" in v.measurements);
  expect(loadBatch?.measurements).toEqual({ ttfb_ms: 120, fcp_ms: 450 });
  expect(hideBatch?.measurements).toEqual({ lcp_ms: 2000, cls: 0.02, inp_ms: 90 });

  // Every key appears in exactly one envelope.
  const keyCounts: Record<string, number> = {};
  for (const v of vitals) {
    for (const k of Object.keys(v.measurements ?? {})) keyCounts[k] = (keyCounts[k] ?? 0) + 1;
  }
  expect(keyCounts).toEqual({ ttfb_ms: 1, fcp_ms: 1, lcp_ms: 1, cls: 1, inp_ms: 1 });
});

test("a re-reported metric ships only its final value, once", () => {
  makeClient();

  // CLS accumulates; LCP can update — web-vitals fires the same id repeatedly.
  vitalCbs.lcp_ms({ value: 1800, rating: "good", id: "v4-lcp-1" });
  vitalCbs.cls({ value: 0.04, rating: "good", id: "v4-cls-1" });
  vitalCbs.cls({ value: 0.11, rating: "needs-improvement", id: "v4-cls-1" });
  vitalCbs.lcp_ms({ value: 2400, rating: "needs-improvement", id: "v4-lcp-1" });

  goHidden();

  const vitals = vitalsSent();
  expect(vitals.length).toBe(1);
  expect(vitals[0].measurements).toEqual({ lcp_ms: 2400, cls: 0.11 });
});

test("double terminal dispatch (visibilitychange then pagehide) ships exactly one batch", () => {
  makeClient();

  vitalCbs.lcp_ms({ value: 2100, rating: "good", id: "v4-lcp-1" });
  vitalCbs.cls({ value: 0.03, rating: "good", id: "v4-cls-1" });

  goHidden();
  firePagehide(); // idempotent — buffer already drained

  const vitals = vitalsSent();
  expect(vitals.length).toBe(1);
  expect(vitals[0].measurements).toEqual({ lcp_ms: 2100, cls: 0.03 });
});

test("vitals are attributed to the load-time URL, not a later navigation", () => {
  windowShim.location = { href: "http://localhost/measured", pathname: "/measured" };
  makeClient();

  vitalCbs.lcp_ms({ value: 2100, rating: "poor", id: "v4-lcp-1" });
  // A late navigation before the metric ships.
  windowShim.location = { href: "http://localhost/elsewhere", pathname: "/elsewhere" };

  goHidden();

  const vitals = vitalsSent();
  expect(vitals.length).toBe(1);
  expect(vitals[0].context?.pathname).toBe("/measured");
  expect(vitals[0].context?.current_url).toBe("http://localhost/measured");
});

test("bfcache restore re-pins the URL and lets a fresh cycle ship again", () => {
  windowShim.location = { href: "http://localhost/a", pathname: "/a" };
  makeClient();

  vitalCbs.lcp_ms({ value: 1900, rating: "good", id: "v4-lcp-a" });
  goHidden();

  // Restore from bfcache onto a different URL; web-vitals re-initialises.
  windowShim.location = { href: "http://localhost/b", pathname: "/b" };
  firePageshow(true);
  documentShim.visibilityState = "visible";

  vitalCbs.cls({ value: 0.07, rating: "good", id: "v4-cls-b" });
  firePagehide();

  const vitals = vitalsSent();
  expect(vitals.length).toBe(2);
  expect(vitals[0].context?.pathname).toBe("/a");
  expect(vitals[0].measurements).toEqual({ lcp_ms: 1900 });
  expect(vitals[1].context?.pathname).toBe("/b");
  expect(vitals[1].measurements).toEqual({ cls: 0.07 });
});

test("terminal flush dispatches synchronously with an uncompressed ndjson body", () => {
  makeClient();
  vitalCbs.lcp_ms({ value: 2100, rating: "good", id: "v4-lcp-1" });

  goHidden(); // no await — the request must already be captured

  expect(fetchCaptures.length).toBe(1);
  const cap = fetchCaptures[0];
  expect(typeof cap.body).toBe("string"); // uncompressed
  expect(cap.headers["Content-Type"] ?? cap.headers["content-type"]).toBe("application/x-ndjson");
  expect(cap.headers["Content-Encoding"] ?? cap.headers["content-encoding"]).toBeUndefined();
  expect(cap.headers.Authorization ?? cap.headers.authorization).toBe("Bearer s10_ingest_test_abc123");
});

test("hide still ships vitals synchronously when the queue is near batchSize", () => {
  const s10 = createS10({
    ingestUrl: "http://mock-s10:9999",
    key: "s10_ingest_test_abc123",
    autoPageViews: false,
    autoWebVitals: true,
    autoDomBreadcrumbs: false,
    flushIntervalMs: 999999,
    batchSize: 3,
  });

  // Fill the queue to batchSize-1 so the vitals enqueue would otherwise tip
  // enqueue()'s threshold and ship via the async gzip path.
  s10.event("e1");
  s10.event("e2");
  expect(s10.queueSize()).toBe(2);

  vitalCbs.lcp_ms({ value: 2100, rating: "good", id: "v4-lcp-1" });
  goHidden(); // no await — must be on the wire already

  const vitals = vitalsSent();
  expect(vitals.length).toBe(1);
  expect(vitals[0].measurements).toEqual({ lcp_ms: 2100 });
});

test("hide with an empty buffer emits no web_vitals event", () => {
  makeClient();
  goHidden();
  expect(vitalsSent().length).toBe(0);
});

test("a metric that never fires (no INP) is simply absent from the batch", () => {
  makeClient();

  vitalCbs.lcp_ms({ value: 2000, rating: "good", id: "v4-lcp-1" });
  vitalCbs.cls({ value: 0.0, rating: "good", id: "v4-cls-1" });
  // No INP — user never interacted.

  goHidden();

  const vitals = vitalsSent();
  expect(vitals.length).toBe(1);
  expect(vitals[0].measurements).toEqual({ lcp_ms: 2000, cls: 0.0 }); // cls 0 is a real perfect score
  expect("inp_ms" in (vitals[0].measurements ?? {})).toBe(false);
  expect("web_vitals.inp_ms.rating" in (vitals[0].attributes ?? {})).toBe(false);
});

test("batch attribute key-sets stay stable across the two phases", () => {
  jest.useFakeTimers();
  try {
    makeClient();
    vitalCbs.ttfb_ms({ value: 100, rating: "good", id: "t" });
    vitalCbs.fcp_ms({ value: 400, rating: "good", id: "f" });
    vitalCbs.lcp_ms({ value: 2000, rating: "good", id: "l" });
    vitalCbs.cls({ value: 0.03, rating: "good", id: "c" });
    vitalCbs.inp_ms({ value: 90, rating: "good", id: "i" });
    jest.advanceTimersByTime(1001);
    goHidden();
  } finally {
    jest.useRealTimers();
  }

  const keySets = vitalsSent()
    .map((v) => Object.keys(v.measurements ?? {}).sort().join(","))
    .sort();
  expect(keySets).toEqual(["cls,inp_ms,lcp_ms", "fcp_ms,ttfb_ms"]);
});

test("CLS stays unrounded; millisecond metrics round to integers", () => {
  makeClient();
  vitalCbs.cls({ value: 0.0734, rating: "good", id: "v4-cls-1" });
  vitalCbs.inp_ms({ value: 87.5, rating: "good", id: "v4-inp-1" });

  goHidden();

  const vitals = vitalsSent();
  expect(vitals.length).toBe(1);
  expect(vitals[0].measurements).toEqual({ cls: 0.0734, inp_ms: 88 });
});

/**
 * Growth tracking in @s10/web: campaign attribution, experiments, business
 * vitals, delivery retries. Runs under bun with browser globals shimmed.
 */
import { afterEach, beforeEach, describe, expect, test } from "bun:test";

import { assignVariant, type SignalEnvelope } from "@jdetle/s10-schema";

import { createS10, type S10Client } from "../index.js";

const g = globalThis as Record<string, any>;

function memoryStorage() {
  const m = new Map<string, string>();
  return {
    getItem: (k: string) => m.get(k) ?? null,
    setItem: (k: string, v: string) => void m.set(k, v),
    removeItem: (k: string) => void m.delete(k),
    clear: () => m.clear(),
  };
}

let docListeners: Record<string, ((e: any) => void)[]> = {};
let winListeners: Record<string, ((e: any) => void)[]> = {};

/** Simulate arriving on a page: a fresh document at this URL from this referrer. */
function visit(url: string, referrer = "") {
  const u = new URL(url);
  docListeners = {};
  g.document = {
    referrer,
    title: "t",
    visibilityState: "visible",
    addEventListener: (type: string, fn: (e: any) => void) => {
      (docListeners[type] ??= []).push(fn);
    },
  };
  g.window = {
    location: { href: u.href, pathname: u.pathname, search: u.search, hostname: u.hostname, origin: u.origin },
    screen: { width: 1440, height: 900 },
    addEventListener: (type: string, fn: (e: any) => void) => {
      (winListeners[type] ??= []).push(fn);
    },
  };
  winListeners = {};
}

let sent: { status: number; lines: any[] }[] = [];
let respond: () => number = () => 202;
let clients: S10Client[] = [];

function make(overrides: Partial<Parameters<typeof createS10>[0]> = {}): S10Client {
  const c = createS10({
    ingestUrl: "http://mock-s10:9999",
    key: "k",
    autoPageViews: false,
    autoWebVitals: false,
    flushIntervalMs: 0,
    batchSize: 100,
    ...overrides,
  });
  clients.push(c);
  return c;
}

const last = (c: S10Client) => c.peekQueue().at(-1)!;

const saved = { fetch: g.fetch, window: g.window, document: g.document, ls: g.localStorage, ss: g.sessionStorage };

beforeEach(() => {
  g.localStorage = memoryStorage();
  g.sessionStorage = memoryStorage();
  sent = [];
  respond = () => 202;
  g.fetch = async (_url: string, init?: RequestInit) => {
    const status = respond();
    const body = init?.body;
    const text = typeof body === "string" ? body : new TextDecoder().decode(Bun.gunzipSync(body as Uint8Array<ArrayBuffer>));
    sent.push({ status, lines: text.trim().split("\n").map((l: string) => JSON.parse(l)) });
    return new Response(null, { status });
  };
  visit("https://example.com/");
});

afterEach(() => {
  for (const c of clients) c.destroy();
  clients = [];
  g.fetch = saved.fetch;
  g.window = saved.window;
  g.document = saved.document;
  g.localStorage = saved.ls;
  g.sessionStorage = saved.ss;
});

describe("attribution", () => {
  test("the campaign that brought a visitor is still credited on later pages", () => {
    visit("https://example.com/start?utm_source=instagram&utm_medium=paid_social&utm_campaign=launch&utm_content=reel_a&fbclid=F1", "https://l.instagram.com/");
    make();
    // Next page of the same visit: no utm in the URL, own site as referrer.
    visit("https://example.com/signup", "https://example.com/start");
    const s10 = make();
    s10.event("anything");
    expect(last(s10).context).toMatchObject({
      utm_source: "instagram", utm_medium: "paid_social", utm_campaign: "launch", utm_content: "reel_a",
    });
    s10.vital("signup.completed");
    expect(last(s10).attributes).toMatchObject({
      ft_source: "instagram", ft_campaign: "launch", lt_source: "instagram", lt_content: "reel_a",
      landing_path: "/start", click_id_type: "fbclid", click_id: "F1",
    });
    expect(s10.attribution().first?.campaign).toBe("launch");
  });

  test("first touch survives a later campaign; a direct visit changes neither", () => {
    visit("https://example.com/?utm_source=tiktok&utm_campaign=one");
    make();
    visit("https://example.com/?utm_source=newsletter&utm_campaign=two");
    make();
    visit("https://example.com/pricing");
    const s10 = make();
    s10.vital("checkout.started");
    expect(last(s10).attributes).toMatchObject({ ft_source: "tiktok", ft_campaign: "one", lt_source: "newsletter", lt_campaign: "two" });
  });

  test("a touch older than the attribution window stops being credited in context", () => {
    g.localStorage.setItem("s10_attribution", JSON.stringify({
      last: { source: "old", medium: "cpc", campaign: "stale", content: "", term: "", at: Date.now() - 31 * 86_400_000 },
    }));
    const s10 = make();
    s10.event("x");
    expect(last(s10).context?.utm_source).toBeUndefined();
  });

  test("without marketing consent the ad click id is not sent, and consent can change at runtime", () => {
    visit("https://example.com/?fbclid=F1");
    const s10 = make({ consent: { marketing: false } });
    s10.vital("lead.captured");
    expect(last(s10).attributes).toMatchObject({ click_id: "", click_id_type: "", lt_source: "facebook" });
    s10.setConsent({ marketing: true });
    s10.vital("lead.captured");
    expect(last(s10).attributes).toMatchObject({ click_id: "F1" });
  });

  test("blocked storage does not break tracking", () => {
    g.localStorage = { getItem() { throw new Error("denied"); }, setItem() { throw new Error("denied"); } };
    g.sessionStorage = g.localStorage;
    visit("https://example.com/?utm_source=x");
    const s10 = make();
    s10.vital("lead.captured");
    expect(last(s10).attributes?.lt_source).toBe("x");
    expect(s10.experiment("hero", ["a", "b"])).not.toBeNull();
  });
});

describe("experiments", () => {
  test("a visitor keeps their variant, is exposed once per session, and conversions carry it", () => {
    const s10 = make();
    const v = s10.experiment("hero", ["control", "benefit"]);
    expect(v).toBe(assignVariant("hero", s10.anonymousId(), ["control", "benefit"]));
    expect(s10.experiment("hero", ["control", "benefit"])).toBe(v);
    const exposures = () => s10.peekQueue().filter((e: SignalEnvelope) => e.name === "experiment.exposure");
    expect(exposures()).toHaveLength(1);
    expect(exposures()[0].attributes).toEqual({ experiment: "hero", variant: v, forced: false });

    // Another page in the same session: same variant, no second exposure, and
    // the signup carries the variant though experiment() is not called there.
    visit("https://example.com/signup", "https://example.com/");
    const next = make();
    next.vital("signup.completed");
    expect(last(next).attributes?.experiments).toBe(`hero=${v}`);
    expect(next.experiment("hero", ["control", "benefit"])).toBe(v);
    expect(next.peekQueue().filter((e: SignalEnvelope) => e.name === "experiment.exposure")).toHaveLength(0);
  });

  test("an ad link can pin its matching variant, and the exposure says so", () => {
    visit("https://example.com/?s10_exp=hero:benefit,other:zzz&utm_source=facebook");
    const s10 = make();
    expect(s10.experiment("hero", ["control", "benefit"])).toBe("benefit");
    expect(last(s10).attributes).toEqual({ experiment: "hero", variant: "benefit", forced: true });
    // A pin for a variant that does not exist is ignored.
    expect(["a", "b"]).toContain(s10.experiment("other", ["a", "b"])!);
    // The pin holds for the rest of the session.
    visit("https://example.com/pricing", "https://example.com/");
    expect(make().experiment("hero", ["control", "benefit"])).toBe("benefit");
  });

  test("an unusable experiment returns null and records nothing", () => {
    const s10 = make();
    expect(s10.experiment("bad key", ["a", "b"])).toBeNull();
    expect(s10.experiment("ok", [])).toBeNull();
    expect(s10.queueSize()).toBe(0);
  });

  test("a server-supplied anonymous id gives the server's variant", () => {
    const s10 = make({ anonymousId: "cookie-id-1" });
    expect(s10.experiment("hero", ["a", "b"])).toBe(assignVariant("hero", "cookie-id-1", ["a", "b"]));
    expect(last(s10).identity?.anonymous_id).toBe("cookie-id-1");
  });
});

describe("vitals", () => {
  test("money is a measurement and the event mirrors to the ad platforms' standard events", () => {
    const fbq: any[][] = [];
    const gtag: any[][] = [];
    g.fbq = (...a: any[]) => fbq.push(a);
    g.gtag = (...a: any[]) => gtag.push(a);
    try {
      const s10 = make({ mirror: { meta: { pixelId: "p" }, ga4: { measurementId: "G-1" } } });
      s10.vital("payment.succeeded", { value: 19, currency: "usd", plan: "pro" });
      const env = last(s10);
      expect(env.measurements).toEqual({ value: 19 });
      expect(env.attributes).toMatchObject({ stage: "revenue", plan: "pro", currency: "USD" });
      expect(fbq).toEqual([["track", "Purchase", { value: 19, currency: "USD" }, { eventID: env.signal_id }]]);
      expect(gtag[0][1]).toBe("purchase");
      expect(gtag[0][2]).toMatchObject({ value: 19, currency: "USD", send_to: "G-1", event_id: env.signal_id });

      s10.setConsent({ marketing: false });
      s10.vital("lead.captured");
      expect(fbq).toHaveLength(1);
    } finally {
      delete g.fbq;
      delete g.gtag;
    }
  });

  test("an unknown vital name is ignored rather than sent under a new name", () => {
    const s10 = make();
    s10.vital("made.up" as never);
    expect(s10.queueSize()).toBe(0);
  });

  test("a marked element reports its click as a vital", () => {
    const s10 = make();
    const marked = { getAttribute: (n: string) => ({ "data-s10-event": "cta.clicked", "data-s10-label": "hero" } as Record<string, string>)[n] ?? null };
    const target = { tagName: "SPAN", id: "", classList: [], getAttribute: () => null, closest: () => marked };
    for (const fn of docListeners.click ?? []) fn({ target });
    expect(last(s10)).toMatchObject({ name: "cta.clicked", attributes: { label: "hero", stage: "acquisition" } });
  });

  test("environment and release are stamped so prod errors are recognised as prod", () => {
    const s10 = make({ environment: "production", release: "1.4.0", serviceName: "web" });
    s10.bug(new Error("boom"));
    const env = last(s10);
    expect(env.resource).toMatchObject({ environment: "production", service_version: "1.4.0", service_name: "web" });
    expect(env.bug?.release).toBe("1.4.0");
    const plain = make();
    plain.event("x");
    expect(last(plain).resource).toBeUndefined();
  });

  test("anonymous visitors get a distinct_id only when asked, and identify replaces it", () => {
    const off = make();
    off.event("x");
    expect(last(off).identity?.distinct_id).toBeUndefined();
    const on = make({ anonymousDistinctId: true });
    on.event("x");
    expect(last(on).identity?.distinct_id).toBe(on.anonymousId());
    on.identify("user-1");
    on.event("y");
    expect(last(on).identity).toMatchObject({ distinct_id: "user-1", anonymous_id: on.anonymousId() });
  });

  test("leaving a page reports how long it was visible", async () => {
    const s10 = make({ autoEngagement: true });
    await new Promise((r) => setTimeout(r, 1050));
    g.document.visibilityState = "hidden";
    for (const fn of docListeners.visibilitychange ?? []) fn({});
    const engaged = sent.flatMap((b) => b.lines).find((e) => e.name === "page.engaged");
    expect(engaged.measurements.engaged_ms).toBeGreaterThanOrEqual(1000);
    expect(s10.queueSize()).toBe(0);
  });
});

describe("usage patterns", () => {
  const node = (tagName: string, attrs: Record<string, string>, closest: Record<string, any> = {}) => ({
    tagName,
    id: attrs.id ?? "",
    classList: [],
    getAttribute: (n: string) => attrs[n] ?? null,
    closest: (sel: string) => (sel === "form" ? closest.form ?? null : closest.control ?? null),
  });
  const fire = (type: string, e: any) => { for (const fn of docListeners[type] ?? []) fn(e); };
  const named = (c: S10Client, name: string) => c.peekQueue().filter((e: SignalEnvelope) => e.name === name);

  test("clicks say which control, never what it says, and ids lose embedded record numbers", () => {
    const s10 = make({ autoCapture: true });
    const button: any = node("BUTTON", { id: "delete-booking-48213", "aria-label": "Delete Ada's booking" });
    button.closest = () => button;
    fire("click", { target: button, clientX: 10, clientY: 10 });
    expect(named(s10, "ui.click")[0].attributes).toEqual({ selector: "#delete-booking-N", tag: "button" });
    // A click on plain text is not a control and is not recorded.
    fire("click", { target: node("P", {}), clientX: 300, clientY: 300 });
    expect(named(s10, "ui.click")).toHaveLength(1);
  });

  test("three fast clicks in one spot are a rage click, reported once", () => {
    const s10 = make({ autoCapture: true });
    const dead = node("DIV", { id: "map" });
    for (let i = 0; i < 5; i++) fire("click", { target: dead, clientX: 50, clientY: 50 });
    expect(named(s10, "ui.rage_click")).toHaveLength(1);
    expect(named(s10, "ui.rage_click")[0].attributes).toEqual({ selector: "#map", tag: "div" });
  });

  test("a form left half filled reports where the person stopped, and a submitted one does not", () => {
    const s10 = make({ autoCapture: true });
    const signup = node("FORM", { id: "signup" });
    const search = node("FORM", { "data-s10-form": "search" });
    fire("focusin", { target: node("INPUT", { name: "email", value: "ada@example.com" }, { form: signup }) });
    fire("focusin", { target: node("INPUT", { name: "phone" }, { form: signup }) });
    fire("focusin", { target: node("INPUT", { name: "q" }, { form: search }) });
    fire("submit", { target: search });
    for (const fn of winListeners.pagehide ?? []) fn({});
    const all = sent.flatMap((b) => b.lines);
    expect(all.find((e) => e.name === "form.submitted").attributes).toEqual({ form: "search", fields_touched: 1 });
    const abandoned = all.filter((e) => e.name === "form.abandoned");
    expect(abandoned).toHaveLength(1);
    expect(abandoned[0].attributes).toEqual({ form: "signup", last_field: "phone", fields_touched: 2 });
    expect(JSON.stringify(all)).not.toContain("ada@example.com");
    expect(s10.queueSize()).toBe(0);
  });

  test("nothing is captured unless asked", () => {
    const s10 = make();
    const button: any = node("BUTTON", { id: "x" });
    button.closest = () => button;
    fire("click", { target: button, clientX: 1, clientY: 1 });
    expect(s10.queueSize()).toBe(0);
  });
});

describe("delivery", () => {
  test("a batch the server could not take is sent again, with the same ids", async () => {
    const s10 = make();
    s10.vital("payment.succeeded", { value: 5, currency: "USD" });
    const id = last(s10).signal_id;
    respond = () => 503;
    await s10.flush();
    expect(s10.queueSize()).toBe(1);
    respond = () => 202;
    await s10.flush();
    expect(s10.queueSize()).toBe(0);
    expect(sent.map((b) => [b.status, b.lines[0].signal_id])).toEqual([[503, id], [202, id]]);
  });

  test("a network failure is retried, but only maxRetries times", async () => {
    const s10 = make({ maxRetries: 2 });
    s10.event("x");
    g.fetch = async () => { throw new TypeError("offline"); };
    await s10.flush();
    await s10.flush();
    expect(s10.queueSize()).toBe(1);
    await s10.flush();
    expect(s10.queueSize()).toBe(0);
  });

  test("a refused batch (4xx) is not retried", async () => {
    const s10 = make();
    s10.event("x");
    respond = () => 400;
    await s10.flush();
    expect(s10.queueSize()).toBe(0);
    expect(sent).toHaveLength(1);
  });
});

test("an event sent without the page address carries no URL, path or referrer", () => {
  const s10 = make();
  s10.event("replay.started", { replay_id: "r" }, { withoutPageAddress: true });
  const context = s10.peekQueue().find((e: SignalEnvelope) => e.name === "replay.started")!.context!;
  expect([context.current_url, context.pathname, context.referrer]).toEqual([undefined, undefined, undefined]);
});

test("a burst shares a single send and preserves valid crash details", async () => {
  const client = make({ batchSize: 1, capturedomSnapshot: false });
  const cyclic: unknown[] = [];
  cyclic.push(cyclic);
  client.event("first", { cyclic, ok: true });
  client.bug(new Error("crashed"), { bad: BigInt(2), stage: "save" });
  client.event("last");
  expect(client.queueSize()).toBe(2);
  await Promise.all([client.flush(), client.flush()]);
  expect(sent.map(post => post.lines[0].name)).toEqual(["first", "crashed", "last"]);
  expect(sent[1]!.lines[0].attributes).toEqual({ stage: "save" });
  expect(sent[1]!.lines[0].bug.breadcrumbs[0].attributes).toEqual({ ok: true });
});

test("a failed automatic send holds the rest of the burst for retry", async () => {
  respond = () => 503;
  const client = make({ batchSize: 1 });
  client.event("first");
  client.event("second");
  await client.flush();
  expect(sent.length).toBe(1);
  expect(client.queueSize()).toBe(2);
  respond = () => 202;
  await client.flush();
  expect(sent.map(post => post.lines[0].name)).toEqual(["first", "first", "second"]);
});

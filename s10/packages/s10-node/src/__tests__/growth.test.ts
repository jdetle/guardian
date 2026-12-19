import { afterEach, beforeEach, describe, expect, test } from "bun:test";

import { assignVariant } from "@jdetle/s10-schema";

import { createS10Node, type S10NodeClient } from "../index";

const realFetch = globalThis.fetch;
let status = 202;
let posts = 0;
let s10: S10NodeClient;

beforeEach(() => {
  status = 202;
  posts = 0;
  globalThis.fetch = (async () => {
    posts++;
    if (status === 0) throw new TypeError("offline");
    return new Response(null, { status });
  }) as unknown as typeof fetch;
  s10 = createS10Node({ ingestUrl: "http://mock", key: "k", flushIntervalMs: 0, distinctId: "process-user", maxRetries: 2 });
});

afterEach(() => {
  s10.destroy();
  globalThis.fetch = realFetch;
});

const last = () => s10.peekQueue().at(-1)!;

describe("subjects", () => {
  test("an event about one person never borrows the client's identity", () => {
    s10.event("x", { a: 1 }, { distinctId: "alice" });
    expect(last().identity).toEqual({ distinct_id: "alice", anonymous_id: undefined, session_id: undefined });
    s10.event("y");
    expect(last().identity?.distinct_id).toBe("process-user");
  });

  test("a payment from a webhook carries the buyer, the money and their stored attribution", () => {
    s10.vital(
      "payment.succeeded",
      { value: 19, currency: "usd", mrr: 19, plan: "pro" },
      {
        distinctId: "alice",
        experiments: { price: "b" },
        attribution: { first: { source: "tiktok", medium: "paid_social", campaign: "launch", content: "", term: "", click_id_type: "", click_id: "", landing_path: "/", referrer_host: "", at: 1 } },
      },
    );
    expect(last()).toMatchObject({
      kind: "event",
      name: "payment.succeeded",
      identity: { distinct_id: "alice" },
      measurements: { value: 19, mrr: 19 },
      attributes: { stage: "revenue", plan: "pro", currency: "USD", experiments: "price=b", ft_source: "tiktok", ft_campaign: "launch" },
    });
  });
});

test("the server assigns the same variant as the browser and records the exposure", () => {
  const v = s10.experiment("hero", ["control", "benefit"], "cookie-id-1");
  expect(v).toBe(assignVariant("hero", "cookie-id-1", ["control", "benefit"]));
  expect(last()).toMatchObject({
    name: "experiment.exposure",
    identity: { anonymous_id: "cookie-id-1" },
    attributes: { experiment: "hero", variant: v, forced: false },
  });
  expect(last().identity?.distinct_id).toBeUndefined();
  expect(s10.experiment("bad key", ["a"], "u")).toBeNull();
});

test("ad spend is a metric keyed on its row, so a repeat cannot double it", () => {
  const row = { source: "Facebook", campaign: "launch", day: "2026-12-14", amount: 42.5, currency: "usd", clicks: 310 };
  s10.adSpend(row);
  s10.adSpend(row);
  const [a, b] = s10.peekQueue();
  expect(a).toMatchObject({ kind: "metric", name: "ad.spend", measurements: { amount: 42.5, clicks: 310 }, attributes: { source: "facebook", day: "2026-12-14" } });
  expect(a.source_event_id).toBe(b.source_event_id);
  s10.adSpend({ ...row, amount: Number.NaN, clicks: undefined });
  expect(s10.queueSize()).toBe(2);
});

describe("delivery", () => {
  test("a 5xx or a network failure is retried up to maxRetries, a 4xx is not", async () => {
    s10.event("x");
    status = 500;
    await s10.flush();
    expect(s10.queueSize()).toBe(1);
    status = 0;
    await s10.flush();
    expect(s10.queueSize()).toBe(1);
    await s10.flush();
    expect(s10.queueSize()).toBe(0);
    expect(posts).toBe(3);

    s10.event("y");
    status = 422;
    await s10.flush();
    expect(s10.queueSize()).toBe(0);
  });

  test("during an outage new events wait instead of spending the retries", async () => {
    const small = createS10Node({ ingestUrl: "http://mock", key: "k", flushIntervalMs: 0, batchSize: 2, maxRetries: 2 });
    status = 503;
    small.event("a");
    small.event("b"); // batch size reached: first automatic send fails
    await new Promise((r) => setTimeout(r, 10));
    expect(posts).toBe(1);
    for (let i = 0; i < 5; i++) small.event(`more-${i}`);
    await new Promise((r) => setTimeout(r, 10));
    expect(posts).toBe(1);
    expect(small.queueSize()).toBe(7);
    small.destroy();
  });

  test("a retried batch is delivered once the server recovers", async () => {
    s10.event("x");
    status = 503;
    await s10.flush();
    status = 202;
    await s10.flush();
    expect(s10.queueSize()).toBe(0);
    expect(posts).toBe(2);
  });
});

test("an outage stops a burst after one batch and a manual flush drains the backlog", async () => {
  status = 503;
  for (let i = 0; i < 101; i++) s10.event("event-" + i);
  await s10.flush();
  expect(posts).toBe(1);
  expect(s10.peekQueue().map(row => row.name)).toEqual(
    Array.from({ length: 101 }, (_, i) => "event-" + i),
  );
  status = 202;
  await s10.flush();
  expect(posts).toBe(5);
  expect(s10.queueSize()).toBe(0);
});

test("retry preserves a configured batch larger than the default queue limit", async () => {
  const client = createS10Node({
    ingestUrl: "http://mock", key: "k", flushIntervalMs: 0, batchSize: 5001,
  });
  status = 429;
  for (let i = 0; i < 5001; i++) client.event("job-" + i);
  await client.flush();
  expect(posts).toBe(1);
  expect(client.queueSize()).toBe(5001);
  status = 202;
  await client.flush();
  expect(posts).toBe(2);
  expect(client.queueSize()).toBe(0);
  client.destroy();
});

test("bad attributes cannot poison a batch or the next bug's breadcrumbs", async () => {
  const cyclic: unknown[] = [];
  cyclic.push(cyclic);
  const tags: unknown[] = ["before"];
  s10.event("started", { cyclic, tags, bad: BigInt(1), ok: true });
  tags.push(tags);
  s10.bug(new Error("crashed"), { cyclic, stage: "save" });
  expect(last().bug?.breadcrumbs?.[0]?.attributes).toEqual({ tags: ["before"], ok: true });
  expect(last().attributes).toEqual({ stage: "save" });
  await s10.flush();
  expect(posts).toBe(1);
  expect(s10.queueSize()).toBe(0);
});

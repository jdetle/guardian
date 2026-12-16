import { afterEach, expect, test } from "bun:test";

import { FlagdHttpClient, type FlagEvaluation } from "../index";

const realFetch = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = realFetch;
});

const snapshot = JSON.stringify({
  flags: { copy: { defaultVariant: "on", variants: { on: "snapshot-copy" } } },
});

test("each value type is resolved through its own flagd method", async () => {
  const urls: string[] = [];
  globalThis.fetch = (async (url: string) => {
    urls.push(url);
    const value = url.endsWith("ResolveBoolean") ? true : url.endsWith("ResolveString") ? "b" : 3;
    return Response.json({ value, variant: "v1", reason: "TARGETING_MATCH" });
  }) as unknown as typeof fetch;
  const seen: FlagEvaluation[] = [];
  const client = new FlagdHttpClient("http://flagd", snapshot, 200, (e) => seen.push(e));
  expect(await client.getBooleanValue("on", false)).toBe(true);
  expect(await client.getStringValue("copy", "a", { targetingKey: "u1" })).toBe("b");
  expect(await client.getNumberValue("limit", 1)).toBe(3);
  expect(urls.map((u) => u.split("/").at(-1))).toEqual(["ResolveBoolean", "ResolveString", "ResolveFloat"]);
  expect(seen[1]).toMatchObject({ flag: "copy", variant: "v1", context: { targetingKey: "u1" } });
});

test("a value of the wrong type falls back to the default instead of leaking through", async () => {
  globalThis.fetch = (async () => Response.json({ value: true })) as unknown as typeof fetch;
  expect(await new FlagdHttpClient("http://flagd").getStringValue("copy", "a")).toBe("a");
});

test("a flag flagd does not have gives the caller's default, not the snapshot", async () => {
  const original = globalThis.fetch;
  const snapshot = JSON.stringify({ flags: { old: { defaultVariant: "on", variants: { on: true } } } });
  const answer = (body: string) =>
    (globalThis.fetch = (async () => new Response(body, { status: 404 })) as unknown as typeof fetch);
  try {
    const client = new FlagdHttpClient("http://flagd.test", snapshot);
    answer(JSON.stringify({ code: "not_found" }));
    expect(await client.getBooleanValue("old", false)).toBe(false);
    answer("<html>no such route</html>");
    expect(await client.getBooleanValue("old", false)).toBe(true);
  } finally {
    globalThis.fetch = original;
  }
});

test("an error status uses the snapshot, as a timeout does", async () => {
  globalThis.fetch = (async () => new Response("down", { status: 503 })) as unknown as typeof fetch;
  expect(await new FlagdHttpClient("http://flagd", snapshot).getStringValue("copy", "default")).toBe("snapshot-copy");
});

test("a throwing exposure callback does not change the flag value", async () => {
  globalThis.fetch = (async () => Response.json({ value: "b", variant: "v" })) as unknown as typeof fetch;
  const client = new FlagdHttpClient("http://flagd", "{}", 200, () => { throw new Error("x"); });
  expect(await client.getStringValue("copy", "a")).toBe("b");
});

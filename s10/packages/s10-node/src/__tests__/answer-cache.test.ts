import { test, expect } from "bun:test";
import { AnswerCache, type AnswerCacheOptions } from "../answer-cache";

const config: AnswerCacheOptions = {
  scope: {
    tenant: "demo",
    environment: "test",
    application: "help",
    operation: "faq",
    audience: "public",
    policy: "v1",
    promptVersion: "p1",
    sourceVersion: "s1",
    provider: "local",
    modelSnapshot: "model-1",
    locale: "en",
    outputSchema: "text",
  },
  key: new Uint8Array(32).fill(7),
  ttlMs: 60000,
  capacity: 128,
  approve: (_, answer) => answer.startsWith("approved:"),
  generate: async (input) => "approved:" + input,
};
const req = (input = "faq") => ({ input, publicReadOnly: true });

test("10,000 simultaneous calls share only matching approved results", async () => {
  let calls = 0;
  const counts: Record<string, number> = {};
  const cache = new AnswerCache({
    ...config,
    generate: async (input) => {
      calls++;
      return "approved:" + input;
    },
    onDecision: (d) => {
      counts[d] = (counts[d] ?? 0) + 1;
    },
  });
  const replies = await Promise.all(
    Array.from({ length: 10000 }, (_, i) => cache.answer(req(String(i % 100)))),
  );
  for (let i = 0; i < replies.length; i++)
    expect(replies[i]).toBe("approved:" + (i % 100));
  expect(calls).toBe(100);
  expect(counts).toEqual({ wait: 9900, miss: 100 });
  await cache.answer(req("1"));
  expect(counts.exact).toBe(1);
});

test("every scope dimension and the exact request affect the key", () => {
  const cache = new AnswerCache(config);
  for (const field of Object.keys(config.scope)) {
    const other = new AnswerCache({
      ...config,
      scope: { ...config.scope, [field]: "different" },
    });
    expect(other.digest("same")).not.toBe(cache.digest("same"));
    expect(
      () =>
        new AnswerCache({ ...config, scope: { ...config.scope, [field]: "" } }),
    ).toThrow();
  }
  for (const different of ["Faq", "faq ", "not faq", "faq\n"])
    expect(cache.digest(different)).not.toBe(cache.digest("faq"));
  expect(
    () => new AnswerCache({ ...config, key: new Uint8Array(0) }),
  ).toThrow();
});

test("an imported answer skips inference, private calls always bypass, invalidation retires imports", async () => {
  let calls = 0,
    reads = 0;
  const cache = new AnswerCache({
    ...config,
    lookup: async (key) => {
      expect(key).toHaveLength(64);
      reads++;
      return { answer: "approved:imported", expiresAt: Date.now() + 5000 };
    },
    generate: async () => "approved:" + ++calls,
  });
  expect(await cache.answer(req())).toBe("approved:imported");
  for (let i = 1; i <= 2; i++)
    expect(await cache.answer({ ...req(), publicReadOnly: false })).toBe(
      "approved:" + i,
    );
  expect(await cache.answer(req())).toBe("approved:imported");
  cache.invalidate();
  expect(await cache.answer(req())).toBe("approved:3");
  cache.disable();
  expect(await cache.answer(req())).toBe("approved:4");
  expect(reads).toBe(1);
});

test("expiry, LRU and revoked approval", async () => {
  let n = 0,
    allow = true;
  const cache = new AnswerCache({
    ...config,
    capacity: 2,
    approve: () => allow,
    generate: async () => String(++n),
  });
  for (const input of ["a", "b", "a", "c", "b"]) await cache.answer(req(input));
  expect(n).toBe(4);
  allow = false;
  expect(await cache.answer(req("c"))).toBe("5");
  expect(await cache.answer(req("c"))).toBe("6");
  const expiring = new AnswerCache({
    ...config,
    ttlMs: 2,
    generate: async () => "approved:" + ++n,
  });
  await expiring.answer(req());
  await Bun.sleep(8);
  expect(await expiring.answer(req())).toBe("approved:8");
});

test("old in-flight writes cannot overwrite a new answer after purge", async () => {
  let resolve!: (s: string) => void;
  const old = new Promise<string>((r) => {
    resolve = r;
  });
  let first = true;
  const cache = new AnswerCache({
    ...config,
    generate: async () => {
      if (first) {
        first = false;
        return old;
      }
      return "approved:new";
    },
  });
  const stale = cache.answer(req());
  await Promise.resolve();
  cache.invalidate();
  expect(await cache.answer(req())).toBe("approved:new");
  resolve("approved:old");
  await expect(stale).rejects.toThrow("policy changed");
  expect(await cache.answer(req())).toBe("approved:new");
});

test("cache timeouts fall back through the normal generator and never bypass its spend cap", async () => {
  let calls = 0;
  const cache = new AnswerCache({
    ...config,
    lookupTimeoutMs: 5,
    lookup: () => new Promise(() => {}),
    generate: async () => {
      calls++;
      throw Error("budget exceeded");
    },
    onDecision: () => {
      throw Error("offline");
    },
  });
  await expect(cache.answer(req())).rejects.toThrow("budget exceeded");
  await expect(cache.answer(req())).rejects.toThrow("budget exceeded");
  expect(calls).toBe(2);
  const blocked = new AnswerCache({
    ...config,
    timeoutMs: 5,
    generate: () => new Promise(() => {}),
  });
  await expect(blocked.answer(req())).rejects.toThrow("deadline");
});

test("unapproved generation stays with its original caller, never shared or stored", async () => {
  let n = 0;
  const cache = new AnswerCache({
    ...config,
    generate: async () => String(++n),
  });
  const [owner, waiter] = await Promise.allSettled([
    cache.answer(req()),
    cache.answer(req()),
  ]);
  expect(owner).toEqual({ status: "fulfilled", value: "1" });
  expect(waiter.status).toBe("rejected");
  expect(await cache.answer(req())).toBe("2");
});

test("expired or unapproved imports are misses", async () => {
  for (const hit of [
    { answer: "approved:old", expiresAt: 1 },
    { answer: "private", expiresAt: Date.now() + 5000 },
  ]) {
    const cache = new AnswerCache({ ...config, lookup: async () => hit });
    expect(await cache.answer(req())).toBe("approved:faq");
  }
});

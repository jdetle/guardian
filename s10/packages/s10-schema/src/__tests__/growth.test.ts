import { describe, expect, test } from "bun:test";

import {
  assignVariant,
  attributionAttributes,
  buildAdSpend,
  buildVital,
  experimentsLabel,
  parseForcedVariants,
  parseTouch,
  recordTouch,
  VITALS,
  type VitalName,
} from "../index";

const now = 1_800_000_000_000;

describe("parseTouch", () => {
  test("utm parameters win and are kept verbatim apart from source and medium case", () => {
    const t = parseTouch({
      search: "?utm_source=Instagram&utm_medium=Paid_Social&utm_campaign=Launch&utm_content=reel_a&fbclid=abc",
      referrer: "https://l.instagram.com/",
      host: "example.com",
      pathname: "/start",
      now,
    });
    expect(t).toEqual({
      source: "instagram", medium: "paid_social", campaign: "Launch", content: "reel_a", term: "",
      click_id_type: "fbclid", click_id: "abc", landing_path: "/start",
      referrer_host: "l.instagram.com", at: now,
    });
  });

  test("a bare click id still names the platform", () => {
    expect(parseTouch({ search: "?ttclid=x", host: "example.com", now })).toMatchObject({
      source: "tiktok", medium: "paid_social", click_id_type: "ttclid",
    });
    expect(parseTouch({ search: "gclid=y", host: "example.com", now })).toMatchObject({
      source: "google", medium: "cpc",
    });
  });

  test("an untagged external referrer is classified as search, social or referral", () => {
    const from = (referrer: string) => parseTouch({ search: "", referrer, host: "example.com", now });
    expect(from("https://www.google.com/search?q=x")).toMatchObject({ source: "google.com", medium: "organic" });
    expect(from("https://t.co/abc")).toMatchObject({ source: "twitter", medium: "social" });
    expect(from("https://blog.partner.io/post")).toMatchObject({ source: "blog.partner.io", medium: "referral" });
  });

  test("direct and same-site visits are not touches", () => {
    expect(parseTouch({ search: "", referrer: "", host: "example.com" })).toBeNull();
    expect(parseTouch({ search: "?page=2", referrer: "https://www.example.com/a", host: "example.com" })).toBeNull();
    expect(parseTouch({ search: "", referrer: "https://app.example.com/a", host: "example.com" })).toBeNull();
    expect(parseTouch({ search: "", referrer: "not a url", host: "example.com" })).toBeNull();
  });

  test("values are capped so a hostile link cannot bloat every later event", () => {
    const t = parseTouch({ search: `?utm_campaign=${"x".repeat(5000)}`, host: "example.com", now });
    expect(t?.campaign.length).toBe(200);
  });
});

describe("recordTouch", () => {
  const a = parseTouch({ search: "?utm_source=a", host: "h", now })!;
  const b = parseTouch({ search: "?utm_source=b", host: "h", now: now + 1 })!;
  test("first touch is kept, last touch moves, and a direct visit changes nothing", () => {
    const one = recordTouch(undefined, a);
    const two = recordTouch(one, b);
    expect(two.first?.source).toBe("a");
    expect(two.last?.source).toBe("b");
    expect(recordTouch(two, null)).toEqual(two);
    expect(recordTouch(undefined, null)).toEqual({});
  });
});

describe("assignVariant", () => {
  test("is deterministic and independent per experiment", () => {
    expect(assignVariant("hero", "user-1", ["a", "b"])).toBe(assignVariant("hero", "user-1", ["a", "b"]));
    const same = Array.from({ length: 2000 }, (_, i) => `u${i}`).filter(
      (u) => assignVariant("hero", u, ["a", "b"]) === assignVariant("price", u, ["a", "b"]),
    ).length;
    // Independent 50/50 experiments agree about half the time.
    expect(same).toBeGreaterThan(900);
    expect(same).toBeLessThan(1100);
  });

  test("splits evenly, and by weight", () => {
    const ids = Array.from({ length: 20_000 }, (_, i) => `01HZX${i.toString(36).toUpperCase()}`);
    const count = (variants: Parameters<typeof assignVariant>[2]) => {
      const n: Record<string, number> = {};
      for (const id of ids) {
        const v = assignVariant("exp", id, variants)!;
        n[v] = (n[v] ?? 0) + 1;
      }
      return n;
    };
    const even = count(["control", "benefit", "proof"]);
    for (const v of Object.values(even)) expect(Math.abs(v / ids.length - 1 / 3)).toBeLessThan(0.015);
    const skew = count({ control: 9, test: 1 });
    expect(Math.abs(skew.test / ids.length - 0.1)).toBeLessThan(0.01);
  });

  test("refuses what could not be queried or would never be served", () => {
    expect(assignVariant("has space", "u", ["a", "b"])).toBeNull();
    expect(assignVariant("exp", "", ["a", "b"])).toBeNull();
    expect(assignVariant("exp", "u", [])).toBeNull();
    expect(assignVariant("exp", "u", { a: 0, b: -1 })).toBeNull();
    expect(assignVariant("exp", "u", ["bad name", "ok"])).toBe("ok");
    expect(assignVariant("__proto__", "u", ["a"])).toBe("a");
  });
});

test("experimentsLabel is sorted, stable and drops unusable entries", () => {
  expect(experimentsLabel({ price: "b", hero: "benefit", "bad key": "x", ok: "bad value" })).toBe("hero=benefit;price=b");
  expect(experimentsLabel({})).toBe("");
});

test("parseForcedVariants reads pairs and ignores junk", () => {
  expect(parseForcedVariants("hero:benefit,price:b")).toEqual({ hero: "benefit", price: "b" });
  expect(parseForcedVariants("hero,:b,a:b:c,<x>:y")).toEqual({ a: "b" });
  expect(parseForcedVariants(null)).toEqual({});
});

describe("buildVital", () => {
  test("every vital carries the same attribute keys whatever is known", () => {
    const bare = buildVital("signup.completed");
    const full = buildVital(
      "payment.succeeded",
      { value: 19, currency: "usd", mrr: 19, plan: "pro", label: "annual" },
      {
        attribution: recordTouch(undefined, parseTouch({ search: "?utm_source=x&fbclid=1", host: "h", now })),
        experiments: { hero: "b" },
      },
    );
    const keys = Object.keys(bare.attributes).sort();
    expect(Object.keys(full.attributes).sort()).toEqual(keys);
    for (const name of Object.keys(VITALS) as VitalName[]) {
      expect(Object.keys(buildVital(name, { label: "l" }).attributes).sort()).toEqual(keys);
    }
    // Ingest can only filter and group on these characters.
    for (const k of keys) expect(k).toMatch(/^[A-Za-z0-9_.]+$/);
  });

  test("money and counts are measurements; non-finite numbers are dropped", () => {
    const v = buildVital("payment.succeeded", { value: 19.5, mrr: Number.NaN, quantity: 2, currency: "usd" });
    expect(v.measurements).toEqual({ value: 19.5, quantity: 2 });
    expect(v.attributes.currency).toBe("USD");
    expect(v.attributes.stage).toBe("revenue");
    expect(buildVital("cta.clicked").measurements).toBeUndefined();
  });

  test("the click id is blanked without marketing consent, keys unchanged", () => {
    const attribution = recordTouch(undefined, parseTouch({ search: "?fbclid=secret", host: "h", now }));
    const withheld = attributionAttributes(attribution, { includeClickId: false });
    expect(withheld.click_id).toBe("");
    expect(withheld.click_id_type).toBe("");
    expect(withheld.lt_source).toBe("facebook");
    expect(Object.keys(withheld)).toEqual(Object.keys(attributionAttributes(attribution)));
  });
});

test("buildAdSpend keys spend the way links are tagged", () => {
  const s = buildAdSpend({
    source: "Facebook", campaign: "launch", day: "2026-12-14", amount: 42.5, currency: "usd", clicks: 310,
  });
  expect(s.name).toBe("ad.spend");
  expect(s.attributes).toEqual({ source: "facebook", campaign: "launch", content: "", day: "2026-12-14", currency: "USD" });
  expect(s.measurements).toEqual({ amount: 42.5, clicks: 310 });
});

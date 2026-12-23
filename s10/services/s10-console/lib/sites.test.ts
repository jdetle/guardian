import { expect, test } from "bun:test";
import { pathOf, domainOf, group, segment, compare, change, isAction, prior } from "./sites";
import { resolveScope } from "./enums";

test("URL variants collapse without query or fragment, no double counting", () => {
  const rows = group(
    [
      { key: "https://site.test/verify?a=1", count: 8 },
      { key: "https://www.site.test/verify#tag", count: 2 },
      { key: "/read", count: 3 },
    ],
    pathOf,
  );
  expect(rows).toEqual([
    { key: "/verify", count: 10 },
    { key: "/read", count: 3 },
  ]);
  expect(group(rows, segment)).toEqual([
    { key: "Verification", count: 10 },
    { key: "Content", count: 3 },
  ]);
  expect(segment("/news-sitemap.xml")).toBe("Crawlers");
  expect(segment("/posts/verification-isnt-understanding")).toBe("Content");
  expect(pathOf("bad")).toBe("(unknown)");
  expect(domainOf("https://google.com/?q=private")).toBe("google.com");
  expect(domainOf("")).toBe("Unknown");
  expect(domainOf("$direct")).toBe("Direct");
});
test("compares the entire union and keeps partial coverage distinct from zero", () => {
  const a = [{ key: "new", count: 6 }],
    b = [{ key: "lost", count: 42 }];
  expect(compare(a, b).map((x) => x.delta)).toEqual([-42, 6]);
  expect(compare(a, b, true).map((x) => x.delta)).toEqual([undefined, undefined]);
  expect(change(undefined, 0)).toBe("—");
  expect(change(1, 0)).toBe("New");
  expect(change(0, 4)).toBe("−100.0%");
  const s = resolveScope({ tenant: "rust-blog", win: "7d" });
  expect(prior(s).toMs).toBe(s.fromMs);
  expect(prior(s).fromMs).toBe(s.toMs - 14 * 86400000);
});
test("the starter funnel skips automatic events", () => {
  expect(
    [
      "$pageleave",
      "flag.evaluated",
      "post_read",
      "web_vitals",
      "synthetic.delivery_check",
      "site_access_verified",
    ].filter(isAction),
  ).toEqual(["post_read", "site_access_verified"]);
});

import { historicalPath, navigationLabel } from "./sites";
test("named screens remain distinct from URLs", () => {
  expect(navigationLabel({ page: "pricing" })).toBe("pricing");
  expect(navigationLabel({ page: "/auth?code=ignored" })).toBe("(unknown)");
  expect(navigationLabel(null)).toBe("(unknown)");
});

test("the old page relay maps only trusted screen groups and never becomes a conversion", () => {
  const old = { name: "navigation.viewed", resource: { service_name: "agentdds-web" },
    attributes: { page: "pricing" } };
  expect(historicalPath("agentdds", old)).toBe("/pricing");
  expect(historicalPath("agentdds", { ...old, attributes: { page: "/private?id=secret" } })).toBe("/(other)");
  expect(historicalPath("agentdds", { ...old, resource: {} })).toBeUndefined();
  expect(historicalPath("other", old)).toBeUndefined();
  expect(isAction(old.name)).toBe(false);
});

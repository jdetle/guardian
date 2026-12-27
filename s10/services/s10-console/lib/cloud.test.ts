import { describe, expect, test } from "bun:test";

import { money, notice, parseCloud, type Cloud } from "./cloud";
import { checkPlan } from "./cloud-plan";

const NOW = Date.parse("2026-12-25T12:00:00Z");
const body = {
  at: "2026-12-25T10:00:00Z", paceDays: ["2026-12-20", "2026-12-23"], currency: "USD", complete: true, budget: 100, runRate: 300, monthToDate: 200,
  findings: [{ id: "over:all", severity: "critical", title: "over", monthly: 200, resource: "all", fix: "x" },
    { id: "sample:pull", severity: "critical", title: "pull runs a sample image", monthly: 22, resource: "pull", fix: "delete" },
    { id: "bad", severity: "loud", title: "x" }],
  resources: [
    { name: "web", kind: "microsoft.app/containerapps", account: "a", monthly: 80, before: 40, size: { cpu: 1, gib: 2, min: 1, max: 2 } },
    { name: "db1", kind: "pg", account: "a", monthly: 16, before: 16 }, { name: "db2", kind: "pg", account: "a", monthly: 16, before: 16 },
    { name: "broken", kind: "pg", account: "a", monthly: "16" }],
};
const cloud = parseCloud(body) as Cloud;
const say = { why: "w", risk: "r" };

describe("the reading", () => {
  test("keeps what is sound and drops the rest", () => {
    expect(cloud.findings.length).toBe(2);
    expect(cloud.resources.map((r) => r.name)).toEqual(["web", "db1", "db2"]);
    expect(parseCloud({})).toBeNull();
    expect(parseCloud(null)).toBeNull();
  });
  test("an amount that did not arrive is unknown, not zero", () => {
    expect(money(parseCloud({ at: body.at })!.runRate)).toBe("unknown");
    expect(money(123.84)).toBe("$124");
    expect(money(5.5)).toBe("$5.50");
  });
});

describe("the strip above every page", () => {
  test("over budget wins, and names the worst cause", () => {
    expect(notice({ state: "read", cloud }, NOW)).toEqual({ tone: "bad", title: "Cloud bill over budget: $300 a month against $100", detail: "pull runs a sample image" });
  });
  test("a reading that stopped arriving is a warning", () => {
    expect(notice({ state: "read", cloud: { ...cloud, runRate: 50 } }, NOW + 3 * 86_400_000)?.title).toContain("not been read");
  });
  test("quiet when the bill is fine, or when nobody sends one", () => {
    expect(notice({ state: "read", cloud: { ...cloud, runRate: 50, findings: [] } }, NOW)).toBeNull();
    expect(notice({ state: "none" }, NOW)).toBeNull();
  });
});

describe("a plan", () => {
  test("is priced by the code", () => {
    const got = checkPlan(cloud, [
      { resource: "web", action: "resize", cpu: 0.5, gib: 1, ...say }, { resource: "db1", action: "merge_into", into: "db2", ...say }]);
    expect(got.changes.map((c) => c.saves)).toEqual([40, 16]);
    expect(got.after).toBe(244);
    expect(got.refused).toEqual([]);
  });
  test("cannot use a made-up resource, a bigger size or a target that goes away", () => {
    const got = checkPlan(cloud, [
      { resource: "ghost", action: "delete", ...say }, { resource: "web", action: "resize", cpu: 2, gib: 4, ...say },
      { resource: "db1", action: "merge_into", into: "db2", ...say }, { resource: "db2", action: "delete", ...say },
      { resource: "db2", action: "delete", ...say }]);
    expect(got.changes.map((c) => c.resource)).toEqual(["db2"]);
    expect(got.refused.length).toBe(4);
  });
  test("needs a reason and a risk", () => {
    expect(checkPlan(cloud, [{ resource: "db1", action: "delete", why: "", risk: "r" }]).changes).toEqual([]);
    expect(checkPlan(cloud, "nonsense").changes).toEqual([]);
  });
});

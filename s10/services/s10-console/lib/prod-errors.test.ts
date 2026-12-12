import { describe, expect, test } from "bun:test";

import {
  DEFAULT_WINDOW_MIN,
  MAX_ERRORS,
  MAX_WINDOW_MIN,
  bearerMatches,
  buildFeed,
  parseWindowMin,
  tenantsToCheck,
} from "./prod-errors";
import type { IssueRecord } from "./s10";

const NOW = 1_800_000_000_000;
const HOUR = 3_600_000;

function issue(over: Partial<IssueRecord>): IssueRecord {
  return {
    fingerprint: "fp",
    title: "TypeError: boom",
    count: 3,
    first_seen_ms: NOW - 2 * HOUR,
    last_seen_ms: NOW - 60_000,
    affected_users: 2,
    latest_signal_id: "SIG1",
    severity: "error",
    status: "open",
    status_updated_ms: 0,
    regressed: false,
    ...over,
  };
}

describe("bearerMatches", () => {
  test("accepts the exact token", () => {
    expect(bearerMatches("Bearer s3cret", "s3cret")).toBe(true);
    expect(bearerMatches("bearer s3cret", "s3cret")).toBe(true);
  });
  test("rejects wrong, missing, or prefix tokens", () => {
    expect(bearerMatches("Bearer nope", "s3cret")).toBe(false);
    expect(bearerMatches("Bearer s3cre", "s3cret")).toBe(false);
    expect(bearerMatches(null, "s3cret")).toBe(false);
    expect(bearerMatches("s3cret", "s3cret")).toBe(false);
  });
  test("an unset token never matches, even an empty bearer", () => {
    expect(bearerMatches("Bearer ", undefined)).toBe(false);
    expect(bearerMatches("Bearer x", "")).toBe(false);
  });
});

describe("parseWindowMin", () => {
  test("defaults and clamps", () => {
    expect(parseWindowMin(null)).toBe(DEFAULT_WINDOW_MIN);
    expect(parseWindowMin("abc")).toBe(DEFAULT_WINDOW_MIN);
    expect(parseWindowMin("0")).toBe(DEFAULT_WINDOW_MIN);
    expect(parseWindowMin("15")).toBe(15);
    expect(parseWindowMin("99999")).toBe(MAX_WINDOW_MIN);
  });
});

describe("tenantsToCheck", () => {
  test("drops the console's own tenant and idle tenants", () => {
    expect(
      tenantsToCheck([
        { tenant_id: "s10-console", count: 50 },
        { tenant_id: "shop", count: 4 },
        { tenant_id: "idle", count: 0 },
        { tenant_id: "blog", count: 9 },
      ]),
    ).toEqual(["blog", "shop"]);
  });
});

describe("buildFeed", () => {
  const base = { now: NOW, windowMs: HOUR, consoleUrl: "https://console.example/", failures: [] };

  test("keeps open issues seen inside the window, newest first, with deep links", () => {
    const feed = buildFeed({
      ...base,
      issuesByTenant: new Map([
        ["shop", [issue({ fingerprint: "old", last_seen_ms: NOW - 5 * 60_000 })]],
        ["blog", [issue({ fingerprint: "new", latest_signal_id: "SIG9" })]],
      ]),
    });
    expect(feed.errors.map((e) => e.fingerprint)).toEqual(["new", "old"]);
    expect(feed.errors[0].url).toBe("https://console.example/bug?tenant=blog&win=24h&from=1799996400000&to=1800000000000&signal=SIG9");
    expect(feed.console_url).toBe("https://console.example");
    expect(feed.tenants_checked).toBe(2);
  });

  test("drops resolved/ignored issues unless regressed, and stale ones", () => {
    const feed = buildFeed({
      ...base,
      issuesByTenant: new Map([
        [
          "shop",
          [
            issue({ fingerprint: "resolved", status: "resolved" }),
            issue({ fingerprint: "ignored", status: "ignored" }),
            issue({ fingerprint: "back", status: "resolved", regressed: true }),
            issue({ fingerprint: "stale", last_seen_ms: NOW - 2 * HOUR }),
          ],
        ],
      ]),
    });
    expect(feed.errors.map((e) => e.fingerprint)).toEqual(["back"]);
  });

  test("reports failed tenants and caps the list", () => {
    const many = Array.from({ length: MAX_ERRORS + 5 }, (_, i) =>
      issue({ fingerprint: `f${i}`, last_seen_ms: NOW - i }),
    );
    const feed = buildFeed({
      ...base,
      failures: ["zeta", "alpha"],
      issuesByTenant: new Map([["shop", many]]),
    });
    expect(feed.errors).toHaveLength(MAX_ERRORS);
    expect(feed.tenant_failures).toEqual(["alpha", "zeta"]);
    expect(feed.tenants_checked).toBe(3);
  });
});


test("generation links preserve the issue, occurrence and absolute window", () => {
  const now = 1_800_000_000_000;
  const feed = buildFeed({
    now, windowMs: 60_000, consoleUrl: "https://console.example",
    failures: [], hasMore: true,
    issuesByTenant: new Map([["blog", [{
      fingerprint: "ai-issue", occurrence_kind: "generation", status: "open", title: "generation failed",
      count: 1, first_seen_ms: now - 100, last_seen_ms: now - 50, affected_users: 1,
      latest_signal_id: "generation-id", severity: "error", status_updated_ms: 0, regressed: false,
    }]]]),
  });
  const url = new URL(feed.errors[0].url);
  expect(url.pathname).toBe("/llm");
  expect(url.searchParams.get("issue")).toBe("ai-issue");
  expect(url.searchParams.get("generation")).toBe("generation-id");
  expect(url.searchParams.get("from")).toBe(String(now - 60_000));
  expect(feed.has_more).toBe(true);
});

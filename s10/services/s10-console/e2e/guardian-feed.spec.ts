/* The Guardian dashboard's feed of live prod errors. It is reached with a
   bearer token, never the console session cookie, so these requests use a
   fresh request context with no cookies. */
import { expect, request, test } from "@playwright/test";

import { BASE_URL, GUARDIAN_TOKEN } from "./constants";

const FEED = "/api/guardian/prod-errors?window_min=1440";

test("feed rejects a missing or wrong token without redirecting to login", async () => {
  const api = await request.newContext({ baseURL: BASE_URL });
  const none = await api.get(FEED, { maxRedirects: 0 });
  expect(none.status()).toBe(401);
  const wrong = await api.get(FEED, { headers: { authorization: "Bearer nope" }, maxRedirects: 0 });
  expect(wrong.status()).toBe(401);
  await api.dispose();
});

test("feed lists open prod issues with console deep links", async ({ page }) => {
  const api = await request.newContext({ baseURL: BASE_URL });
  const res = await api.get(FEED, { headers: { authorization: `Bearer ${GUARDIAN_TOKEN}` } });
  expect(res.status()).toBe(200);
  const feed = await res.json();
  expect(feed.environment_scope).toBe("production");
  expect(feed.window_ms).toBe(1440 * 60_000);
  expect(feed.tenants_checked).toBeGreaterThan(0);
  expect(feed.tenant_failures).toEqual([]);
  expect(feed.errors.length).toBeGreaterThan(0);
  for (const e of feed.errors) {
    expect(e.tenant).not.toBe("s10-console");
    expect(e.url).toContain(`${BASE_URL}/bug?tenant=${encodeURIComponent(e.tenant)}`);
  }
  await page.goto(feed.errors[0].url);
  await expect(page.getByText("cannot read properties of undefined (reading 'total')", { exact: false }).first()).toBeVisible();
  // newest first
  const seen = feed.errors.map((e: { last_seen_ms: number }) => e.last_seen_ms);
  expect([...seen].sort((a, b) => b - a)).toEqual(seen);
  await api.dispose();
});

/* Capability tour of the s10 console against the mock backend.
   Each test = one video. Pauses are deliberate so viewers can read. */
import { expect, test, type Page } from "@playwright/test";

const beat = (page: Page, ms = 1800) => page.waitForTimeout(ms);
async function glide(page: Page, px = 500, steps = 4) {
  for (let i = 0; i < steps; i++) { await page.mouse.wheel(0, px); await beat(page, 700); }
  await page.evaluate(() => window.scrollTo({ top: 0, behavior: "smooth" }));
  await beat(page, 800);
}
const h1 = (page: Page, text: string | RegExp) => expect(page.locator("h1.page-h1")).toHaveText(text);

test("01 overview: volume, kinds, ingest integrity, content", async ({ page }) => {
  await page.goto("/?win=30d");
  await h1(page, "Your sites");
  await beat(page, 2500);
  await glide(page);
  await page.goto("/?win=30d&tenant=rust-blog");
  await expect(page.getByText("What changed", { exact: true })).toBeVisible();
  await beat(page);
  await glide(page);
});

test("02 signals explorer + Ask (natural-language analysis)", async ({ page }) => {
  await page.goto("/signals?win=24h");
  await beat(page, 2500);
  await glide(page, 400, 3);
  await page.getByTestId("ask-input").pressSequentially("which kind dominates this window?", { delay: 40 });
  await page.getByTestId("ask-submit").click();
  await beat(page, 4000);
  await glide(page, 400, 3);
  await page.goto("/ask?win=30d");
  await page.getByRole("button", { name: "signals by kind" }).click();
  await expect(page.getByRole("button", { name: "Pin to board" })).toBeVisible();
  await beat(page, 2500);
  await page.getByRole("button", { name: "Pin to board" }).click();
  await beat(page, 2500);
});

test("03 errors: bug grouping, context, resolve/reopen", async ({ page }) => {
  await page.goto("/bug?win=30d");
  await beat(page, 2500);
  await page.locator("tr", { hasText: "checkout-total-undefined" }).first().click();
  await beat(page, 3000);
  await glide(page, 500, 4);
  await page.goto("/bug?tenant=rust-blog&win=30d");
  const row = page.locator("tr", { has: page.getByRole("button", { name: "resolve" }) }).first();
  await beat(page);
  await row.getByRole("button", { name: "resolve" }).click();
  await beat(page);
  await page.getByRole("button", { name: "resolved", exact: true }).click();
  await beat(page, 2500);
});

test("04 product analytics: funnel, retention, breakdowns", async ({ page }) => {
  await page.goto("/funnel?tenant=rust-blog&win=30d&fsteps=page_view,session_start&fwin=720");
  await h1(page, "Funnel");
  await beat(page, 3000);
  await page.goto("/retention?tenant=rust-blog&win=30d&rcohort=page_view&rgran=week&rperiods=4");
  await beat(page, 3000);
  await glide(page, 400, 2);
  await page.goto("/analytics?tenant=rust-blog&win=30d&bkind=page&bdim=context.pathname");
  await beat(page, 3000);
  await glide(page, 400, 2);
});

test("05 performance: web vitals + latency", async ({ page }) => {
  await page.goto("/perf?tenant=rust-blog&win=30d");
  await beat(page, 3000);
  await glide(page, 500, 4);
});

test("06 LLM cost + AI operation lookup", async ({ page }) => {
  await page.goto("/llm?win=30d");
  await expect(page.getByRole("region", { name: "AI operations" })).toBeVisible();
  await beat(page, 3000);
  await glide(page, 500, 3);
  await page.goto("/llm?tab=generations&tenant=rust-blog");
  await page.getByLabel("Provider request ID").pressSequentially("req-first/429", { delay: 50 });
  await page.getByRole("button", { name: "Find attempt" }).click();
  await expect(page.getByRole("region", { name: "AI operation", exact: true })).toBeVisible();
  await beat(page, 3500);
});

test("07 operations: alerts, signal logs, infra logs", async ({ page }) => {
  await page.goto("/alerts?win=30d");
  await beat(page, 3000);
  await glide(page, 500, 3);
  await page.goto("/log-signals?win=30d");
  await beat(page, 2500);
  await page.goto("/logs?win=24h");
  await beat(page, 3000);
});

test("08 multi-tenant RBAC: operator vs viewer", async ({ page }) => {
  await page.goto("/tenants");
  await beat(page, 2500);
  await page.goto("/signals?role=operator&tenant=all&win=30d");
  await beat(page, 2500);
  await page.goto("/signals?role=viewer&tenant=rust-blog&win=30d");
  await beat(page, 2500);
  await page.goto("/admin?role=viewer&tenant=rust-blog");
  await beat(page, 2500);
  await page.goto("/admin?win=30d");
  await beat(page, 2500);
  await glide(page, 500, 2);
});

test("09 chart gallery + DAG viewer", async ({ page }) => {
  await page.goto("/states");
  await beat(page, 2500);
  await glide(page, 700, 5);
  await page.goto("/dag");
  await page.getByRole("button", { name: "Load sample" }).click();
  await beat(page, 3000);
});

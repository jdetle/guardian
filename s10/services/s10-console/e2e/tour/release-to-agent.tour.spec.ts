/* Narrated tour: "A release broke checkout: from alert to agent brief".
   One video against the mock backend; the script is narration/release-to-agent.json
   and each say() holds the picture for the length of its sentence. */
import { expect, test, type Locator } from "@playwright/test";

import { BASE_URL } from "../constants";
import { FLAGSHIP_TRACE_ID } from "../fixtures/corpus";
import { say, startNarration, writeTimeline } from "./narration";

const TOUR = "release-to-agent";
const ISSUES = "/bug?tenant=rust-blog&win=24h";
const show = (target: Locator, block: ScrollLogicalPosition = "start") =>
  target.evaluate((el, b) => el.scrollIntoView({ behavior: "smooth", block: b }), block);

// Compile the routes before the video starts, so no beat waits on the dev server.
test.beforeAll(async ({ request }) => {
  for (const url of ["/alerts?tenant=rust-blog&win=24h", ISSUES, `${ISSUES}&trace=${FLAGSHIP_TRACE_ID}`]) {
    await request.get(url);
  }
});

test.beforeEach(async ({ page, context }) => {
  startNarration(TOUR);
  await context.grantPermissions(["clipboard-read", "clipboard-write"], { origin: BASE_URL });
  expect(page.video()).not.toBeNull();
});

test("release to agent: from a firing alert to a brief for the coding agent", async ({ page }, testInfo) => {
  const row = page.locator("tr", { hasText: "checkout-total-undefined" }).first();
  const handoff = page.getByRole("region", { name: "Hand to your agent" });
  const brief = handoff.getByTestId("agent-brief");

  await say(page, "problem", async () => {
    await page.goto("/alerts?tenant=rust-blog&win=24h");
    await page.locator("tr", { hasText: "rust-blog bug spike" }).hover();
  });

  await say(page, "issues", async () => {
    await page.goto(ISSUES);
    await row.hover();
  });

  await say(page, "release", async () => {
    await row.click();
    await expect(page.locator(".chip", { hasText: "release rust-blog@2026.05.3" })).toBeVisible();
  });

  await say(page, "stack", async () => {
    await show(page.locator(".panel", { hasText: "Stack trace" }).first());
    await expect(page.getByText("return cart.total + cart.shipping;")).toBeVisible();
  });

  await say(page, "request", async () => {
    await page.goto(`${page.url()}&trace=${FLAGSHIP_TRACE_ID}`);
    await expect(page.getByText("GET /checkout")).toBeVisible();
  });

  await say(page, "handoff", async () => {
    await show(handoff);
    await page.waitForTimeout(900);
    await handoff.getByRole("button", { name: "Copy brief for your agent" }).click();
    await expect(handoff.getByRole("status")).toHaveText(/^Copied/);
    await expect(brief).toContainText("- Tenant: `rust-blog`");
  });

  await say(page, "instructions", async () => {
    await expect(brief).toContainText("`get_bug_context`");
    await brief.evaluate((el) => el.scrollTo({ top: el.scrollHeight, behavior: "smooth" }));
  });

  await say(page, "close", () => brief.evaluate((el) => el.scrollTo({ top: 0, behavior: "smooth" })));

  writeTimeline(testInfo);
});

/* "Hand to your agent" on the bug detail: one click copies a brief built from
   the page, the preview shows the same text, and the page hydrates cleanly. */
import { expect, test, type Page } from "@playwright/test";

import { BASE_URL } from "./constants";
import { FLAGSHIP_TRACE_ID } from "./fixtures/corpus";

const HYDRATION = /hydrat|#41[89]|#42[35]/i;
const MESSAGE = "cannot read properties of undefined (reading 'total')";

function watchHydration(page: Page) {
  const errors: string[] = [];
  page.on("console", (m) => { if (m.type() === "error" && HYDRATION.test(m.text())) errors.push(m.text()); });
  page.on("pageerror", (e) => { if (HYDRATION.test(e.message)) errors.push(e.message); });
  return errors;
}

test("copies a brief for the flagship issue and shows it in the preview", async ({ page, context }) => {
  await context.grantPermissions(["clipboard-read", "clipboard-write"], { origin: BASE_URL });
  const errors = watchHydration(page);
  await page.goto("/bug?tenant=rust-blog&win=30d");
  await page.locator("tr", { hasText: "checkout-total-undefined" }).first().click();
  const signal = new URL(await page.waitForURL(/signal=/).then(() => page.url())).searchParams.get("signal")!;

  const panel = page.getByRole("region", { name: "Hand to your agent" });
  const preview = panel.getByTestId("agent-brief");
  const status = panel.getByRole("status");
  await expect(preview).toBeHidden();
  await expect(status).toHaveText("");

  // Keyboard reachable: focus the real button and press Enter.
  const button = panel.getByRole("button", { name: "Copy brief for your agent" });
  await button.focus();
  await page.keyboard.press("Enter");
  await expect(status).toHaveText("Copied. Paste it into your agent.");
  await expect(preview).toBeVisible();

  const issueUrl = `${BASE_URL}/bug?tenant=rust-blog&signal=${signal}`;
  for (const text of [
    `- Error: \`${MESSAGE}\``,
    "- Fingerprint: `checkout-total-undefined`",
    `- Signal ID: \`${signal}\``,
    "- Tenant: `rust-blog`",
    "- Environment: `production`",
    "- Release: `rust-blog@2026.05.3`",
    "- Occurrences, last 24h: 37",
    "- Users affected: 12",
    "- First seen: unknown",
    `- Issue in the s10 console: ${issueUrl}`,
    `- Example trace: ${issueUrl}&trace=${FLAGSHIP_TRACE_ID}`,
    "at computeOrderTotal (app/checkout/total.ts:42:18) [app]",
    `call \`get_bug_context\` with \`signal_id\` set to \`${signal}\``,
    "write a test that fails with this error",
  ]) await expect(preview).toContainText(text);

  // Tenant and environment are in the brief because the page shows them.
  await expect(page.locator(".chip", { hasText: "tenant rust-blog" })).toBeVisible();
  await expect(page.locator(".chip", { hasText: "production" })).toBeVisible();

  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(await preview.textContent());

  // The deep links in the brief open the issue and its example request.
  await page.goto(`${issueUrl}&trace=${FLAGSHIP_TRACE_ID}`);
  await expect(page.getByText("GET /checkout")).toBeVisible();
  await expect(page.locator("h1.page-h1")).toHaveText(MESSAGE);
  expect(errors).toEqual([]);
});

test("a viewer's brief leaves out what the page hides from that role", async ({ page }) => {
  const errors = watchHydration(page);
  await page.goto("/bug?tenant=rust-blog&win=30d");
  await page.locator("tr", { hasText: "checkout-total-undefined" }).first().click();
  await page.waitForURL(/signal=/);
  const url = new URL(page.url());
  const signal = url.searchParams.get("signal")!;
  url.searchParams.set("role", "viewer");
  await page.goto(url.toString());

  const panel = page.getByRole("region", { name: "Hand to your agent" });
  await panel.getByText("Preview the brief").click();
  const preview = panel.getByTestId("agent-brief");
  await expect(preview).toContainText("- Tenant: `rust-blog`");
  for (const label of ["Signal ID", "Users affected", "Issue in the s10 console", "Example trace"]) {
    await expect(preview).toContainText(`- ${label}: unknown`);
  }
  await expect(preview).toContainText("call `recent_bugs` with `tenant_id` set to `rust-blog`");
  await expect(preview).not.toContainText(signal);
  await expect(preview).not.toContainText("computeOrderTotal");
  expect(errors).toEqual([]);
});

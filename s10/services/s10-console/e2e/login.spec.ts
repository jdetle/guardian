/* ============================================================================
   Logged-out surface. Runs under the `logged-out` project (empty storageState),
   so no s10c_session cookie exists. We assert two things without ever touching
   the real Entra device-code flow:
     1. /login renders the sign-in card.
     2. A gated route bounces an anonymous visitor back to /login.
   We deliberately do NOT click "Start sign-in" — that would drive the real MSAL
   device-code request. The mocked-login path is exercised by auth.setup.ts,
   which mints the session cookie directly.
   ============================================================================ */
import { expect, test } from "@playwright/test";

test("login page renders the Entra sign-in card", async ({ page }) => {
  await page.goto("/login");
  await expect(page.locator("h1")).toHaveText("s10 console");
  await expect(page.getByRole("button", { name: "Start sign-in" })).toBeVisible();
  await expect(page.getByText("device-code flow", { exact: false })).toBeVisible();
  await page.screenshot({ path: "test-results/screens/login.png", fullPage: true });
});

test("anonymous visit to a gated route redirects to /login", async ({ page }) => {
  await page.goto("/");
  await expect(page).toHaveURL(/\/login$/);
  await expect(page.getByRole("button", { name: "Start sign-in" })).toBeVisible();
});

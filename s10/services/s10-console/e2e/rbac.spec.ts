/* ============================================================================
   RBAC walkthrough — proves the console's role degradation against the mocked
   backend's act-as redaction. Role is a URL param (?role=), so we reuse the
   operator session cookie and switch roles via navigation; the mock applies the
   same anonymized-row / lock behaviour the real s10-query enforces.
   ============================================================================ */
import { expect, test } from "@playwright/test";

test("viewer Signals view is redacted; operator is full", async ({ page }) => {
  // viewer → redacted eyebrow + identity filters disabled
  await page.goto("/signals?role=viewer&tenant=rust-blog&win=30d");
  await expect(page.getByText("redacted view")).toBeVisible();
  await expect(page.getByPlaceholder("distinct_id")).toBeDisabled();
  await expect(page.getByPlaceholder("trace_id")).toBeDisabled();
  await page.screenshot({ path: "test-results/screens/signals-viewer.png", fullPage: true });

  // operator → full envelopes + identity filters enabled
  await page.goto("/signals?role=operator&tenant=all&win=30d");
  await expect(page.getByText("full envelopes")).toBeVisible();
  await expect(page.getByPlaceholder("distinct_id")).toBeEnabled();
});

test("Admin cross-tenant data is locked for non-operator roles", async ({ page }) => {
  await page.goto("/admin?role=viewer&tenant=rust-blog");
  await expect(page.locator("h1.page-h1")).toHaveText("Admin");
  await expect(page.getByText("operator only").first()).toBeVisible();
  await expect(page.getByText("Cross-tenant data is restricted")).toBeVisible();
  await page.screenshot({ path: "test-results/screens/admin-viewer.png", fullPage: true });
});

test("query_key role sees the admin nav item locked", async ({ page }) => {
  await page.goto("/?role=query_key&tenant=rust-blog");
  // the Admin rail item is rendered as a locked div (not a link) for query_key
  await expect(page.locator(".nav-item.locked", { hasText: "Admin" })).toBeVisible();
});

test("Bug context redacts the user count for viewer", async ({ page }) => {
  // operator → drill into the crash detail → real distinct-identity count shown
  await page.goto("/bug?role=operator&tenant=all&win=30d");
  await expect(page.locator("th", { hasText: "users" })).toBeVisible();
  await page.locator("tr", { hasText: "checkout-total-undefined" }).first().click();
  await expect(page.getByText("distinct identities")).toBeVisible();

  // viewer → the bug list redacts user counts: a viewer never sees the users
  // column or the distinct-identity figure (coworker signals are anonymized
  // server-side, so the count cannot leak).
  await page.goto("/bug?role=viewer&tenant=rust-blog&win=30d");
  await expect(page.locator("h1.page-h1")).toBeVisible();
  await expect(page.locator("th", { hasText: "users" })).toHaveCount(0);
  await expect(page.getByText("distinct identities")).toHaveCount(0);
});

import { expect, test } from "@playwright/test";

test("finds a failed provider attempt and shows the eventual answer", async ({ page }) => {
  await page.goto("/llm?tab=generations&tenant=rust-blog");
  await page.getByLabel("Provider request ID").fill("req-first/429");
  await page.getByRole("button", { name: "Find attempt" }).click();

  const operation = page.getByRole("region", { name: "AI operation", exact: true });
  await expect(operation).toContainText("Final outcome success");
  await expect(operation).toContainText("Tool execution · attempt 2");
  await expect(operation).toContainText("100 ms");
  await operation.getByRole("link", { name: "Jump to matching attempt" }).click();
  await expect(page).toHaveURL(/#attempt-first$/);
  const failed = operation.locator("#attempt-first");
  await expect(failed).toContainText("HTTP 429");
  await expect(failed.locator("dl > div", { hasText: "First output" }).locator("dd")).toHaveText("unknown");
});

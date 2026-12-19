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

test("triage a retry and take a synthetic case back to CI", async ({ page }) => {
  await page.goto("/llm?tab=generations&tenant=rust-blog&provider_request_id=req-first%2F429");
  const panel = page.getByRole("region", { name: "Release investigation" });
  await expect(panel).toContainText("v2 · selected");
  await expect(panel).toContainText("33.3% (1/3)");
  await expect(panel).toContainText("0.0% (0/3)");
  await expect(panel).toContainText("Provider throttled. Retrying once.");
  await expect(panel).not.toContainText("private mock payload");
  await panel.getByText("Permalink to this investigation").click();
  await expect(page).toHaveURL(/from=\d+&to=\d+/);
  await panel.getByText("Review synthetic retry case").click();
  const href = await panel.getByText("Download synthetic case").getAttribute("href");
  const fixture = decodeURIComponent(href!.split(",")[1]);
  expect(fixture).not.toContain("req-first");
  expect(JSON.parse(fixture).expected).toMatchObject({ attempts: 2, outcome: "success" });
});

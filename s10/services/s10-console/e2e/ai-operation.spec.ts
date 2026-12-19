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
  const selected = panel.getByRole("row", { name: /v2 · selected/ });
  await expect(selected.getByRole("cell").nth(3)).toHaveText("33.3% (1/3)");
  await expect(selected).toContainText("$0.016 (partial)");
  await expect(selected).toContainText("3/4 priced");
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

test("a provider investigation keeps its window and tenant in the partial waterfall", async ({ page }) => {
  await page.goto("/llm?tab=generations&tenant=rust-blog&provider_request_id=req-first%2F429");
  const panel = page.getByRole("region", { name: "Release investigation" });
  await panel.getByText("Permalink to this investigation").click();
  await expect(page).toHaveURL(/from=\d+&to=\d+/);
  const original = new URL(page.url()).searchParams;
  await panel.getByText("Open trace").click();
  await expect(page).toHaveURL(/\/bug\?.*trace=trace-a/);
  const current = new URL(page.url()).searchParams;
  for (const key of ["from", "to", "tenant", "role"]) {
    expect(current.get(key)).toBe(original.get(key));
  }
  await expect(page.getByText("The time window filters related bugs.", { exact: false })).toBeVisible();
  await expect(page.getByText("Partial trace.", { exact: false })).toBeVisible();
  await expect(page.getByText("+25 ms · 50 ms")).toBeVisible();
  await expect(page.getByText("Foreign span")).toHaveCount(0);
});

test("a failed trace lookup is distinct from an empty trace", async ({ page }) => {
  await page.goto("/bug?tenant=rust-blog&trace=offline");
  await expect(page.getByText("Trace unavailable.", { exact: false })).toBeVisible();
  await page.goto("/bug?tenant=rust-blog&trace=empty");
  await expect(page.getByText("No spans returned for this trace.")).toBeVisible();
});

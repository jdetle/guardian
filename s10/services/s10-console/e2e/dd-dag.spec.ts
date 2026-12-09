/* /dag renders a /dd decomposition as a semiotic sankey: load the bundled
   worked example, assert the chart paints and the SMART drill-in works, and
   capture the page for stack-PR visual diffing. */
import { expect, test } from "@playwright/test";

test("DAG page renders the dd sample and opens a SMART contract", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 1700 });
  await page.goto("/dag");

  await expect(page.getByText("Decomposition DAG").first()).toBeVisible();
  await page.getByRole("button", { name: "Load sample" }).click();

  // Stats row reflects the parsed sample (8 nodes, 1 leaf, tier chip).
  await expect(page.getByText("nodes: 8")).toBeVisible();
  await expect(page.getByText("tier: Overloaded")).toBeVisible();

  // The sankey painted marks inside its panel (canvas-first, svg fallback).
  const marks = page.locator(".panel canvas, .panel svg");
  await expect.poll(async () => marks.count(), { timeout: 10_000 }).toBeGreaterThanOrEqual(1);

  // Malformed input degrades to a labeled error, not a broken page.
  await page.getByRole("textbox").fill("{not json");
  await expect(page.getByText(/Not valid JSON/)).toBeVisible();
  await page.getByRole("button", { name: "Load sample" }).click();
  await expect(page.getByText("nodes: 8")).toBeVisible();

  // SMART drill-in: pick the multi-parent consequence node.
  await page.getByRole("button", { name: /CI pipeline passes all checks/ }).click();
  await expect(page.getByText("n7 · SMART contract")).toBeVisible();
  await expect(page.getByText("parents: n4, n5, n6")).toBeVisible();
  await expect(page.locator(".chip", { hasText: "environment_drift" })).toBeVisible();

  await page.screenshot({ path: "test-results/screens/dd-dag.png" });
});

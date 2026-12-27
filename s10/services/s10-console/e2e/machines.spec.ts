import { expect, test } from "@playwright/test";

test("Guardian pressure uses observed time and stays within the selected site", async ({ page }) => {
  await page.goto("/machines?tenant=rust-blog");
  const studio = page.getByRole("row").filter({ hasText: "studio" });
  await expect(studio.getByRole("cell")).toHaveText(["studio", "10.0%", "25.0%", "50.0%", "2.0 min"]);
  const legacy = page.getByRole("row").filter({ hasText: "legacy" });
  await expect(legacy.getByRole("cell")).toHaveText(["legacy", "—", "—", "50.0%", "—"]);
  await page.goto("/machines?tenant=_platform");
  await expect(page.getByText("No Guardian readings in this window")).toBeVisible();
  await expect(studio).toHaveCount(0);
});

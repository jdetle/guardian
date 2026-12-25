/* The cloud bill: a strip on every screen, a page that ranks the fixes, and a
   plan whose prices the console works out. */
import { expect, test } from "@playwright/test";

test("a bill over its ceiling shows above every screen, and leads to the fixes", async ({ page }) => {
  for (const at of ["/", "/bug", "/analytics"]) {
    await page.goto(at);
    await expect(page.locator(".cost-banner")).toContainText("Cloud bill over budget: $312 a month against $100");
  }
  await page.locator(".cost-banner").click();
  await expect(page).toHaveURL(/\/cost/);
  await expect(page.locator("h1")).toHaveText("Cloud cost");
  const first = page.getByRole("region", { name: "Fix first" }).getByRole("listitem");
  await expect(first.nth(1)).toContainText("sample image");
  await expect(first.nth(1)).toContainText("$22/mo");
});

test("a plan is priced by the console, and says what to check first", async ({ page }) => {
  await page.goto("/cost");
  await page.getByRole("button", { name: "Ask Claude" }).click();
  const plan = page.getByRole("region", { name: "A cheaper design" });
  await expect(plan).toContainText("Delete storefront");
  await expect(plan).toContainText("saves $158");
  await expect(plan).toContainText("$55 over the ceiling");
  await expect(plan).toContainText("Check first");
});

test("only an operator sees the bill", async ({ page }) => {
  await page.goto("/cost?role=viewer&tenant=rust-blog");
  await expect(page.locator(".cost-banner")).toHaveCount(0);
  await expect(page.getByRole("alert").filter({ hasText: "Only an operator" })).toBeVisible();
});

for (const scheme of ["light", "dark"] as const) {
  test(`a phone in ${scheme} reads it without sideways scrolling, and hydrates cleanly`, async ({ page }) => {
    const wrong: string[] = [];
    page.on("console", (m) => { if (m.type() === "error" && /hydrat|#41[89]|#42[35]/i.test(m.text())) wrong.push(m.text()); });
    page.on("pageerror", (e) => wrong.push(e.message));
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto("/cost");
    await expect(page.locator(".cost-banner")).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
    await page.screenshot({ path: `test-results/cost-${scheme}.png`, fullPage: true });
    expect(wrong).toEqual([]);
  });
}

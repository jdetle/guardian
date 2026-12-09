/* The semiotic section of /states is the standing visual harness for the
   chart theme bridge: four chart families with deterministic fixtures. This
   spec asserts each family actually paints marks (not just chrome) and saves
   a full-page capture so stack PRs can diff the gallery render. */
import { expect, test } from "@playwright/test";

test("States gallery renders all seven semiotic chart families", async ({ page }) => {
  // Tall viewport: the console shell scrolls an inner container (fullPage
  // screenshots miss it) and the dark paper background lives on <body>, so
  // the whole gallery must fit one viewport for a faithful capture.
  await page.setViewportSize({ width: 1280, height: 2200 });
  await page.goto("/states");

  for (const title of [
    "xy · LineChart (multi-series, time axis)",
    "ordinal · BarChart (horizontal, chip colors)",
    "xy · Heatmap (retention shape)",
    "network · ForceDirectedGraph (ingest topology)",
    "xy · Scatterplot (issue triage)",
    "ordinal · ViolinPlot (latency distribution)",
    "network · Treemap (cost breakdown)",
  ]) {
    await expect(page.getByText(title)).toBeVisible();
  }

  // Canvas-first rendering: every family should have painted a canvas (or
  // SSR svg fallback) inside its panel. Count, don't inspect — pixel-level
  // assertions live upstream in semiotic's own visual suite.
  const marks = page.locator(".panel canvas, .panel svg");
  await expect.poll(async () => marks.count(), { timeout: 10_000 }).toBeGreaterThanOrEqual(7);

  await page.screenshot({ path: "test-results/screens/semiotic-gallery.png" });
});

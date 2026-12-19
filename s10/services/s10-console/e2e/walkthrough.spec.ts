/* ============================================================================
   Authenticated walkthrough of every console page against the mocked s10-query
   backend. Each test asserts the page rendered live mocked data (not an error or
   empty state) and captures a full-page screenshot into the run artifacts.
   Runs under the `console` project, which loads the minted operator session.
   ============================================================================ */
import { expect, test, type Page } from "@playwright/test";

/** Wait for the shell + a screen heading, then snapshot the page. */
async function shot(page: Page, name: string) {
  await expect(page.locator(".rail-name")).toHaveText("s10 Console");
  await page.screenshot({ path: `test-results/screens/${name}.png`, fullPage: true });
}

test("Overview renders hero, stat tiles, and breakdowns", async ({ page }, testInfo) => {
  await page.goto("/?win=30d");
  await expect(page.locator("h1.page-h1")).toHaveText("Overview");

  // hero volume panel + a non-zero total
  await expect(page.locator(".panel-title", { hasText: "Signal volume" })).toBeVisible();
  await expect(page.locator(".panel-title", { hasText: "By kind" })).toBeVisible();
  await expect(page.locator(".panel-title", { hasText: "By category" })).toBeVisible();

  // stat tiles
  await expect(page.getByText("Total signals")).toBeVisible();
  await expect(page.getByText("Unique errors")).toBeVisible();

  // operator-only ingest integrity strip (driven by mocked rejection/scrub feeds)
  await expect(page.getByText("Ingest integrity")).toBeVisible();
  await expect(page.getByText("trust signals")).toBeVisible();

  // ingest health reflects the mock /health → OK
  await expect(page.getByText("db · ok")).toBeVisible();

  await shot(page, "overview");
  expect(testInfo.errors).toHaveLength(0);
});

test("Overview shows the Content panel (top pages + referrers) for a single tenant", async ({
  page,
}, testInfo) => {
  // Scoped to one tenant → the Content panel renders (it self-guards on "all").
  await page.goto("/?win=30d&tenant=rust-blog");
  await expect(page.locator("h1.page-h1")).toHaveText("Overview");

  // Exact unique-visitor count (Postgres count(distinct …), no ClickHouse).
  await expect(page.locator(".stat-label", { hasText: "Unique visitors" })).toBeVisible();
  await expect(page.locator(".stat-label", { hasText: "Page views" })).toBeVisible();

  const pages = page.locator(".panel", { hasText: "Top pages" });
  const referrers = page.locator(".panel", { hasText: "Top referrers" });
  await expect(pages.locator(".panel-title", { hasText: "Top pages" })).toBeVisible();
  await expect(referrers.locator(".panel-title", { hasText: "Top referrers" })).toBeVisible();

  // The pages table lists paths with a views and a unique-visitor column.
  await expect(pages.getByText("uniq", { exact: true })).toBeVisible();
  await expect(pages.getByText("/", { exact: false }).first()).toBeVisible();
  // Direct traffic (empty referrer) is labelled, not blank.
  await expect(referrers.getByText("(direct)")).toBeVisible();

  await shot(page, "overview-content");
  expect(testInfo.errors).toHaveLength(0);
});

test("Funnel renders step conversion for a single tenant", async ({ page }, testInfo) => {
  // Explicit steps make the funnel deterministic; the mock mirrors the real
  // CTE semantics (first-occurrence, ordered, within the window).
  await page.goto("/funnel?tenant=rust-blog&win=30d&fsteps=page_view,session_start&fwin=720");
  await expect(page.locator("h1.page-h1")).toHaveText("Conversion funnel");

  // The step editor + run control.
  await expect(page.getByRole("button", { name: /run funnel/i })).toBeVisible();

  // Conversion summary tiles + the per-step panel.
  await expect(page.locator(".stat-label", { hasText: "Entered funnel" })).toBeVisible();
  await expect(page.locator(".stat-label", { hasText: "Overall conversion" })).toBeVisible();
  await expect(page.locator(".panel-title", { hasText: "Steps" })).toBeVisible();
  // Both ordered steps are listed by name.
  await expect(page.locator(".funnel-step-name", { hasText: "page_view" })).toBeVisible();
  await expect(page.locator(".funnel-step-name", { hasText: "session_start" })).toBeVisible();

  await shot(page, "funnel");
  expect(testInfo.errors).toHaveLength(0);
});

test("Funnel prompts to pick a tenant under the cross-tenant scope", async ({ page }) => {
  // Operator default scope is "all"; the funnel is single-tenant, so it asks
  // for a tenant rather than erroring.
  await page.goto("/funnel?win=30d");
  await expect(page.locator("h1.page-h1")).toHaveText("Conversion funnel");
  await expect(page.getByText("Pick a tenant to build a funnel")).toBeVisible();
});

test("Retention renders a cohort matrix for a single tenant", async ({ page }, testInfo) => {
  // page_view cohorts against any-activity returns; the mock mirrors the real
  // bucketing (first cohort event → period buckets).
  await page.goto("/retention?tenant=rust-blog&win=30d&rcohort=page_view&rgran=week&rperiods=4");
  await expect(page.locator("h1.page-h1")).toHaveText("Cohort retention");

  await expect(page.getByRole("button", { name: /run retention/i })).toBeVisible();
  await expect(page.locator(".stat-label", { hasText: "Cohorts" })).toBeVisible();
  // The heatmap axis carries the period labels.
  await expect(page.locator(".heat-axis-x", { hasText: "wk 0" })).toBeVisible();

  await shot(page, "retention");
  expect(testInfo.errors).toHaveLength(0);
});

test("Retention prompts to pick a tenant under the cross-tenant scope", async ({ page }) => {
  await page.goto("/retention?win=30d");
  await expect(page.locator("h1.page-h1")).toHaveText("Cohort retention");
  await expect(page.getByText("Pick a tenant to build cohorts")).toBeVisible();
});

test("Analytics breakdown explorer renders rows for a single tenant", async ({ page }) => {
  await page.goto("/analytics?tenant=rust-blog&win=30d&bkind=page&bdim=context.pathname");
  await expect(page.locator("h1.page-h1").first()).toHaveText("Product analytics");
  await expect(page.getByRole("button", { name: /run breakdown/i })).toBeVisible();
  await expect(page.locator(".panel-title", { hasText: "page by context.pathname" })).toBeVisible();
});

test("Performance renders route table + latency chart for a single tenant", async ({ page }, testInfo) => {
  await page.goto("/perf?tenant=rust-blog&win=30d");
  await expect(page.locator("h1.page-h1")).toHaveText("Request performance");

  await expect(page.locator(".stat-label", { hasText: "Requests" })).toBeVisible();
  await expect(page.locator(".stat-label", { hasText: "Error rate" })).toBeVisible();
  await expect(page.locator(".panel-title", { hasText: "Latency over time" })).toBeVisible();
  await expect(page.locator(".panel-title", { hasText: "By route" })).toBeVisible();

  await shot(page, "perf");
  expect(testInfo.errors).toHaveLength(0);
});

test("Performance shows pageload vitals by page", async ({ page }, testInfo) => {
  await page.goto("/perf?tenant=rust-blog&win=30d");
  await expect(page.locator(".panel-title", { hasText: "Pageload vitals by page" })).toBeVisible();
  await expect(page.getByText("/posts/the-lump-of-labor-is-back")).toBeVisible();
  await expect(page.locator("th", { hasText: "LCP p95" })).toBeVisible();
  expect(testInfo.errors).toHaveLength(0);
});

test("Performance prompts to pick a tenant under the cross-tenant scope", async ({ page }) => {
  await page.goto("/perf?win=30d");
  await expect(page.locator("h1.page-h1")).toHaveText("Request performance");
  await expect(page.getByText("Pick a tenant to see performance")).toBeVisible();
});

test("Signal logs lists log-kind message content", async ({ page }) => {
  await page.goto("/log-signals?win=30d");
  await expect(page.locator("h1.page-h1")).toHaveText("Signal logs");
  await expect(page.getByText("kind:\"log\"", { exact: false })).toBeVisible();
  await expect(page.locator(".log-row").first()).toBeVisible();
  await shot(page, "log-signals");
});

test("Signals Explorer lists rows with facets (full envelopes)", async ({ page }) => {
  await page.goto("/signals?win=30d");
  await expect(page.locator("h1.page-h1")).toHaveText("Signals Explorer");
  // operator → full envelopes, not redacted
  await expect(page.getByText("full envelopes")).toBeVisible();
  // the rows panel is present and the name filter is enabled for operator
  await expect(page.locator(".panel-title", { hasText: "Signals" })).toBeVisible();
  await expect(page.getByPlaceholder("checkout_…")).toBeEnabled();
  await shot(page, "signals");
});

test("Bug context reconstructs the newest crash envelope", async ({ page }) => {
  await page.goto("/bug?win=30d");
  await expect(page.locator("h1.page-h1, .page-h1")).toBeVisible();
  // The landing view is the fingerprint-grouped issue list; the flagship crash
  // is identifiable by its fingerprint there.
  await expect(page.getByText("checkout-total-undefined", { exact: false }).first()).toBeVisible();
  // Drill into the crash for the full stack reconstruction — stack frames
  // (computeOrderTotal) render only in the detail view, not the list.
  await page.locator("tr", { hasText: "checkout-total-undefined" }).first().click();
  // Scoped to the stack trace: the agent brief's closed preview also names the frame.
  await expect(page.locator(".panel", { hasText: "Stack trace" }).getByText("computeOrderTotal").first()).toBeVisible();
  await expect(page.getByText("checkout-total-undefined", { exact: false }).first()).toBeVisible();
  await shot(page, "bug");
});

test("Bug issues: single-tenant view groups server-side with verdict actions", async ({ page }) => {
  // Single tenant → /v1/issues path: filter tabs + verdict actions appear.
  await page.goto("/bug?tenant=rust-blog&win=30d");
  await expect(page.getByText("checkout-total-undefined", { exact: false }).first()).toBeVisible();
  await expect(page.getByRole("button", { name: "resolved", exact: true })).toBeVisible();

  // Resolve the flagship issue → it leaves the default "open" filter.
  const row = page.locator("tr", { hasText: "checkout-total-undefined" }).first();
  await row.getByRole("button", { name: "resolve" }).click();
  await expect(page.locator("tr", { hasText: "checkout-total-undefined" })).toHaveCount(0);

  // It shows under the "resolved" filter, and can be reopened.
  await page.getByRole("button", { name: "resolved", exact: true }).click();
  const resolvedRow = page.locator("tr", { hasText: "checkout-total-undefined" }).first();
  await expect(resolvedRow).toBeVisible();
  await resolvedRow.getByRole("button", { name: "reopen" }).click();
  await page.getByRole("button", { name: "open", exact: true }).click();
  await expect(page.locator("tr", { hasText: "checkout-total-undefined" }).first()).toBeVisible();
});

test("Alerts lists rule states with firing chip and runbook links", async ({ page }, testInfo) => {
  await page.goto("/alerts?win=30d");
  await expect(page.locator("h1.page-h1")).toHaveText("Alerts");

  // Stat tiles + the firing chip from the mocked states.
  await expect(page.locator(".stat-label", { hasText: "Firing" })).toBeVisible();
  await expect(page.getByText("1 firing")).toBeVisible();

  // Both rule rows render with status chips and a runbook link.
  await expect(page.getByText("rust-blog bug spike")).toBeVisible();
  await expect(page.getByText("rust-blog signal pipeline silent")).toBeVisible();
  await expect(page.getByRole("link", { name: /runbook/ }).first()).toBeVisible();

  // Uptime panel renders the synthetic checks with availability columns.
  await expect(page.locator(".panel-title", { hasText: "Uptime" })).toBeVisible();
  await expect(page.getByText("jdetle-com")).toBeVisible();
  await expect(page.locator("td", { hasText: "%" }).first()).toBeVisible();

  await shot(page, "alerts");
  expect(testInfo.errors).toHaveLength(0);
});

test("Ask runs a whitelisted template and renders a chart", async ({ page }) => {
  await page.goto("/ask?win=30d");
  await expect(page.locator("h1.page-h1")).toHaveText("Ask");

  // click the "signals by kind" template chip → bar chart result
  await page.getByRole("button", { name: "signals by kind" }).click();
  await expect(page.getByText("auto-selected", { exact: false })).toBeVisible();
  await expect(page.getByRole("button", { name: "Pin to board" })).toBeVisible();

  // pin it, board updates
  await page.getByRole("button", { name: "Pin to board" }).click();
  await expect(page.getByText(/1 tile/)).toBeVisible();

  await shot(page, "ask");
});

test("Admin shows tenants, rejections, and scrub audit (operator)", async ({ page }) => {
  await page.goto("/admin?win=30d");
  await expect(page.locator("h1.page-h1")).toHaveText("Admin");
  await expect(page.locator(".panel-title", { hasText: "Tenants" })).toBeVisible();
  await expect(page.locator(".panel-title", { hasText: "Rejections log" })).toBeVisible();
  await expect(page.locator(".panel-title", { hasText: "PII scrub audit" })).toBeVisible();
  // at least one tenant row from the corpus
  await expect(page.locator("table.tbl tbody tr").first()).toBeVisible();
  await shot(page, "admin");
});

test("States gallery renders the reference surfaces", async ({ page }) => {
  await page.goto("/states");
  await expect(page.locator("h1.page-h1")).toHaveText("Data-surface states");
  await expect(page.getByText("High cardinality", { exact: false })).toBeVisible();
  await shot(page, "states");
});

test("Roadmap renders markdown prose", async ({ page }) => {
  await page.goto("/roadmap");
  await expect(page.locator("article.prose")).toBeVisible();
  await expect(page.locator("article.prose h1, article.prose h2").first()).toBeVisible();
  await shot(page, "roadmap");
});

test("Logs surface lists curated KQL results (operator)", async ({ page }) => {
  await page.goto("/logs?win=24h");
  await expect(page.locator("h1.page-h1")).toHaveText("Logs");
  // four curated query chips
  await expect(page.getByRole("link", { name: /Container App stdout/i })).toBeVisible();
  await expect(page.getByRole("link", { name: /Container App errors/i })).toBeVisible();
  await expect(page.getByRole("link", { name: /Activity Log errors/i })).toBeVisible();
  await expect(page.getByRole("link", { name: /App traces/i })).toBeVisible();
  // result table populated by the mock
  await expect(page.locator(".panel-title", { hasText: "Container App stdout" })).toBeVisible();
  // pii-chip on the result panel (distinct from the "scrubbed at the boundary" page lede)
  await expect(page.locator(".pii-chip", { hasText: "scrubbed" })).toBeVisible();
  await expect(page.locator("table.tbl tbody tr").first()).toBeVisible();
  await shot(page, "logs");
});

test("Logs surface is locked for the viewer role", async ({ page }) => {
  await page.goto("/logs?role=viewer&tenant=rust-blog");
  await expect(page.getByText("Logs are restricted to Operator and Tenant Admin")).toBeVisible();
});

test("Signals Ask panel returns a Sonnet-driven report (mocked)", async ({ page }) => {
  await page.goto("/signals?win=24h");
  // panel is present and labeled
  await expect(page.locator(".panel-title", { hasText: "Ask" })).toBeVisible();
  await expect(page.locator(".chip.sm", { hasText: "sonnet" })).toBeVisible();
  // submit a prompt
  await page.getByTestId("ask-input").fill("which kind dominates this window?");
  await page.getByTestId("ask-submit").click();
  // mock report renders inline — summary + chart panel + a non-empty trace
  await expect(page.getByText(/\(mock\) You asked:/)).toBeVisible();
  await expect(page.locator(".panel-title", { hasText: /Auto-selected/ })).toBeVisible();
  await expect(page.getByText(/tool trace/)).toBeVisible();
  await shot(page, "signals-ask");
});

test("Beta toggle flips ?beta=1 and labels the chip", async ({ page }) => {
  await page.goto("/signals?win=24h");
  const offChip = page.locator("a.chip", { hasText: /beta · semiotic off/i });
  await expect(offChip).toBeVisible();
  await offChip.click();
  // URL now has beta=1 and chip flipped to "on"
  await expect(page).toHaveURL(/[?&]beta=1\b/);
  await expect(page.locator("a.chip", { hasText: /beta · semiotic on/i })).toBeVisible();
});

test("LLM operations show reliability, cost coverage, and tenant-scoped trace links", async ({ page }) => {
  await page.goto("/llm?win=30d");
  const panel = page.getByRole("region", { name: "AI operations" });
  const totals = panel.getByRole("row").filter({ has: page.getByRole("rowheader", { name: "All", exact: true }) });
  await expect(totals.getByRole("cell", { name: "2/3 (66.7%)" })).toBeVisible();
  await expect(totals.getByRole("cell", { name: "4", exact: true })).toBeVisible();
  await expect(totals.getByRole("cell", { name: "1/1 (100.0%)" })).toBeVisible();
  await expect(totals.getByRole("cell", { name: "1 operation · 1 attempt" })).toBeVisible();
  await expect(totals.getByRole("cell", { name: "$0.0160", exact: true })).toBeVisible();

  await page.getByRole("link", { name: "release", exact: true }).click();
  await expect(panel.getByRole("rowheader", { name: "v2" })).toBeVisible();
  await page.getByRole("link", { name: "generations", exact: true }).click();
  await expect(panel.getByRole("rowheader", { name: "v2" })).toBeVisible();
  await panel.getByRole("link", { name: "View trace generation-retry in rust-blog" }).click();
  await expect(page).toHaveURL(/\/bug\?.*tenant=rust-blog.*trace=generation-retry/);
});

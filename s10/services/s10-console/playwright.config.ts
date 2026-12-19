import { defineConfig, devices } from "@playwright/test";

import { BASE_URL, MOCK_PORT, MOCK_URL, NEXT_ENV, NEXT_PORT, STORAGE_STATE } from "./e2e/constants";

/* ============================================================================
   Playwright config for the fully-mocked s10 console.

   Two web servers come up before any test:
     1. the mock s10-query backend (e2e/mock/server.ts) on MOCK_PORT
     2. Next dev on NEXT_PORT, with env pointed exclusively at the mock backend
   Microsoft/Entra login is bypassed entirely: the `setup` project mints a valid
   s10c_session JWT into storage state, so the auth-gated (console) routes load
   without ever calling MSAL.

   Recording is on for every test: traces, video, and screenshots are retained
   so each run is a replayable record of the console walkthrough.
   ============================================================================ */
export default defineConfig({
  testDir: "./e2e",
  fullyParallel: false,
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 1 : 0,
  workers: 1,
  reporter: [["html", { open: "never" }], ["list"]],
  outputDir: "test-results",
  timeout: 60_000,
  expect: { timeout: 10_000 },

  use: {
    baseURL: BASE_URL,
    trace: "on",
    screenshot: "on",
    video: "on",
    actionTimeout: 15_000,
    navigationTimeout: 30_000,
  },

  projects: [
    // Mints the session cookie → e2e/.auth/operator.json
    { name: "setup", testMatch: /auth\.setup\.ts/ },

    // Authenticated walkthrough of every console page.
    {
      name: "console",
      testMatch: /.*\.spec\.ts/,
      // Narrated tours record only under playwright.tour.config.ts.
      testIgnore: [/login\.spec\.ts/, /\.tour\.spec\.ts/],
      dependencies: ["setup"],
      use: { ...devices["Desktop Chrome"], storageState: STORAGE_STATE },
    },

    // Logged-out surface (login page + redirect). No stored session.
    {
      name: "logged-out",
      testMatch: /login\.spec\.ts/,
      use: { ...devices["Desktop Chrome"], storageState: { cookies: [], origins: [] } },
    },
  ],

  webServer: [
    {
      command: `bun e2e/mock/server.ts`,
      env: { MOCK_S10_PORT: String(MOCK_PORT) },
      url: `${MOCK_URL}/health`,
      reuseExistingServer: !process.env.CI,
      timeout: 30_000,
    },
    {
      command: `bun run next dev --port ${NEXT_PORT}`,
      env: NEXT_ENV,
      url: `${BASE_URL}/login`,
      reuseExistingServer: !process.env.CI,
      timeout: 120_000,
    },
  ],
});

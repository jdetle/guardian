import { defineConfig, devices } from "@playwright/test";
import base from "./playwright.config";
import { STORAGE_STATE } from "./e2e/constants";

/* Demo recordings: one 1440x900 video per capability, paced for humans. */
const size = { width: 1440, height: 900 };
export default defineConfig({
  ...base,
  outputDir: "tour-results",
  reporter: [["list"]],
  timeout: 120_000,
  retries: 0,
  use: { ...base.use, trace: "off", screenshot: "off", video: { mode: "on", size }, viewport: size },
  projects: [
    { name: "setup", testDir: "./e2e", testMatch: /auth\.setup\.ts/ },
    {
      name: "tour",
      testDir: "./e2e/tour",
      dependencies: ["setup"],
      use: { ...devices["Desktop Chrome"], viewport: size, storageState: STORAGE_STATE },
    },
  ],
});

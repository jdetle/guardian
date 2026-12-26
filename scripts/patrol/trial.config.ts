import config from "./playwright.config";
import { NEXT_ENV, NEXT_PORT, BASE_URL } from "./e2e/constants";

export default {
  ...config,
  retries: 0,
  reporter: [["json", { outputFile: "trial-results.json" }]],
  use: { ...config.use, trace: "off", screenshot: "off" },
  webServer: [
    (config.webServer as any[])[0],
    { command: `node node_modules/next/dist/bin/next start --hostname 127.0.0.1 --port ${NEXT_PORT}`,
      env: NEXT_ENV, url: BASE_URL+"/login", reuseExistingServer: false, timeout: 60000 },
  ],
};

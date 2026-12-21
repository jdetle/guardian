// Run after local-init.py and compose up. Uses only the generated local login.
import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
import { createRequire } from "node:module";

const require = createRequire(new URL("../services/s10-console/package.json", import.meta.url));
const { chromium } = require("@playwright/test");
const base = "http://127.0.0.1:13000";
const token = readFileSync(new URL("../.env.s10-local", import.meta.url), "utf8")
  .match(/^LOCAL_LOGIN_TOKEN=([0-9a-f]{64})$/m)?.[1];
assert.ok(token, "Generate the local configuration first");
const browser = await chromium.launch();
try {
  const page = await browser.newPage();
  let external = 0;
  await page.route("**/*", route => {
    if (new URL(route.request().url()).origin === base) return route.continue();
    external++;
    return route.abort();
  });
  await page.goto(base);
  await page.waitForURL(base + "/login");
  const input = page.getByLabel("Operator token");
  const submit = page.getByRole("button", {name:"Sign in",exact:true});
  await input.fill("invalid");
  await submit.click();
  await page.getByRole("alert").filter({ hasText:"Sign-in failed" }).waitFor();
  await input.fill(token);
  await submit.click();
  await page.waitForURL(base + "/");
  await page.goto(base + "/roadmap?tenant=local");
  await page.getByRole("heading",{name:"Signal coverage"}).waitFor();
  assert.equal(await page.locator("tbody").getByText("Unavailable").count(),0);
  assert.equal(external,0);
  console.log("Verified sign-in, scoped coverage and no external requests");
} finally {
  await browser.close();
}

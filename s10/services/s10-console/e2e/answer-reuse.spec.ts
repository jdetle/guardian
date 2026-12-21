import { test, expect } from "@playwright/test";

test("local reuse preview reconciles fees and clears invalid imports", async ({page}) => {
  await page.goto("/llm");
  await page.locator("summary").filter({hasText:"Answer reuse"}).click();
  const input = page.getByLabel("Aggregate audit");
  const upload = (text:string) => input.setInputFiles({name:"report.json",mimeType:"application/json",buffer:Buffer.from(text)});
  await upload(JSON.stringify({diagnostics:{},operations:{faq:{eligible:2,hits:1,misses:1,priced_micros:16000,avoided_micros:8000}}}));
  await page.getByLabel(/Lookup cost/).fill("1000");
  await expect(page.getByText("Estimated net $0.006")).toBeVisible();
  await upload("{}");
  await expect(page.getByText(/Invalid or oversized/)).toBeVisible();
  await expect(page.getByText(/Estimated net/)).toHaveCount(0);
});

/* The frame around every screen: the list of what needs you, the finder, the
   keys, the theme and the phone layout. Every test also fails when the first
   client render differs from what the server sent. */
import { expect, test as base } from "@playwright/test";

import { GROUPS, SCREENS } from "../lib/nav";
import { FLAGSHIP_TRACE_ID } from "./fixtures/corpus";

const test = base.extend<{ clean: void }>({
  clean: [async ({ page }, use) => {
    const wrong: string[] = [];
    page.on("pageerror", (e) => wrong.push(e.message));
    page.on("console", (m) => {
      if (m.type() === "error" && /hydrat|#41[89]|#42[35]/i.test(m.text())) wrong.push(m.text());
    });
    await use();
    expect(wrong).toEqual([]);
  }, { auto: true }],
});

test("the first screen opens with what needs you, and each line leads there", async ({ page }) => {
  await page.goto("/?win=30d");
  const list = page.getByRole("region", { name: "Needs you" });
  await expect(list.getByRole("link").first()).toContainText("Alert firing");
  await list.getByRole("link").first().click();
  await expect(page).toHaveURL(/\/alerts\?.*win=30d/);
});

test("every screen has one heading, and it is the name in the rail", async ({ page }) => {
  test.setTimeout(180_000);
  for (const screen of SCREENS) {
    await page.goto(`${screen.href}?win=30d`);
    await expect(page.locator("h1")).toHaveText(screen.label);
    await expect(page.locator('.nav-item[aria-current="page"]')).toContainText(screen.label);
  }
});

test("the finder goes to a screen, a site and a pasted trace", async ({ page }) => {
  await page.goto("/alerts?win=7d");
  await expect(page.locator("h1")).toHaveText("Alerts");
  await page.keyboard.press("/");
  const box = page.getByRole("combobox", { name: /Find a screen/ });
  await expect(box).toBeFocused();
  await box.fill("bugs");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/\/bug\?win=7d/);

  await page.keyboard.press("ControlOrMeta+k");
  await box.fill("jdetle");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/\/bug\?.*tenant=rust-blog/);

  await page.keyboard.press("/");
  await box.fill(FLAGSHIP_TRACE_ID);
  await expect(page.getByRole("option", { selected: true })).toContainText("Open this trace");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(new RegExp(`/bug\\?.*trace=${FLAGSHIP_TRACE_ID}`));
});

test("keys change the time range and the screen, and never while typing", async ({ page }) => {
  await page.goto("/signals?win=7d");
  await expect(page.locator("h1")).toHaveText("Signals");
  await page.getByPlaceholder("distinct_id").fill("g]a");
  await expect(page).toHaveURL(/win=7d/);
  await page.locator("h1").click();
  await page.keyboard.press("]");
  await expect(page).toHaveURL(/win=30d/);
  await page.keyboard.press("g");
  await page.keyboard.press("a");
  await expect(page).toHaveURL(/\/alerts\?.*win=30d/);
  await page.keyboard.press("?");
  await expect(page.getByRole("dialog", { name: "Keys" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

test("a chosen theme is there in the first paint after a reload", async ({ page, request }) => {
  await page.goto("/alerts");
  await page.getByRole("button", { name: "Account and view" }).click();
  await page.getByRole("menuitemradio", { name: "Light", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  const html = await (await request.get("/alerts", { headers: { cookie: (await page.context().cookies()).map((c) => `${c.name}=${c.value}`).join("; ") } })).text();
  expect(html).toContain('data-theme="light"');
});

test("on a phone, the screens open from a button and nothing runs off the side", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/?win=30d");
  await expect(page.getByRole("link", { name: "Alerts", exact: true })).toBeHidden();
  await page.getByRole("button", { name: "Screens" }).click();
  await expect(page.getByText(GROUPS[2].label)).toBeVisible();
  await page.locator(".rail").getByRole("link", { name: "Performance" }).click();
  await expect(page.locator("h1")).toHaveText("Performance");
  await expect(page.locator(".rail")).toHaveAttribute("data-open", "false");
  const wide = await page.locator("#main").evaluate((el) => el.scrollWidth - el.clientWidth);
  expect(wide).toBe(0);
});

test("a person who asks for less motion gets none", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto("/?win=30d");
  await expect(page.getByRole("region", { name: "Needs you" })).toBeVisible();
  expect(await page.evaluate(() => document.getAnimations().length)).toBe(0);
});

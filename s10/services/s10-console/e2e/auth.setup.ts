/* Mints a valid s10c_session cookie and persists it as Playwright storage state.
   This is the "mocked Microsoft login": instead of driving the Entra device-code
   flow, we forge the exact JWT the console's verifySession() accepts, signed with
   the same HMAC secret the Next server is configured with (NEXT_ENV). The MSAL
   code path is never exercised. */
import { test as setup, expect } from "@playwright/test";
import { SignJWT } from "jose";

import { BASE_URL, SESSION_COOKIE, SESSION_SECRET, STORAGE_STATE } from "./constants";

setup("mint operator session cookie", async ({ context }) => {
  const token = await new SignJWT({ name: "Playwright Operator" })
    .setProtectedHeader({ alg: "HS256" })
    .setSubject("e2e-operator-oid")
    .setIssuedAt()
    .setExpirationTime("8h")
    .sign(new TextEncoder().encode(SESSION_SECRET));

  await context.addCookies([
    {
      name: SESSION_COOKIE,
      value: token,
      url: BASE_URL,
      httpOnly: true,
      sameSite: "Lax",
      expires: Math.floor(Date.now() / 1000) + 8 * 3600,
    },
  ]);

  // Sanity: the gated home route must now render instead of redirecting to /login.
  const page = await context.newPage();
  const res = await page.goto(BASE_URL + "/");
  expect(res?.status()).toBeLessThan(400);
  await expect(page).toHaveURL(/\/(?:\?.*)?$/); // stayed on "/", not bounced to /login
  await page.close();

  await context.storageState({ path: STORAGE_STATE });
});

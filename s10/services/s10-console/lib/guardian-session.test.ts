import { afterEach, beforeEach, expect, test, spyOn } from "bun:test";

import { GET as fetchGuardianAlerts } from "@/app/api/guardian/alerts/route";
import { createGuardianSession, verifyGuardianSession } from "@/lib/guardian-session";
import { createSession, verifySession } from "@/lib/session";

const claims = { sub: "test-account", name: "S10 Tester" };
const address = "https://console.example.test/api/guardian/alerts";
const env = {
  S10_CONSOLE_SESSION_SECRET: "guardian-alerts-session-fixture",
  S10_QUERY_URL: "https://query.example.test",
  S10_ADMIN_KEY: "query-fixture",
};
const original = Object.fromEntries(Object.keys(env).map((key) => [key, process.env[key]]));

beforeEach(() => Object.assign(process.env, env));
afterEach(() => {
  for (const [key, value] of Object.entries(original)) {
    if (value === undefined) delete process.env[key];
    else process.env[key] = value;
  }
});

test("Guardian and web sessions are scoped to their own clients", async () => {
  const guardian = await createGuardianSession(claims);
  const console = await createSession(claims);
  expect(await verifyGuardianSession(guardian)).toEqual(claims);
  expect(await verifySession(console)).toEqual(claims);
  expect(await verifyGuardianSession(console)).toBeNull();
  expect(await verifySession(guardian)).toBeNull();
});

test("alerts require a Guardian session and use the server-side query credential", async () => {
  const alerts = [{ rule_id: "test-alert", status: "firing" }];
  const query = spyOn(globalThis, "fetch").mockResolvedValue(Response.json({ data: { alerts } }));
  try {
    const anonymous = await fetchGuardianAlerts(new Request(address));
    expect(anonymous.status).toBe(401);
    expect(query).not.toHaveBeenCalled();

    const token = await createGuardianSession(claims);
    const response = await fetchGuardianAlerts(new Request(address, {
      headers: { authorization: `Bearer ${token}` },
    }));
    expect(response.status).toBe(200);
    expect(response.headers.get("cache-control")).toBe("no-store");
    expect(await response.json()).toEqual({ name: claims.name, alerts });
    expect(query.mock.calls[0]?.[0]).toBe("https://query.example.test/v1/alerts");
    expect(new Headers(query.mock.calls[0]?.[1]?.headers).get("authorization")).toBe("Bearer query-fixture");
  } finally {
    query.mockRestore();
  }
});

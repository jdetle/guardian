import { expect, test } from "bun:test";
import { summarizeAlerts } from "./alert-summary";
import type { AlertState } from "./s10";

test("only a successful, current, nonempty evaluation can report clear", () => {
  const now = 1_800_000_000_000;
  const rule: Pick<AlertState, "status" | "last_eval_ms"> = { last_eval_ms: now, status: "ok" };
  expect(summarizeAlerts(null, now).kind).toBe("unavailable");
  expect(summarizeAlerts([], now).kind).toBe("awaiting");
  expect(summarizeAlerts([rule, { ...rule, last_eval_ms: now - 16 * 60_000 }], now).kind).toBe("stale");
  expect(summarizeAlerts([rule], now).kind).toBe("clear");
  expect(summarizeAlerts([{ ...rule, status: "firing" }], now)).toMatchObject({
    kind: "firing", firing: 1,
  });
});

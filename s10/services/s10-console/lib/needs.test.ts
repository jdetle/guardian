import { expect, test } from "bun:test";

import { needs } from "./needs";
import type { AlertState } from "./s10";

const NOW = 1_800_000_000_000;
const H = 3_600_000;
const alert = (over: Partial<AlertState>): AlertState => ({
  rule_id: "r", tenant_id: "a", status: "firing", since_ms: NOW - H, last_value: 1, last_eval_ms: NOW,
  last_notified_ms: null, title: "spike", severity: "warning", runbook_url: "", threshold: 1, comparison: "gt", ...over,
});
const issue = (over: object) => ({
  tenant: "a", fingerprint: "f", title: "boom", count: 2, first_seen_ms: NOW - H, last_seen_ms: NOW - H,
  status: "open" as const, regressed: false, latest_signal_id: "s", ...over,
});
const base = { alerts: [], issues: [], sites: [], fromMs: NOW - 24 * H };

test("orders alerts, bugs that came back, new bugs, then quiet sites", () => {
  const { items } = needs({
    ...base,
    alerts: [alert({})],
    issues: [issue({}), issue({ fingerprint: "g", status: "resolved", regressed: true })],
    sites: [{ tenant_id: "q", last_seen_ms: NOW - 30 * H }],
  }, NOW);
  expect(items.map((i) => i.what)).toEqual(["Alert firing", "Bug came back", "New bug", "Gone quiet"]);
});

test("leaves out what is settled, old, or switched off long ago", () => {
  const { items } = needs({
    ...base,
    alerts: [alert({ status: "ok" })],
    issues: [issue({ status: "ignored" }), issue({ first_seen_ms: NOW - 48 * H })],
    sites: [{ tenant_id: "_platform", last_seen_ms: 0 }, { tenant_id: "old", last_seen_ms: NOW - 60 * 24 * H }],
  }, NOW);
  expect(items).toEqual([]);
});

test("says when the rules themselves have stopped", () => {
  const { items } = needs({ ...base, alerts: [alert({ status: "ok", last_eval_ms: NOW - H })] }, NOW);
  expect(items.map((i) => i.what)).toEqual(["Alerts stopped"]);
});

test("names every read that failed", () => {
  expect(needs({ ...base, alerts: null, issues: null, sites: null }, NOW).unread).toEqual(["alerts", "bugs", "sites"]);
});

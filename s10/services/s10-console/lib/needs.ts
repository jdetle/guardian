/* What needs a person now, in the order to look at it. The first screen shows
   it above everything else. It is a pure function over what s10 already knows.
   A read that failed is passed as null and named in `unread`, so the page never
   says "nothing needs you" about something it could not read. */
import type { AlertState, IssueRecord } from "./s10";

export type Need = {
  id: string;
  tone: "bad" | "warn" | "info";
  what: string;
  title: string;
  tenant: string;
  sinceMs: number;
  note: string;
  to: { path: string; extra?: Record<string, string> };
};

type Issue = Pick<
  IssueRecord,
  "fingerprint" | "title" | "count" | "first_seen_ms" | "last_seen_ms" | "status" | "regressed" | "latest_signal_id"
> & { tenant: string };

type Site = { tenant_id: string; last_seen_ms: number };

const DAY = 86_400_000;
const STALE = 15 * 60_000;

export function needs(
  input: { alerts: AlertState[] | null; issues: Issue[] | null; sites: Site[] | null; fromMs: number },
  now: number,
): { items: Need[]; unread: string[] } {
  const firing: Need[] = [];
  const back: Need[] = [];
  const fresh: Need[] = [];
  const quiet: Need[] = [];

  for (const a of input.alerts ?? []) {
    if (a.status !== "firing") continue;
    firing.push({
      id: `alert:${a.rule_id}:${a.tenant_id}`,
      tone: a.severity === "critical" ? "bad" : "warn",
      what: "Alert firing",
      title: a.title || a.rule_id,
      tenant: a.tenant_id,
      sinceMs: a.since_ms,
      note: "",
      to: { path: "/alerts" },
    });
  }
  const newest = Math.max(0, ...(input.alerts ?? []).map((a) => a.last_eval_ms));
  if (input.alerts?.length && now - newest > STALE) {
    firing.push({
      id: "alerts-stale", tone: "warn", what: "Alerts stopped", title: "No rule has been checked lately",
      tenant: "all", sinceMs: newest, note: "", to: { path: "/alerts" },
    });
  }

  for (const i of input.issues ?? []) {
    const cameBack = i.regressed;
    if (!cameBack && (i.status !== "open" || i.first_seen_ms < input.fromMs)) continue;
    (cameBack ? back : fresh).push({
      id: `issue:${i.tenant}:${i.fingerprint}`,
      tone: cameBack ? "bad" : "warn",
      what: cameBack ? "Bug came back" : "New bug",
      title: i.title,
      tenant: i.tenant,
      sinceMs: cameBack ? i.last_seen_ms : i.first_seen_ms,
      note: `${i.count.toLocaleString("en-US")} ${i.count === 1 ? "time" : "times"}`,
      to: { path: "/bug", extra: { tenant: i.tenant, ...(i.latest_signal_id ? { signal: i.latest_signal_id } : {}) } },
    });
  }

  // A site that has been silent for weeks was probably switched off on purpose.
  for (const s of input.sites ?? []) {
    const silent = now - s.last_seen_ms;
    if (s.tenant_id.startsWith("_") || silent < DAY || silent > 14 * DAY) continue;
    quiet.push({
      id: `quiet:${s.tenant_id}`, tone: "info", what: "Gone quiet", title: "No signal for over a day",
      tenant: s.tenant_id, sinceMs: s.last_seen_ms, note: "", to: { path: "/roadmap", extra: { tenant: s.tenant_id } },
    });
  }

  const oldestFirst = (a: Need, b: Need) => a.sinceMs - b.sinceMs;
  const newestFirst = (a: Need, b: Need) => b.sinceMs - a.sinceMs;
  return {
    items: [
      ...firing.sort(oldestFirst),
      ...back.sort(newestFirst),
      ...fresh.sort(newestFirst),
      ...quiet.sort(newestFirst),
    ],
    unread: [
      ...(input.alerts ? [] : ["alerts"]),
      ...(input.issues ? [] : ["bugs"]),
      ...(input.sites ? [] : ["sites"]),
    ],
  };
}

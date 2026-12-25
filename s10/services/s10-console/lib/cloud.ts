/* The cloud bill, as Guardian read it. `guardian-cloud push` sends one
   `cloud.snapshot` event for each reading. Everything here is checked before it
   is shown: a number that did not arrive stays unknown and never becomes zero. */
import { money } from "./cloud-money";
import { queryEnvelopes } from "./s10";

export { money };

export type Severity = "critical" | "warning" | "info";
export type Finding = { id: string; severity: Severity; title: string; monthly: number | null; resource: string; fix: string };
export type Size = { cpu: number; gib: number; min: number; max: number | null };
export type Resource = { name: string; kind: string; account: string; monthly: number; before: number | null; size: Size | null };
export type Cloud = {
  at: number;
  paceDays: [string, string] | null;
  currency: string;
  /** False when at least one account's costs could not be read. */
  complete: boolean;
  budget: number | null;
  runRate: number | null;
  monthToDate: number | null;
  findings: Finding[];
  resources: Resource[];
};

const DAY = 86_400_000;
/** Guardian reads once a day, so a reading older than this means it stopped. */
export const STALE_MS = 2 * DAY;

const num = (v: unknown) => (typeof v === "number" && Number.isFinite(v) ? v : null);
const str = (v: unknown) => (typeof v === "string" ? v : "");
const obj = (v: unknown): Record<string, unknown> => (v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : {});
const list = (v: unknown) => (Array.isArray(v) ? v.map(obj) : []);

export function parseCloud(value: unknown): Cloud | null {
  const b = obj(value);
  const at = Date.parse(str(b.at));
  if (Number.isNaN(at)) return null;
  const days = Array.isArray(b.paceDays) ? b.paceDays.map(str) : [];
  return {
    at,
    paceDays: days.length === 2 ? [days[0], days[1]] : null,
    currency: /^[A-Z]{3}$/.test(str(b.currency)) ? str(b.currency) : "USD",
    complete: b.complete === true,
    budget: num(b.budget),
    runRate: num(b.runRate),
    monthToDate: num(b.monthToDate),
    findings: list(b.findings).flatMap((f) => {
      const severity = str(f.severity);
      if (!str(f.title) || (severity !== "critical" && severity !== "warning" && severity !== "info")) return [];
      return [{ id: str(f.id), severity, title: str(f.title), monthly: num(f.monthly), resource: str(f.resource), fix: str(f.fix) }];
    }),
    resources: list(b.resources).flatMap((r) => {
      const monthly = num(r.monthly);
      if (!str(r.name) || monthly === null) return [];
      const s = obj(r.size);
      const cpu = num(s.cpu), gib = num(s.gib), min = num(s.min);
      return [{
        name: str(r.name), kind: str(r.kind), account: str(r.account), monthly, before: num(r.before),
        size: cpu !== null && gib !== null && min !== null ? { cpu, gib, min, max: num(s.max) } : null,
      }];
    }),
  };
}

export type Bill = { state: "read"; cloud: Cloud } | { state: "none" } | { state: "unreadable" };

const KEEP_MS = 60_000;
let kept: { at: number; bill: Promise<Bill> } | null = null;

/** The newest reading. Every page asks for it, so one answer serves for a minute. */
export function readBill(now = Date.now()): Promise<Bill> {
  if (kept && now - kept.at < KEEP_MS) return kept.bill;
  const bill = queryEnvelopes({ kind: "event", name: "cloud.snapshot", fromMs: now - 14 * DAY, toMs: now + DAY, limit: 1, order: "newest" }, undefined, { timeoutMs: 2_500 })
    .then((rows): Bill => {
      if (!rows.length) return { state: "none" };
      const cloud = parseCloud(rows[0].envelope?.body);
      return cloud ? { state: "read", cloud } : { state: "unreadable" };
    })
    .catch((): Bill => ({ state: "unreadable" }));
  kept = { at: now, bill };
  // A failure is not worth keeping for the whole minute.
  void bill.then((b) => { if (b.state === "unreadable" && kept?.bill === bill) kept = null; });
  return bill;
}

export type Notice = { tone: "bad" | "warn"; title: string; detail: string };

/** What the strip above every page says, or null when the bill is fine. */
export function notice(bill: Bill, now: number): Notice | null {
  if (bill.state !== "read") return null;
  const { cloud: c } = bill;
  const worst = c.findings.filter((f) => f.severity !== "info" && !f.id.startsWith("over:"));
  const detail = worst[0] ? `${worst[0].title}${worst.length > 1 ? `, and ${worst.length - 1} more` : ""}` : "";
  if (c.budget !== null && c.runRate !== null && c.runRate > c.budget) {
    return { tone: "bad", title: `Cloud bill over budget: ${money(c.runRate, c.currency)} a month against ${money(c.budget, c.currency)}`, detail };
  }
  if (now - c.at > STALE_MS) return { tone: "warn", title: "The cloud bill has not been read for over two days", detail: "New waste would not show here" };
  if (worst.some((f) => f.severity === "critical")) return { tone: "bad", title: "Cloud money is being wasted", detail };
  return worst.length ? { tone: "warn", title: "The cloud bill needs a look", detail } : null;
}

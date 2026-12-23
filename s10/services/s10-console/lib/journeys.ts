import type { Report } from "./sites";
import type { FunnelResult } from "./s10";

export function goalRate(r?: Report | null) {
  if (!r?.sessions || r.converted == null || r.goals == null || (r.goals > 0 && r.sessionGoals !== r.goals))
    return undefined;
  return r.converted / r.sessions;
}

export function points(a?: number, b?: number) {
  if (a == null || b == null) return "—";
  const delta = Number(((a - b) * 100).toFixed(1));
  return (delta > 0 ? "+" : "") + delta.toFixed(1) + " pp";
}

export function coveragePct(r: Report) {
  if (!r.pages || r.identified == null) return "—";
  const n = r.identified / r.pages;
  if (n > 0 && n < 0.001) return "<0.1%";
  if (n < 1 && n > 0.999) return ">99.9%";
  return (n * 100).toFixed(n > 0 && n < 1 ? 1 : 0) + "%";
}

export function trackerCoverage(r: Report) {
  if (r.currentPages == null || r.currentIdentified == null || r.currentPages === r.pages) return;
  if (!r.currentPages) return "No new views";
  return coveragePct({ ...r, pages: r.currentPages, identified: r.currentIdentified }) +
    " of " + r.currentPages.toLocaleString("en-US") + " new views";
}

export function journey(r?: FunnelResult | null) {
  const steps = r?.steps ?? [];
  const entered = steps[0]?.count ?? 0;
  const completed = steps.at(-1)?.count ?? 0;
  let loss;
  for (let i = 1; i < steps.length; i++) {
    const from = steps[i - 1],
      to = steps[i];
    const count = from.count - to.count;
    if (count > (loss?.count ?? 0))
      loss = { from: from.name, to: to.name, count, rate: count / from.count };
  }
  return { entered, completed, rate: entered ? completed / entered : undefined, loss };
}

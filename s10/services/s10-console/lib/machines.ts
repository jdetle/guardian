import type { MetricsRow } from "./s10";

type Sample = Pick<MetricsRow, "key" | "count" | "sum" | "avg">;

// Independently aggregated columns can arrive in different orders, or be
// truncated at different machines. Only compare complete observations.
export function machines(cpu: Sample[], observed: Sample[], idle: Sample[], critical: Sample[]) {
  const byName = (samples: Sample[]) => new Map(samples.map(row => [row.key, row]));
  const duration = byName(observed), free = byName(idle), hot = byName(critical);
  return cpu.map(({ key, count, avg }) => {
    const time = duration.get(key), low = free.get(key), high = hot.get(key);
    const complete = time && low && high && time.count === count && low.count === count &&
      high.count === count && time.sum > 0 && low.sum >= 0 && high.sum >= 0 &&
      low.sum + high.sum <= time.sum + 0.01;
    const pressure = complete ? {
      idle: low.sum / time.sum, critical: high.sum / time.sum, seconds: time.sum,
    } : null;
    return { name: key, cpu: avg, pressure };
  }).sort((a, b) => (b.pressure?.critical ?? -1) - (a.pressure?.critical ?? -1) ||
      (b.pressure?.idle ?? 0) - (a.pressure?.idle ?? 0) || a.name.localeCompare(b.name));
}

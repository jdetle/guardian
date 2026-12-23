import { fetchMetricsAggregate, type Scope } from "./s10";

const fields = ["evaluations", "local_hits", "redis_hits", "redis_misses", "redis_errors", "db_evaluations", "db_lookups", "fresh_lookups"] as const;
type Field = typeof fields[number];
type Totals = Record<Field, number>;

// Every summary carries every counter, including zeros. Earlier flag events
// have no measurements and are excluded by the metrics endpoint.
export async function flagMetrics(
  range: { fromMs: number; toMs: number },
  scope: Scope,
  fetchRows = fetchMetricsAggregate,
) {
  if (!scope.tenant || scope.tenant === "all") return null;
  const read = (field: Field) => fetchRows({
    ...range, name: "flag.evaluated", kind: "event", value: "measurements." + field,
    groupBy: "bucket:day", limit: 100,
  }, scope);
  const rows = await read("evaluations");
  if (!rows.length) return null;
  const summaries = rows.reduce((n, r) => n + r.count, 0);
  const totals = {} as Totals;
  const add = (field: Field, data: typeof rows) => {
    if (data.length !== rows.length || data.some((r, i) =>
      r.key !== rows[i].key || r.count !== rows[i].count || !Number.isSafeInteger(r.sum) || r.sum < 0
    )) throw new Error("Incomplete flag measurements");
    totals[field] = data.reduce((n, r) => n + r.sum, 0);
  };
  add("evaluations", rows);
  // Bound concurrency on the shared query service.
  for (let i = 1; i < fields.length; i += 3) {
    await Promise.all(fields.slice(i, i + 3).map(async field => add(field, await read(field))));
  }
  const probes = totals.redis_hits + totals.redis_misses;
  if (totals.evaluations === 0 || totals.db_evaluations > totals.evaluations ||
      totals.db_lookups > totals.db_evaluations || totals.fresh_lookups > totals.db_lookups) {
    throw new Error("Invalid flag measurements");
  }
  return {
    ...totals, summaries, probes,
    hitRate: probes ? totals.redis_hits / probes : null,
    dbShare: totals.db_evaluations / totals.evaluations,
  };
}

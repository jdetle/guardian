import { expect, test } from "bun:test";
import { flagMetrics } from "./flagMetrics";
import { type fetchMetricsAggregate, type Scope } from "./s10";

const scope: Scope = { role: "operator", tenant: "talent-manager" };
const range = { fromMs: 10, toMs: 100 };
const sample: Record<string, number[]> = {
  evaluations: [100, 500], local_hits: [75, 350], redis_hits: [1, 9],
  redis_misses: [1, 89], redis_errors: [3, 0], db_evaluations: [23, 140],
  db_lookups: [5, 100], fresh_lookups: [1, 11],
};
function mock(rows: Record<string, number[]>): typeof fetchMetricsAggregate {
  return async (opts, actual) => {
    expect(actual).toEqual(scope);
    expect(opts).toMatchObject({ ...range, name: "flag.evaluated", kind: "event", groupBy: "bucket:day" });
    return (rows[opts.value!.split(".")[1]] ?? []).map((sum, i) => ({
      key: String(i), count: 3, sum, error_count: 0, avg: 0, p50: 0, p95: 0, p99: 0,
    }));
  };
}
test("sums Redis probes across days and separates evaluation demand from actual loads", async () => {
  const m = await flagMetrics(range, scope, mock(sample));
  expect(m).toMatchObject({ hitRate: 0.1, probes: 100, summaries: 6, db_evaluations: 163, db_lookups: 105, dbShare: 163/600 });
});
test("no Redis probes is distinct from a measured zero hit rate", async () => {
  const noHits = { ...sample, redis_hits: [0, 0] };
  expect((await flagMetrics(range, scope, mock(noHits)))?.hitRate).toBe(0);
  expect((await flagMetrics(range, scope, mock({ ...noHits, redis_misses: [0, 0] })))?.hitRate).toBeNull();
});
test("ignores legacy events, never requests an unpinned tenant and refuses incomplete data", async () => {
  expect(await flagMetrics(range, scope, mock({}))).toBeNull();
  expect(await flagMetrics(range, { ...scope, tenant: "all" }, async () => { throw new Error("unscoped"); })).toBeNull();
  await expect(flagMetrics(range, scope, mock({ ...sample, db_lookups: [0] }))).rejects.toThrow("Incomplete");
});

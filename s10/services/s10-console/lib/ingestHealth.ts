import type { EnvelopeRow } from "@/lib/s10";

export type SourceIngestRow = {
  source: string;
  status: string;
  total: number;
};

/** Roll up `source.ingest_events_total` metric envelopes by source + status. */
export function rollupSourceIngest(rows: EnvelopeRow[]): SourceIngestRow[] {
  const totals = new Map<string, number>();
  for (const row of rows) {
    const env = (row.envelope ?? {}) as Record<string, unknown>;
    const attrs = (env.attributes ?? {}) as Record<string, unknown>;
    const source = str(attrs.source) ?? str(env.source) ?? "unknown";
    const status = str(attrs.status) ?? "ok";
    const measurements = (env.measurements ?? row.measurements ?? {}) as Record<string, unknown>;
    const delta =
      typeof measurements.value === "number"
        ? measurements.value
        : typeof measurements.count === "number"
          ? measurements.count
          : 1;
    const key = `${source}\0${status}`;
    totals.set(key, (totals.get(key) ?? 0) + delta);
  }
  return [...totals.entries()]
    .map(([key, total]) => {
      const [source, status] = key.split("\0");
      return { source, status, total };
    })
    .sort((a, b) => b.total - a.total);
}

function str(v: unknown): string | undefined {
  return typeof v === "string" && v ? v : undefined;
}

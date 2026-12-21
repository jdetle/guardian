export const DAY = 86_400_000;
export type Window = { tenant: string; from_ms: number; to_ms: number };
export type Sample = { meta: Window & { truncated: boolean }; data: {
  dimension: string; rows: { key: string; count: number }[];
} };

export function coverage(sample: Sample, expected: Window) {
  const { meta, data } = sample;
  if (meta.tenant !== expected.tenant || meta.from_ms !== expected.from_ms ||
      meta.to_ms !== expected.to_ms || meta.truncated !== false ||
      data.dimension !== "kind" || !Array.isArray(data.rows)) throw Error("Incomplete coverage");
  const seen = new Set<string>();
  for (const row of data.rows) {
    if (typeof row.key !== "string" || seen.has(row.key) ||
        !Number.isSafeInteger(row.count) || row.count < 0) throw Error("Invalid coverage");
    seen.add(row.key);
  }
  return new Map(data.rows.map(({ key, count }) => [key, count]));
}

export function status(today?: number, previous?: number) {
  if (today === undefined) return "Unavailable";
  if (today >= 10) return "Receiving";
  if (previous !== undefined && previous >= 10) return "Check delivery or volume";
  return "Insufficient evidence";
}

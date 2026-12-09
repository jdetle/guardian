export function fmtTime(ms: number): string {
  if (!ms) return "—";
  return new Date(ms).toISOString().replace("T", " ").replace(/\.\d+Z$/, "Z");
}

export const WINDOWS = [
  { label: "1h", hours: 1 },
  { label: "24h", hours: 24 },
  { label: "7d", hours: 168 },
  { label: "30d", hours: 720 },
];

/** The ten SignalKind values s10 records. */
export const SIGNAL_KINDS = [
  "event",
  "page",
  "identify",
  "alias",
  "group",
  "log",
  "metric",
  "span",
  "bug",
  "raw",
];

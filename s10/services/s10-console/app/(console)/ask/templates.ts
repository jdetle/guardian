/* ============================================================================
   Ask — shared template vocabulary + result types. This is a PLAIN module (no
   "use server"): the constant `ASK_TEMPLATES` is consumed by the client
   component (AskConsole) to render the filter chips, while actions.ts ("use
   server") imports the same list to validate a submitted template id. A
   "use server" module may only export async functions, so the whitelist and its
   types must live here, outside the server-action boundary.
   ============================================================================ */

export const ASK_TEMPLATES = [
  {id:"pages",label:"page records over time",chart:"area"},
  {id:"reads",label:"post reads · last 7 days",chart:"area"},
  {id:"site_changes",label:"largest changes in page records",chart:"bar"},
  { id: "volume", label: "signals over time", chart: "area" },
  { id: "bugs_over_time", label: "bug rate over time", chart: "line" },
  { id: "by_kind", label: "signals by kind", chart: "bar" },
  { id: "by_category", label: "signals by category", chart: "bar" },
  { id: "by_tenant", label: "signals by tenant", chart: "bar" },
  { id: "top_names", label: "top signal names", chart: "bar" },
  { id: "total", label: "total signals", chart: "stat" },
  { id: "by_trace", label: "signals for trace (URL ?trace=)", chart: "bar", needsTrace: true },
] as const;

export type AskTemplateId = (typeof ASK_TEMPLATES)[number]["id"];
export type AskChart = "area" | "line" | "bar" | "stat";

export type AskResult =
  | { chart: "area" | "line"; points: { t: number; count: number }[]; bucket: "hour" | "day"; label: string }
  | { chart: "bar"; bars: { key: string; count: number; c?: string }[] }
  | { chart: "stat"; value: number; unit?: string };

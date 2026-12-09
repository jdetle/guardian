/* ============================================================================
   s10 Console — enum metadata + formatting helpers.
   Ported from the design bundle's data.js (enum → color token + icon key) and
   charts.jsx (number/time formatters). Pure, client-safe (no server imports).
   The fabricated fixtures from data.js are deliberately NOT ported — every
   screen is driven by live s10-query data.
   ============================================================================ */

export type EnumMeta = { label: string; c: string; icon?: string };

export const KIND: Record<string, EnumMeta> = {
  event: { label: "event", c: "var(--c-olive)", icon: "event" },
  page: { label: "page", c: "var(--c-slate)", icon: "page" },
  identify: { label: "identify", c: "var(--c-teal)", icon: "identify" },
  alias: { label: "alias", c: "var(--c-cyan)", icon: "alias" },
  group: { label: "group", c: "var(--c-fern)", icon: "group" },
  log: { label: "log", c: "var(--c-neutral)", icon: "log" },
  metric: { label: "metric", c: "var(--c-mustard)", icon: "metric" },
  span: { label: "span", c: "var(--c-iris)", icon: "span" },
  bug: { label: "bug", c: "var(--c-clay)", icon: "bug" },
  raw: { label: "raw", c: "var(--c-plum)", icon: "raw" },
};

export const CATEGORY: Record<string, EnumMeta> = {
  performance: { label: "performance", c: "var(--c-teal)", icon: "perf" },
  navigation: { label: "navigation", c: "var(--c-slate)", icon: "nav" },
  lifecycle: { label: "lifecycle", c: "var(--c-sage)", icon: "life" },
  error: { label: "error", c: "var(--c-clay)", icon: "err" },
  product: { label: "product", c: "var(--c-mustard)", icon: "product" },
  auth: { label: "auth", c: "var(--c-iris)", icon: "auth" },
  system: { label: "system", c: "var(--c-bark)", icon: "system" },
};

export const SOURCE: Record<string, EnumMeta> = {
  own: { label: "own", c: "var(--c-terracotta)", icon: "own" },
  posthog: { label: "posthog", c: "var(--c-mustard)", icon: "dot" },
  ga4: { label: "ga4", c: "var(--c-olive)", icon: "dot" },
  stripe: { label: "stripe", c: "var(--c-iris)", icon: "dot" },
  segment: { label: "segment", c: "var(--c-fern)", icon: "dot" },
  github: { label: "github", c: "var(--c-neutral)", icon: "dot" },
  plausible: { label: "plausible", c: "var(--c-slate)", icon: "dot" },
  lighthouse: { label: "lighthouse", c: "var(--c-cyan)", icon: "dot" },
  axe: { label: "axe", c: "var(--c-clay)", icon: "dot" },
  meta: { label: "meta", c: "var(--c-teal)", icon: "dot" },
  mixpanel: { label: "mixpanel", c: "var(--c-plum)", icon: "dot" },
};

/** Sources that are consent/PII-gated (third-party identity-bearing). */
export const GATED_SOURCES = ["ga4", "meta", "posthog", "mixpanel", "segment"];

export const RECEIVED_VIA: Record<string, EnumMeta> = {
  sdk: { label: "sdk", c: "var(--c-terracotta)" },
  webhook: { label: "webhook", c: "var(--c-iris)" },
  blob_export: { label: "blob_export", c: "var(--c-teal)" },
  pull: { label: "pull", c: "var(--c-mustard)" },
  tee_client: { label: "tee_client", c: "var(--c-slate)" },
  tee_server: { label: "tee_server", c: "var(--c-fern)" },
};

export const SEVERITY: Record<string, EnumMeta> = {
  fatal: { label: "fatal", c: "var(--sev-fatal)" },
  error: { label: "error", c: "var(--sev-error)" },
  warning: { label: "warning", c: "var(--sev-warning)" },
  info: { label: "info", c: "var(--sev-info)" },
  debug: { label: "debug", c: "var(--sev-debug)" },
};

export type RoleKey = "operator" | "tenant_admin" | "viewer" | "query_key";

export const ROLES: Record<RoleKey, { label: string; cap: string }> = {
  operator: { label: "Operator", cap: "full · cross-tenant" },
  tenant_admin: { label: "Tenant Admin", cap: "tenant · full envelopes" },
  viewer: { label: "Viewer", cap: "tenant · redacted" },
  query_key: { label: "Query Key", cap: "programmatic · scoped" },
};

/** Time windows the topbar offers. Maps each to a span in hours. */
export const WINDOWS: { key: string; label: string; hours: number }[] = [
  { key: "15m", label: "15 min", hours: 0.25 },
  { key: "1h", label: "1 hour", hours: 1 },
  { key: "24h", label: "24 hours", hours: 24 },
  { key: "7d", label: "7 days", hours: 168 },
  { key: "30d", label: "30 days", hours: 720 },
];

export const WINDOW_KEYS = WINDOWS.map((w) => w.key);

export function windowHours(key: string): number {
  return (WINDOWS.find((w) => w.key === key) || WINDOWS[2]).hours;
}

export function windowLabel(key: string): string {
  return (WINDOWS.find((w) => w.key === key) || WINDOWS[2]).label;
}

/** Map a window key to a {fromMs,toMs} range relative to now. */
export function windowRange(key: string, now = Date.now()): { fromMs: number; toMs: number } {
  return { fromMs: now - windowHours(key) * 3_600_000, toMs: now };
}

/** Aggregate bucket granularity for a window — daily past two days, else hourly. */
export function windowBucket(key: string): "hour" | "day" {
  return windowHours(key) > 48 ? "day" : "hour";
}

/**
 * The console's own tenant — its self-telemetry. It is filtered out of every
 * cross-tenant data view by default ("too meta to watch the watcher"); turn it
 * back on with `?self=1` or by selecting the s10-console tenant explicitly.
 */
export const SELF_TENANT = "s10-console";

export type ScreenScope = {
  role: RoleKey;
  tenant: string;
  win: string;
  fromMs: number;
  toMs: number;
  bucket: "hour" | "day";
  /** When true, include the console's own self-telemetry in cross-tenant views. */
  includeSelf: boolean;
};

type RawParams = Record<string, string | string[] | undefined>;

function one(v: string | string[] | undefined): string | undefined {
  return Array.isArray(v) ? v[0] : v;
}

/** Parse the URL search params shared by every screen into a typed scope. */
export function resolveScope(sp: RawParams): ScreenScope {
  const role = (one(sp.role) as RoleKey) || "operator";
  const validRole: RoleKey = ROLES[role] ? role : "operator";
  const tenant = one(sp.tenant) || "all";
  const win = WINDOW_KEYS.includes(one(sp.win) || "") ? (one(sp.win) as string) : "24h";
  const { fromMs, toMs } = windowRange(win);
  const includeSelf = one(sp.self) === "1";
  return { role: validRole, tenant, win, fromMs, toMs, bucket: windowBucket(win), includeSelf };
}

/**
 * Friendly tenant display names. rust-blog surfaces as jdetle.com (per the
 * memory note that jdetle.com maps to the rust-blog tenant). Any tenant not
 * listed here falls back to its id.
 */
export const TENANT_NAMES: Record<string, string> = {
  "rust-blog": "jdetle.com",
};

export function tenantName(id: string): string {
  if (id === "all") return "All tenants";
  return TENANT_NAMES[id] || id;
}

/* ── number / time formatters (ported from charts.jsx) ───────────────────── */

export const nf = (n: number | string): string =>
  typeof n === "number" ? n.toLocaleString() : n;

export const nfShort = (n: number | string): string => {
  if (typeof n !== "number") return n;
  if (n >= 1e6) return (n / 1e6).toFixed(n >= 1e7 ? 0 : 1) + "M";
  if (n >= 1e3) return (n / 1e3).toFixed(n >= 1e4 ? 0 : 1) + "k";
  return String(n);
};

export const fmtHour = (t: number): string =>
  new Date(t).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false });

export const fmtDay = (t: number): string =>
  new Date(t).toLocaleDateString([], { weekday: "short" });

/** Relative "Ns ago / Nm ago / Nh ago / Nd ago" from an epoch-ms timestamp. */
export function relTime(ms: number, now = Date.now()): string {
  const s = Math.max(0, Math.round((now - ms) / 1000));
  if (s < 60) return `${s}s ago`;
  const m = Math.round(s / 60);
  if (m < 60) return `${m}m ago`;
  const h = Math.round(m / 60);
  if (h < 24) return `${h}h ago`;
  const d = Math.round(h / 24);
  return `${d}d ago`;
}

/** Absolute local time HH:MM:SS. */
export function absTime(ms: number): string {
  return new Date(ms).toLocaleTimeString([], { hour12: false });
}

export type GroupCount = { key: string; count: number };

/** Count rows by a field, returning sorted [{key,count}]. */
export function countBy<T extends Record<string, unknown>>(
  rows: T[],
  key: keyof T,
): GroupCount[] {
  const m: Record<string, number> = {};
  for (const r of rows) {
    const k = String(r[key]);
    m[k] = (m[k] || 0) + 1;
  }
  return Object.entries(m)
    .map(([k, v]) => ({ key: k, count: v }))
    .sort((a, b) => b.count - a.count);
}

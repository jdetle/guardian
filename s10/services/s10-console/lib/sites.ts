import {
  aggregateEnvelopes,
  breakdown,
  fetchIssues,
  fetchSiteReport,
  queryEnvelopes,
  type GroupCount,
} from "./s10";
import type { ScreenScope } from "./enums";

export type Row = GroupCount & { goals?: number };
export type Report = {
  pages: number;
  ids?: number;
  identified?: number;
  navigation: number;
  legacyPages?: number;
  labels?: Row[];
  vitals?: number;
  issues?: number;
  affected?: number;
  goals?: number;
  last?: number;
  sessions?: number;
  converted?: number;
  sessionGoals?: number;
  identifiedGoals?: number;
  verifyStarts?: number;
  continued?: number;
  paths?: Row[];
  refs?: Row[];
  segments?: Row[];
  sources?: Row[];
  trend?: Row[];
  landing?: Row[];
  acquisition?: Row[];
  legacy?: boolean;
  incomplete?: boolean;
};
export const defaults = new Map([
  ["rust-blog", "post_read"],
  ["automate-ethically", "guide.voice_ready"],
]);
export const isAction = (s: string) =>
  !!s &&
  !/^(?:\$|posthog\.|synthetic\.|uptime\.|alert\.|flag\.|catalogue\.|app\.|server\.|service\.|claude\.|ai\.usage|web_vitals|navigation\.viewed|page[._]?leave)/i.test(
    s,
  );

export function pathOf(value: string) {
  if (!/^(https?:\/\/|\/(?!\/))/i.test(value)) return "(unknown)";
  try {
    return new URL(value, "https://local.invalid").pathname;
  } catch {
    return "(unknown)";
  }
}
export function domainOf(value: string) {
  if (value === "$direct") return "Direct";
  if (!value) return "Unknown";
  if (value.startsWith("/")) return "Internal";
  try {
    return new URL(/^https?:\/\//i.test(value) ? value : "https://" + value).hostname || "Unknown";
  } catch {
    return "Unknown";
  }
}
export function segment(path: string) {
  if (/^\/verify(\/|$)/i.test(path)) return "Verification";
  if (/sitemap|^\/robots\.txt$/i.test(path)) return "Crawlers";
  return path === "(unknown)" ? "Unknown" : "Content";
}
export function group(rows: Row[], key: (v: string) => string) {
  const totals = new Map<string, number>();
  for (const r of rows) {
    const k = key(r.key);
    totals.set(k, (totals.get(k) ?? 0) + r.count);
  }
  return [...totals].map(([key, count]) => ({ key, count })).sort((a, b) => b.count - a.count);
}
export function compare(now: Row[], before: Row[], partial = false) {
  const a = new Map(now.map((r) => [r.key, r])),
    b = new Map(before.map((r) => [r.key, r]));
  return [...new Set([...a.keys(), ...b.keys()])]
    .map((key) => {
      const count = a.get(key)?.count ?? (partial ? undefined : 0),
        prior = b.get(key)?.count ?? (partial ? undefined : 0);
      return {
        key,
        count,
        prior,
        goals: a.get(key)?.goals,
        delta: count == null || prior == null ? undefined : count - prior,
      };
    })
    .sort((x, y) => Math.abs(y.delta ?? 0) - Math.abs(x.delta ?? 0) || (y.count ?? 0) - (x.count ?? 0));
}
export function change(n?: number, p?: number) {
  if (n == null || p == null) return "—";
  if (!p) return n ? "New" : "Flat";
  if (n === p) return "Flat";
  return (n > p ? "+" : "−") + Math.abs((100 * (n - p)) / p).toFixed(1) + "%";
}
export const countOf = (rows: Row[] | undefined, key: string) => rows?.find((r) => r.key === key)?.count ?? 0;
export const prior = (s: ScreenScope) => ({ ...s, fromMs: s.fromMs - (s.toMs - s.fromMs), toMs: s.fromMs });

// Compatibility with older remote Query deployments. Never union two marginal
// breakdowns: they can describe the very same page records.
async function legacy(s: ScreenScope, goal: string, detail: boolean): Promise<Report> {
  const { fromMs, toMs } = s,
    range = { fromMs, toMs };
  const agg = (kind: string, name?: string) =>
    aggregateEnvelopes({ ...range, kind, name }, "kind", s).then((r) => countOf(r, kind));
  const [pages, events, bugs] = await Promise.all([
    agg("page"),
    aggregateEnvelopes({ ...range, kind: "event", limit: 1000 }, "name", s).catch(() => undefined),
    fetchIssues({ ...range, limit: 500 }, s).catch(() => undefined),
  ]);
  const navigation = pages ? 0 : countOf(events, "navigation.viewed");
  if (!pages && !events) throw Error("Page coverage unavailable");
  const issues = bugs?.filter((b) => !/canary|startup probe|synthetic/i.test(b.title));
  const r: Report = {
    pages: pages || navigation,
    navigation,
    legacy: true,
    goals:
      goal && events ? (events.length >= 1000 ? await agg("event", goal) : countOf(events, goal)) : undefined,
    vitals: events ? countOf(events, "web_vitals") : undefined,
    issues: issues?.reduce((sum, b) => sum + b.count, 0),
    affected: issues?.length === 1 ? issues[0].affected_users : issues?.length === 0 ? 0 : undefined,
  };
  if (!r.pages) return r;
  const dim = (dim: Parameters<typeof breakdown>[0]["dim"], measure: "events" | "uniques" = "events") =>
    breakdown({ ...range, kind: "page", dim, limit: 100, measure }, s).catch(() => undefined);
  const [ids, last, urls, paths, refs, sources, series] = await Promise.all([
    pages ? dim("kind", "uniques") : undefined,
    queryEnvelopes(
      {
        ...range,
        kind: pages ? "page" : "event",
        name: pages ? undefined : "navigation.viewed",
        limit: 1,
        order: "newest",
      },
      s,
    ).catch(() => undefined),
    pages ? dim("context.current_url") : undefined,
    pages ? dim("context.pathname") : undefined,
    detail && pages ? dim("context.referrer") : undefined,
    detail && pages ? dim("source") : undefined,
    detail
      ? aggregateEnvelopes(
          {
            ...range,
            kind: pages ? "page" : "event",
            name: pages ? undefined : "navigation.viewed",
            limit: 100,
          },
          s.bucket,
          s,
        ).catch(() => undefined)
      : undefined,
  ]);
  r.ids = ids?.[0]?.count;
  r.last = last?.[0]?.ingested_at_ms;
  const coverage = (rows: Row[]) =>
    rows.reduce((n, x) => n + (pathOf(x.key) === "(unknown)" ? 0 : x.count), 0);
  const best = [paths, urls].filter((x): x is Row[] => !!x).sort((a, b) => coverage(b) - coverage(a))[0];
  if (best) {
    if (best.length >= 100) r.incomplete = true;
    r.paths = group(best, pathOf);
    const missing = pages - r.paths.reduce((sum, x) => sum + x.count, 0);
    if (missing > 0) {
      r.incomplete = true;
      r.paths.push({ key: "(unknown)", count: missing });
      r.paths = group(r.paths, (x) => x);
    }
    r.segments = group(r.paths, segment);
  }
  if (refs) {
    r.refs = group(refs, domainOf);
    if (refs.length === 100) r.incomplete = true;
  }
  r.sources = sources;
  if (series) {
    const step = s.bucket === "day" ? 86400000 : 3600000;
    r.trend = series.map((row) => ({
      key: String(Math.floor(Date.parse(row.key) / step) - Math.floor(fromMs / step)),
      count: row.count,
    }));
  }
  return r;
}

// Historical screen groups from the original AgentDDS page relay. Keep these
// labels aligned with site.sql for drill-downs and older Query deployments.
const screenPaths = new Map([
  ["home", "/"], ["pricing", "/pricing"], ["privacy", "/privacy"],
  ["auth", "/auth/*"], ["recruiting", "/account/recruiting"],
]);

export function historicalPath(tenant: string, envelope?: Record<string, unknown>) {
  const resource = envelope?.resource as { service_name?: string } | undefined;
  if (tenant !== "agentdds" || envelope?.name !== "navigation.viewed" ||
      resource?.service_name !== "agentdds-web") return undefined;
  return screenPaths.get(navigationLabel(envelope.attributes)) ?? "/(other)";
}

export async function report(s: ScreenScope, goal: string, detail: boolean) {
  if (s.tenant === "all") throw Error("Pick one site");
  const data = await fetchSiteReport(s, s.fromMs, s.toMs, goal);
  const result = data ?? (await legacy(s, goal, detail));
  // Some clients supply a named screen instead of a URL. Restrict this
  // breakdown to navigation events. Never infer labels from unrelated events.
  if (
    (detail || s.tenant === "agentdds") &&
    result.navigation &&
    result.navigation <= 500 &&
    (s.role === "operator" || s.role === "tenant_admin")
  ) {
    const rows = await queryEnvelopes(
      {
        kind: "event",
        name: "navigation.viewed",
        fromMs: s.fromMs,
        toMs: s.toMs,
        limit: 500,
      },
      s,
    ).catch(() => undefined);
    if (rows?.length === result.navigation) {
      const paths = rows.map((r) => historicalPath(s.tenant, r.envelope));
      if (paths.every((path) => path !== undefined)) {
        result.legacyPages = result.navigation;
        result.navigation = 0;
        result.paths = group(paths.map((key) => ({ key, count: 1 })), (key) => key);
        result.segments = group(result.paths, segment);
        return result;
      }
      const labels = rows.map((r) => ({
        key: navigationLabel(r.envelope?.attributes),
        count: 1,
      }));
      if (labels.some((x) => x.key !== "(unknown)")) result.labels = group(labels, (key) => key);
    }
  }
  return result;
}

export function navigationLabel(attrs: unknown) {
  const page = (attrs as { page?: unknown } | null)?.page;
  return typeof page === "string" && /^[a-z0-9_. -]{1,64}$/i.test(page) ? page : "(unknown)";
}

import {FlagMetrics} from "@/app/components/FlagMetrics";
import { DataTable, EmptyState } from "@/app/components/charts";
import { LatencyChart } from "@/app/components/LatencyChart";
import { StatTile } from "@/app/components/screen-bits";
import { nf, nfShort, resolveScope, tenantName, windowLabel } from "@/lib/enums";
import { fetchMetricsAggregate, type MetricsRow, type Scope } from "@/lib/s10";

export const dynamic = "force-dynamic";

type SearchParams = Promise<Record<string, string | string[] | undefined>>;

function pctStr(n: number): string {
  return `${(n * 100).toFixed(n > 0 && n < 0.001 ? 3 : 1)}%`;
}

function ms(n: number): string {
  return `${nf(Math.round(n))}ms`;
}

export default async function PerfPage({ searchParams }: { searchParams: SearchParams }) {
  const raw = await searchParams;
  const sp = await resolveScope(raw);
  const scope: Scope = { role: sp.role, tenant: sp.tenant, includeSelf: sp.includeSelf };
  const winLabel = windowLabel(sp.win);
  const range = { fromMs: sp.fromMs, toMs: sp.toMs };

  // Like funnel/retention, the metrics store runs within one tenant.
  const singleTenant = sp.tenant && sp.tenant !== "all";
  const bucket = sp.bucket === "day" ? "day" : "hour";

  const vital = (measurement: string) =>
    fetchMetricsAggregate(
      {
        name: "web_vitals",
        kind: "event",
        value: `measurements.${measurement}`,
        groupBy: "context.pathname",
        ...range,
        limit: 40,
      },
      scope,
    ).catch(() => null);

  const [routes, buckets, lcp, inp, cls, ttfb, fcp] = singleTenant
    ? await Promise.all([
        fetchMetricsAggregate(
          { name: "http.server.request", groupBy: "attributes.http.route", ...range, limit: 50 },
          scope,
        ).catch(() => null),
        fetchMetricsAggregate(
          { name: "http.server.request", groupBy: `bucket:${bucket}`, ...range, limit: 400 },
          scope,
        ).catch(() => null),
        vital("lcp_ms"),
        vital("inp_ms"),
        vital("cls"),
        vital("ttfb_ms"),
        vital("fcp_ms"),
      ])
    : [null, null, null, null, null, null, null];

  const totalReqs = (buckets ?? []).reduce((acc, r) => acc + r.count, 0);
  const totalErrs = (buckets ?? []).reduce((acc, r) => acc + r.error_count, 0);
  const errRate = totalReqs > 0 ? totalErrs / totalReqs : 0;
  const slowest = (routes ?? []).reduce<MetricsRow | null>(
    (acc, r) => (acc == null || r.p95 > acc.p95 ? r : acc),
    null,
  );

  const routeRows: (string | number)[][] = (routes ?? []).map((r) => [
    r.key || "(none)",
    nf(r.count),
    pctStr(r.count > 0 ? r.error_count / r.count : 0),
    ms(r.p50),
    ms(r.p95),
    ms(r.p99),
  ]);

  // Pageload vitals pivot: one row per pathname, one MetricsRow per vital.
  type VitalKey = "lcp" | "inp" | "cls" | "fcp" | "ttfb";
  const vitalsByPath = new Map<string, { samples: number } & Partial<Record<VitalKey, MetricsRow>>>();
  const vitalSets: [VitalKey, MetricsRow[] | null][] = [
    ["lcp", lcp],
    ["inp", inp],
    ["cls", cls],
    ["fcp", fcp],
    ["ttfb", ttfb],
  ];
  for (const [key, rows] of vitalSets) {
    for (const r of rows ?? []) {
      const entry = vitalsByPath.get(r.key) ?? { samples: 0 };
      entry[key] = r;
      entry.samples = Math.max(entry.samples, r.count);
      vitalsByPath.set(r.key, entry);
    }
  }

  // Not every vital fires on every pageview — INP needs an interaction, and a
  // metric is missing whenever the tab was killed before it finalized. Show
  // the p50 with a coverage suffix (samples = the busiest vital ≈ total loads)
  // so a sparse cell reads as "real but rare", not a mystery. The suffix only
  // appears when coverage rounds below 100%, so full-coverage vitals stay clean.
  // A missing vital is "—"; CLS 0.000 is a legitimate perfect score, not missing.
  const cell = (r: MetricsRow | undefined, samples: number, fmt: (n: number) => string): string => {
    if (!r) return "—";
    const pct = samples > 0 ? Math.round((r.count / samples) * 100) : 0;
    return pct < 100 ? `${fmt(r.p50)} · ${pct}%` : fmt(r.p50);
  };
  const cls3 = (n: number) => n.toFixed(3);
  const vitalRows: (string | number)[][] = [...vitalsByPath.entries()]
    .sort((a, b) => b[1].samples - a[1].samples)
    .map(([path, v]) => [
      path || "Missing page path",
      nf(v.samples),
      cell(v.lcp, v.samples, ms),
      v.lcp ? ms(v.lcp.p95) : "—",
      cell(v.fcp, v.samples, ms),
      cell(v.inp, v.samples, ms),
      cell(v.cls, v.samples, cls3),
      cell(v.ttfb, v.samples, ms),
    ]);

  return (
    <div className="page fade-in" style={{ maxWidth: 1100 }}>
      <div className="row between" style={{ alignItems: "flex-end", marginBottom: 16 }}>
        <div>
          <div className="eyebrow">
            Performance · {singleTenant ? tenantName(sp.tenant) : "select a tenant"}
          </div>
          <h1 className="page-h1">Request performance</h1>
          <p className="page-lede">
            Latency percentiles and error rates from <code>http.server.request</code> spans across{" "}
            {winLabel}. Duration is <code>span.end_time − span.start_time</code> (ms); routes are
            templated by the emitter so cardinality stays flat. Aggregates only.
          </p>
        </div>
        {routes ? (
          <span className="chip" style={{ ["--chip-c" as string]: "var(--ok)" }}>
            <span className="chip-dot" />
            live · {winLabel}
          </span>
        ) : null}
      </div>

      {singleTenant && [routes,buckets,lcp,inp,cls,ttfb,fcp].includes(null)&&<p role="alert">Some performance queries failed. Coverage is incomplete.</p>}
      {singleTenant && <FlagMetrics scope={scope} range={range}/>}
      {!singleTenant ? (
        <div className="panel panel-pad">
          <EmptyState
            glyph="filter"
            title="Pick a tenant to see performance"
            hint="APM metrics are scoped to one tenant. Choose a tenant in the top bar (operators default to all tenants)."
          />
        </div>
      ) : (routes ?? []).length === 0 && (buckets ?? []).length === 0 && vitalRows.length === 0 ? (
        <div className="panel panel-pad">
          <EmptyState
            glyph="empty"
            title={buckets===null?"Request data unavailable":"No http.server.request spans in this window"}
            hint="Instrument the service with the s10 HTTP layer (constant span name, templated http.route) and spans appear here."
          />
        </div>
      ) : (
        <>
          <div className="grid" style={{ gridTemplateColumns: "repeat(4, 1fr)", marginBottom: 14 }}>
            <StatTile
              label="Requests"
              icon="signals"
              value={buckets?nfShort(totalReqs):"—"}
              sub={<span className="muted">{winLabel} window</span>}
            />
            <StatTile
              label="Error rate"
              icon="alert"
              value={totalReqs?pctStr(errRate):"—"}
              accent={errRate > 0.01 ? "var(--c-clay)" : "var(--ok)"}
              sub={<span className="muted">{totalReqs?nf(totalErrs)+" 5xx spans":"No eligible requests"}</span>}
            />
            <StatTile
              label="Routes"
              icon="layers"
              value={routes?nf(routes.length):"—"}
              sub={<span className="muted">templated http.route</span>}
            />
            <StatTile
              label="Slowest p95"
              icon="clock"
              value={slowest ? ms(slowest.p95) : "—"}
              accent="var(--c-mustard)"
              sub={<span className="muted mono">{slowest?.key ?? "no routes"}</span>}
            />
          </div>

          <div className="panel" style={{ marginBottom: 14 }}>
            <div className="panel-head">
              <span className="panel-title">Latency over time</span>
              <div className="spacer" />
              <span className="muted" style={{ fontSize: 11 }}>
                p50 / p95 / p99 per {bucket}
              </span>
            </div>
            <div className="panel-pad">
              {(buckets ?? []).length ? (
                <LatencyChart rows={buckets ?? []} bucket={bucket} />
              ) : (
                <EmptyState title="No spans in this window" glyph="empty" />
              )}
            </div>
          </div>

          <div className="panel">
            <div className="panel-head">
              <span className="panel-title">By route</span>
              <div className="spacer" />
              <span className="muted" style={{ fontSize: 11 }}>
                {routeRows.length} routes · sorted by traffic
              </span>
            </div>
            <div className="panel-pad">
              {routeRows.length ? (
                <DataTable
                  data={{
                    cols: ["route", "requests", "errors", "p50", "p95", "p99"],
                    rows: routeRows,
                  }}
                />
              ) : (
                <EmptyState title="No routes in this window" glyph="empty" />
              )}
            </div>
          </div>

          <div className="panel" style={{ marginTop: 14 }}>
            <div className="panel-head">
              <span className="panel-title">Pageload vitals by page</span>
              <div className="spacer" />
              <span className="muted" style={{ fontSize: 11 }}>
                web_vitals events · CLS unitless, the rest ms · "· N%" = coverage
              </span>
            </div>
            <div className="panel-pad">
              {vitalRows.length ? (
                <DataTable
                  data={{
                    cols: [
                      "page",
                      "samples",
                      "LCP p50",
                      "LCP p95",
                      "FCP p50",
                      "INP p50",
                      "CLS p50",
                      "TTFB p50",
                    ],
                    rows: vitalRows,
                  }}
                />
              ) : (
                <EmptyState
                  title="No web_vitals events in this window"
                  glyph="empty"
                  hint="The @s10/web SDK emits one web_vitals event per metric (autoWebVitals, on by default) with context.pathname — pageload metrics appear here per page."
                />
              )}
            </div>
          </div>
        </>
      )}
    </div>
  );
}

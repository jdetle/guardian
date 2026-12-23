import { SiteReport } from "@/app/components/SiteReport";

import { BreakdownControls } from "@/app/components/BreakdownControls";
import { BarChart, DataTable, EmptyState, type BarDatum } from "@/app/components/charts";

import { nf, resolveScope, tenantName, windowLabel } from "@/lib/enums";
import { breakdown, type BreakdownDim, type GroupCount, type Scope } from "@/lib/s10";

export const dynamic = "force-dynamic";

type SearchParams = Promise<Record<string, string | string[] | undefined>>;

const BAR_COLORS = ["var(--c-olive)", "var(--c-slate)", "var(--c-iris)", "var(--c-mustard)", "var(--c-clay)"];

function one(v: string | string[] | undefined): string | undefined {
  return Array.isArray(v) ? v[0] : v;
}

/** Validate the page-local breakdown dim against the server allowlist shape. */
function parseBreakdownDim(raw: string | undefined): BreakdownDim | null {
  if (!raw) return null;
  if (["name", "category", "source", "received_via", "kind"].includes(raw)) {
    return raw as BreakdownDim;
  }
  if (/^(attributes|context)\.[A-Za-z0-9_.]+$/.test(raw)) return raw as BreakdownDim;
  return null;
}

export default async function AnalyticsPage({ searchParams }: { searchParams: SearchParams }) {
  const raw = await searchParams;
  const sp = await resolveScope(raw);
  const scope: Scope = { role: sp.role, tenant: sp.tenant, includeSelf: sp.includeSelf };
  // ── Breakdown explorer state (page-local params, funnel convention) ──────
  const singleTenant = sp.tenant && sp.tenant !== "all";
  const bkind = one(raw.bkind) ?? "page";
  const bdim = parseBreakdownDim(one(raw.bdim)) ?? ("source" as BreakdownDim);
  const bmeasure = one(raw.bmeasure) === "uniques" ? "uniques" : "events";
  const range = { fromMs: sp.fromMs, toMs: sp.toMs };
  const breakdownRows: GroupCount[] | null =
    singleTenant && (raw.bdim || raw.bkind)
      ? await breakdown({ kind: bkind, dim: bdim, ...range, limit: 25, measure: bmeasure }, scope).catch(
          () => null,
        )
      : null;
  const bars: BarDatum[] = (breakdownRows ?? []).map((g, i) => ({
    key: g.key || "(empty)",
    count: g.count,
    c: BAR_COLORS[i % BAR_COLORS.length],
  }));

  return (
    <div className="page fade-in" style={{ maxWidth: 1100 }}>
      <SiteReport scope={sp} />
      {singleTenant && (
        <details open={!!raw.bdim || !!raw.bkind}>
          <summary>Advanced breakdown explorer</summary>
          <div style={{ marginTop: 22 }}>
            <div className="eyebrow">
              Breakdown · {singleTenant ? tenantName(sp.tenant) : "select a tenant"}
            </div>
            <h2 className="page-h1" style={{ fontSize: 20 }}>
              Breakdown explorer
            </h2>
            <p className="page-lede">
              Top values of any allowlisted dimension over one tenant&apos;s signals across{" "}
              {windowLabel(sp.win)} — counts or exact uniques, via <code>/v1/breakdown</code>.
            </p>

            <BreakdownControls kind={bkind} dim={bdim} measure={bmeasure} />
            {breakdownRows && breakdownRows.length > 0 ? (
              <div className="grid" style={{ gridTemplateColumns: "1fr 1fr" }}>
                <div className="panel">
                  <div className="panel-head">
                    <span className="panel-title">
                      {bkind} by {bdim}
                    </span>
                    <div className="spacer" />
                    <span className="muted" style={{ fontSize: 11 }}>
                      {bmeasure === "uniques" ? "distinct identities" : "signal count"}
                    </span>
                  </div>
                  <div className="panel-pad">
                    <BarChart data={bars} />
                  </div>
                </div>
                <div className="panel">
                  <div className="panel-head">
                    <span className="panel-title">Rows</span>
                    <div className="spacer" />
                    <span className="muted" style={{ fontSize: 11 }}>
                      top {breakdownRows.length}
                    </span>
                  </div>
                  <div className="panel-pad">
                    <DataTable
                      data={{
                        cols: [bdim, bmeasure],
                        rows: breakdownRows.map((g) => [g.key || "(empty)", nf(g.count)]),
                      }}
                    />
                  </div>
                </div>
              </div>
            ) : !raw.bdim && !raw.bkind ? null : breakdownRows ? (
              <div className="panel panel-pad">
                <EmptyState
                  glyph="empty"
                  title="No rows for this breakdown"
                  hint="No signals matched this kind/dimension in the window."
                />
              </div>
            ) : (
              <div className="panel panel-pad">
                <EmptyState
                  glyph="empty"
                  title="Breakdown query failed"
                  hint="Custom keys must look like attributes.browser or context.pathname."
                />
              </div>
            )}
          </div>
        </details>
      )}
    </div>
  );
}

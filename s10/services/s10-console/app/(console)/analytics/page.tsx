import Link from "next/link";

import { BreakdownControls } from "@/app/components/BreakdownControls";
import { BarChart, DataTable, EmptyState, type BarDatum } from "@/app/components/charts";
import { Icon } from "@/app/components/Icon";
import { ANALYTICS_TILES, probeAnalyticsShelf } from "@/lib/analyticsShelf";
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
  const probes =
    sp.role === "operator"
      ? await probeAnalyticsShelf(scope, sp.tenant).catch(() => [])
      : [];
  const probeById = new Map(probes.map((p) => [p.id, p]));

  // ── Breakdown explorer state (page-local params, funnel convention) ──────
  const singleTenant = sp.tenant && sp.tenant !== "all";
  const bkind = one(raw.bkind) ?? "page";
  const bdim = parseBreakdownDim(one(raw.bdim)) ?? ("context.pathname" as BreakdownDim);
  const bmeasure = one(raw.bmeasure) === "uniques" ? "uniques" : "events";
  const range = { fromMs: sp.fromMs, toMs: sp.toMs };
  const breakdownRows: GroupCount[] | null = singleTenant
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
      <div className="eyebrow">Analytics · shelf</div>
      <h1 className="page-h1">Product analytics</h1>
      <p className="page-lede">
        Probe status for each analytics endpoint against s10-query (operator scope — not mock data).
        The <Link href="/funnel">Funnel</Link> panel ships as its own screen; retention and breakdown
        are next. None are blocked on ClickHouse.{" "}
        <Link href="/roadmap">Roadmap</Link> covers the ClickHouse scale-out, which is a graduation
        seam, not a prerequisite.
      </p>

      {sp.role !== "operator" ? (
        <div className="panel panel-pad">
          <EmptyState
            glyph="lock"
            title="Operator scope required"
            hint="Switch to Operator in the top bar to probe analytics endpoints."
          />
        </div>
      ) : (
        <div className="grid" style={{ gridTemplateColumns: "repeat(auto-fill, minmax(280px, 1fr))", gap: 12 }}>
          {ANALYTICS_TILES.map((tile) => {
            const probe = probeById.get(tile.id);
            const status = probe?.label ?? "unknown";
            const isLive = probe?.status === 200;
            return (
              <div key={tile.id} className="panel analytics-tile">
                <div className="panel-head">
                  <span className="panel-title">{tile.title}</span>
                  <span
                    className={"chip sm " + (isLive ? "" : "ghost")}
                    style={{
                      ["--chip-c" as string]: isLive
                        ? "var(--ok)"
                        : probe?.status === 501
                          ? "var(--muted-ink)"
                          : "var(--warn)",
                    }}
                  >
                    <span className="chip-dot" />
                    {status}
                  </span>
                </div>
                <div className="panel-pad">
                  <p style={{ fontSize: 13, margin: "0 0 10px" }}>{tile.description}</p>
                  <p className="muted" style={{ fontSize: 11, margin: 0 }}>
                    <Icon name="info" size={11} /> {tile.platformNote}
                  </p>
                  {probe?.detail ? (
                    <pre
                      className="mono muted"
                      style={{ fontSize: 10, marginTop: 10, whiteSpace: "pre-wrap" }}
                    >
                      {probe.detail}
                    </pre>
                  ) : null}
                  {isLive ? (
                    <p className="muted" style={{ fontSize: 11, marginTop: 10 }}>
                      Probe tenant: {tenantName(sp.tenant === "all" ? "rust-blog" : sp.tenant)}
                    </p>
                  ) : null}
                  {tile.href ? (
                    <p style={{ fontSize: 12, marginTop: 10 }}>
                      <Link href={tile.href}>Open {tile.title.toLowerCase()} →</Link>
                    </p>
                  ) : null}
                </div>
              </div>
            );
          })}
        </div>
      )}

      <div style={{ marginTop: 22 }}>
        <div className="eyebrow">Breakdown · {singleTenant ? tenantName(sp.tenant) : "select a tenant"}</div>
        <h2 className="page-h1" style={{ fontSize: 20 }}>
          Breakdown explorer
        </h2>
        <p className="page-lede">
          Top values of any allowlisted dimension over one tenant&apos;s signals across{" "}
          {windowLabel(sp.win)} — counts or exact uniques, via <code>/v1/breakdown</code>.
        </p>

        {!singleTenant ? (
          <div className="panel panel-pad">
            <EmptyState
              glyph="filter"
              title="Pick a tenant to explore breakdowns"
              hint="Breakdown runs within one tenant. Choose a tenant in the top bar."
            />
          </div>
        ) : (
          <>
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
            ) : breakdownRows ? (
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
          </>
        )}
      </div>
    </div>
  );
}

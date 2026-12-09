import { BarChart, EmptyState, type BarDatum } from "@/app/components/charts";
import { StatTile } from "@/app/components/screen-bits";
import { nf, nfShort } from "@/lib/enums";
import { breakdown, type Scope } from "@/lib/s10";

/** Trim a referrer to its origin so the chart groups by site, not full URL. */
function referrerLabel(raw: string): string {
  if (!raw) return "(direct)";
  try {
    return new URL(raw).hostname || raw;
  } catch {
    return raw;
  }
}

/**
 * Content analytics for a single tenant — top pages and top referrers over
 * `kind=page` envelopes, via `/v1/breakdown`. Surfaces both page views and
 * exact unique visitors (`count(distinct identity.distinct_id)`), computed in
 * Postgres — no ClickHouse `uniqExact` required at this scale. Counts only; no
 * envelope rows transit here. Renders nothing for the cross-tenant "all" scope
 * because the breakdown endpoint runs within one tenant.
 */
export async function ContentPanel({
  scope,
  fromMs,
  toMs,
}: {
  scope: Scope;
  fromMs: number;
  toMs: number;
}) {
  if (!scope.tenant || scope.tenant === "all") return null;

  // The browser SDK records pathname/referrer under `context` (and identifies
  // anonymous visitors via identity.anonymous_id, which the uniques measure
  // counts server-side).
  const win = { kind: "page" as const, fromMs, toMs };
  const [pageViews, pageUniques, referrers, totalViews, totalUniques] = await Promise.all([
    breakdown({ ...win, dim: "context.pathname", limit: 12 }, scope).catch(() => []),
    breakdown({ ...win, dim: "context.pathname", measure: "uniques", limit: 100 }, scope).catch(
      () => [],
    ),
    breakdown({ ...win, dim: "context.referrer", limit: 12 }, scope).catch(() => []),
    // One bucket each (grouped by kind, filtered to page) → window totals that
    // are not truncated by the per-page row limit above.
    breakdown({ ...win, dim: "kind" }, scope).catch(() => []),
    breakdown({ ...win, dim: "kind", measure: "uniques" }, scope).catch(() => []),
  ]);

  // Nothing to show if there are no page views in the window.
  if (!pageViews.length && !totalViews.length) return null;

  const uniqByPath = new Map(pageUniques.map((g) => [g.key, g.count]));
  const totalViewsN = totalViews.reduce((a, g) => a + g.count, 0);
  const totalUniquesN = totalUniques.reduce((a, g) => a + g.count, 0);

  const refByHost = new Map<string, number>();
  for (const g of referrers) {
    const label = referrerLabel(g.key);
    refByHost.set(label, (refByHost.get(label) ?? 0) + g.count);
  }
  const refBars: BarDatum[] = [...refByHost.entries()]
    .map(([key, count]) => ({ key, count, c: "var(--c-mustard)" }))
    .sort((a, b) => b.count - a.count);

  return (
    <>
      {/* page-engagement stat row */}
      <div className="grid" style={{ gridTemplateColumns: "repeat(2, 1fr)", marginBottom: 14 }}>
        <StatTile
          label="Unique visitors"
          icon="user"
          value={nfShort(totalUniquesN)}
          accent="var(--c-iris)"
          sub={<span className="muted">distinct identities · page views</span>}
        />
        <StatTile
          label="Page views"
          icon="signals"
          value={nfShort(totalViewsN)}
          sub={<span className="muted">kind:&quot;page&quot; in window</span>}
        />
      </div>

      <div className="grid" style={{ gridTemplateColumns: "1fr 1fr", marginBottom: 14 }}>
        <div className="panel">
          <div className="panel-head">
            <span className="panel-title">Top pages</span>
            <div className="spacer" />
            <span className="muted" style={{ fontSize: 11 }}>
              views · unique visitors
            </span>
          </div>
          <div className="panel-pad">
            {pageViews.length ? (
              <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                <div
                  className="muted"
                  style={{
                    display: "grid",
                    gridTemplateColumns: "1fr 64px 64px",
                    fontSize: 10,
                    textTransform: "uppercase",
                    letterSpacing: "0.04em",
                  }}
                >
                  <span>path</span>
                  <span style={{ textAlign: "right" }}>views</span>
                  <span style={{ textAlign: "right" }}>uniq</span>
                </div>
                {pageViews.map((g) => {
                  // The store coalesces a missing pathname to "" — its own
                  // group, distinct from the real "/" row. Label it instead of
                  // coercing to "/", which collides with that row's key.
                  const path = g.key || "(none)";
                  return (
                    <div
                      key={g.key}
                      style={{
                        display: "grid",
                        gridTemplateColumns: "1fr 64px 64px",
                        fontFamily: "var(--font-mono)",
                        fontSize: 12,
                      }}
                    >
                      <span
                        style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}
                      >
                        {path}
                      </span>
                      <span style={{ textAlign: "right" }}>{nf(g.count)}</span>
                      <span style={{ textAlign: "right", color: "var(--c-iris)" }}>
                        {nf(uniqByPath.get(g.key) ?? 0)}
                      </span>
                    </div>
                  );
                })}
              </div>
            ) : (
              <EmptyState
                glyph="empty"
                title="No page views in this window"
                hint="The browser SDK emits kind=page with a pathname attribute."
              />
            )}
          </div>
        </div>
        <div className="panel">
          <div className="panel-head">
            <span className="panel-title">Top referrers</span>
            <div className="spacer" />
            <span className="muted" style={{ fontSize: 11 }}>
              page views · by source site
            </span>
          </div>
          <div className="panel-pad">
            {refBars.length ? (
              <BarChart data={refBars} />
            ) : (
              <EmptyState glyph="empty" title="No referrers in this window" />
            )}
          </div>
        </div>
      </div>
    </>
  );
}

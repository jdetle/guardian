import { BarChart, EmptyState, type BarDatum } from "@/app/components/charts";
import { Chip, StyleKey } from "@/app/components/chips";

import { HeroTimeseries } from "@/app/components/HeroTimeseries";
import { Icon } from "@/app/components/Icon";
import { SourceIngestPanel } from "@/app/components/SourceIngestPanel";
import { IngestHealthDot, StatTile } from "@/app/components/screen-bits";
import { CATEGORY, KIND, nf, nfShort, resolveScope, tenantName, windowLabel } from "@/lib/enums";
import {
  aggregateEnvelopes,
  fetchIssues,
  fetchTimeseries,
  health,
  listRejections,
  listScrubEvents,
  listTenants,
  type Scope,
} from "@/lib/s10";

type SearchParams = Promise<Record<string, string | string[] | undefined>>;
export async function Telemetry({ searchParams }: { searchParams: SearchParams }) {
  const sp = await resolveScope(await searchParams);
  const scope: Scope = { role: sp.role, tenant: sp.tenant, includeSelf: sp.includeSelf };
  const crossTenant = sp.role === "operator" && sp.tenant === "all";
  const winLabel = windowLabel(sp.win);
  const range = { fromMs: sp.fromMs, toMs: sp.toMs };

  // Fetch everything in parallel — best-effort so a single failure doesn't blank
  // the whole screen.
  const winDuration = sp.toMs - sp.fromMs;
  const priorRange = { fromMs: sp.fromMs - winDuration, toMs: sp.fromMs };

  const [ts, byKind, byCat, tenants, hp, rejections, scrubs, issues, priorIssues] = await Promise.all([
    fetchTimeseries({ ...range, bucket: sp.bucket }, scope).catch(() => []),
    aggregateEnvelopes({ ...range, limit: 50 }, "kind", scope).catch(() => []),
    aggregateEnvelopes({ ...range, limit: 50 }, "category", scope).catch(() => []),
    crossTenant ? listTenants(scope).catch(() => []) : Promise.resolve([]),
    health(),
    crossTenant ? listRejections(200).catch(() => []) : Promise.resolve([]),
    crossTenant ? listScrubEvents(200).catch(() => []) : Promise.resolve([]),
    // Issues fetch is per-tenant — returns null on operator/all-tenant scope.
    sp.tenant === "all" ? null : fetchIssues({ ...range, limit: 500 }, scope).catch(() => null),
    sp.tenant === "all" ? null : fetchIssues({ ...priorRange, limit: 500 }, scope).catch(() => null),
  ]);

  const total = (byKind ?? []).reduce((a, g) => a + g.count, 0);
  const errTotal = (byKind ?? []).find((g) => g.key === "bug")?.count ?? 0;

  // Unique fingerprints in the current window (null when cross-tenant issues
  // fetch is unavailable; fall back to occurrence count in that case).
  const uniqueErrors = issues != null ? issues.length : null;
  const priorUniqueErrors = priorIssues != null ? priorIssues.length : null;
  const errorDelta =
    uniqueErrors != null && priorUniqueErrors != null ? uniqueErrors - priorUniqueErrors : null;
  const healthy = hp?.db === "ok" || hp?.status === "ok";

  const kindBars: BarDatum[] = (byKind ?? []).map((d) => ({
    key: KIND[d.key]?.label ?? d.key,
    count: d.count,
    c: KIND[d.key]?.c ?? "var(--muted-ink)",
  }));
  const catBars: BarDatum[] = (byCat ?? []).map((d) => ({
    key: CATEGORY[d.key]?.label ?? d.key,
    count: d.count,
    c: CATEGORY[d.key]?.c ?? "var(--muted-ink)",
  }));

  // Trust signals — derived from live rejection / scrub feeds (operator only).
  const rejByReason = new Map<string, number>();
  for (const r of rejections ?? []) rejByReason.set(r.reason, (rejByReason.get(r.reason) || 0) + 1);
  const scrubHits = (scrubs ?? []).reduce((a, s) => a + s.hits, 0);
  const integ: { label: string; n: number; c: string }[] = [
    { label: "rejected", n: (rejections ?? []).length, c: "var(--c-clay)" },
    { label: "scrub hits", n: scrubHits, c: "var(--c-iris)" },
    ...[...rejByReason.entries()].slice(0, 3).map(([reason, n]) => ({
      label: reason,
      n,
      c: "var(--c-mustard)",
    })),
  ];

  return (
    <div className="page fade-in">
      <h2>Telemetry · {tenantName(sp.tenant)}</h2>
      {/* hero chart */}
      <div className="panel" style={{ marginBottom: 14 }}>
        <div className="panel-head">
          <span className="panel-title">Signal volume</span>
          <span className="muted" style={{ fontSize: 12, fontFamily: "var(--font-mono)" }}>
            {nf(total)} signals · {sp.bucket === "day" ? "daily" : "hourly"} buckets
          </span>
          <div className="spacer" />
        </div>
        <div className="panel-pad" style={{ paddingTop: 8 }}>
          {ts.length ? (
            <HeroTimeseries points={ts} bucket={sp.bucket} />
          ) : (
            <EmptyState title="No data in this window" glyph="empty" />
          )}
        </div>
      </div>

      {/* stat tiles */}
      <div className="grid" style={{ gridTemplateColumns: "repeat(4, 1fr)", marginBottom: 14 }}>
        <StatTile
          label="Total signals"
          icon="signals"
          value={nfShort(total)}
          sub={<span className="muted">{winLabel} window</span>}
        />
        <StatTile
          label={uniqueErrors == null ? "Error occurrences" : "Unique errors"}
          icon="bug"
          value={uniqueErrors != null ? nf(uniqueErrors) : nf(errTotal)}
          accent={errTotal > 0 ? "var(--c-clay)" : undefined}
          sub={
            errorDelta != null ? (
              errorDelta === 0 ? (
                <span className="muted">= prior window</span>
              ) : errorDelta > 0 ? (
                <span className="muted">
                  <span style={{ color: "var(--c-clay)" }}>↑ {nf(errorDelta)}</span> vs prior window
                </span>
              ) : (
                <span className="muted">
                  <span style={{ color: "var(--ok)" }}>↓ {nf(Math.abs(errorDelta))}</span> vs prior window
                </span>
              )
            ) : (
              <span className="muted">{nf(errTotal)} occurrences</span>
            )
          }
        />
        <StatTile
          label={crossTenant ? "Active tenants" : "Tenant"}
          icon={crossTenant ? "admin" : "user"}
          value={crossTenant ? (tenants ?? []).length : tenantName(sp.tenant)}
          sub={
            <span className="muted">
              {crossTenant
                ? `${(tenants ?? []).filter((t) => Date.now() - t.last_seen_ms < 600_000).length} active now`
                : "single-tenant scope"}
            </span>
          }
        />
        <StatTile
          label="Ingest health"
          icon="database"
          value={
            <span className="row" style={{ gap: 8 }}>
              <IngestHealthDot status={healthy ? "ok" : "down"} />
              {healthy ? "OK" : "Down"}
            </span>
          }
          sub={<span className="muted">db · {hp?.db ?? "unknown"}</span>}
        />
      </div>

      {crossTenant ? <SourceIngestPanel scope={scope} fromMs={sp.fromMs} toMs={sp.toMs} /> : null}

      {/* breakdown bars */}
      <div className="grid" style={{ gridTemplateColumns: "1fr 1fr", marginBottom: 14 }}>
        <div className="panel">
          <div className="panel-head">
            <span className="panel-title">By kind</span>
            <div className="spacer" />
            <span className="muted" style={{ fontSize: 12 }}>
              {kindBars.length} kinds
            </span>
          </div>
          <div className="panel-pad">
            {kindBars.length ? <BarChart data={kindBars} /> : <span className="muted">No data</span>}
          </div>
        </div>
        <div className="panel">
          <div className="panel-head">
            <span className="panel-title">By category</span>
            <div className="spacer" />
            <span className="muted" style={{ fontSize: 12 }}>
              {catBars.length} categories
            </span>
          </div>
          <div className="panel-pad">
            {catBars.length ? <BarChart data={catBars} /> : <span className="muted">No data</span>}
          </div>
        </div>
      </div>

      {/* ingest integrity strip — operator only (cross-tenant trust feeds) */}
      {crossTenant ? (
        <div className="panel" style={{ marginBottom: 14 }}>
          <div className="panel-head">
            <span className="panel-title">Ingest integrity</span>
            <span className="pii-chip" style={{ marginLeft: 4 }}>
              <Icon name="shieldcheck" size={11} /> trust signals
            </span>
            <div className="spacer" />
            <span className="muted" style={{ fontSize: 12 }}>
              recent
            </span>
          </div>
          <div className="panel-pad">
            <div className="integ">
              {integ.map((it) => (
                <div className="integ-chip" key={it.label}>
                  <span className="ic-dot" style={{ background: it.c }} />
                  <span className="ic-n" style={{ color: it.c }}>
                    {nf(it.n)}
                  </span>
                  <span className="ic-l">{it.label}</span>
                </div>
              ))}
              <span className="muted" style={{ fontSize: 12, marginLeft: 4 }}>
                <Icon name="info" size={12} style={{ verticalAlign: "-2px", marginRight: 4 }} />
                rejections enforce consent, quota &amp; cardinality before write · scrubs are applied at the
                adapter boundary
              </span>
            </div>
          </div>
        </div>
      ) : null}

      {/* style key */}
      <div className="panel">
        <div className="panel-head">
          <span className="panel-title">Chip &amp; color key</span>
          <div className="spacer" />
          <span className="muted" style={{ fontSize: 12 }}>
            one visual language for every enum
          </span>
        </div>
        <div className="panel-pad">
          <StyleKey />
        </div>
      </div>
    </div>
  );
}

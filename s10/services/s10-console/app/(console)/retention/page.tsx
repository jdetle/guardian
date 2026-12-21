import { EmptyState, Heatmap } from "@/app/components/charts";
import { RetentionControls } from "@/app/components/RetentionControls";
import { StatTile } from "@/app/components/screen-bits";
import { nf, nfShort, resolveScope, tenantName } from "@/lib/enums";
import { aggregateEnvelopes, fetchRetention, type RetentionMatrix, type Scope } from "@/lib/s10";

export const dynamic = "force-dynamic";

type SearchParams = Promise<Record<string, string | string[] | undefined>>;

function one(v: string | string[] | undefined): string | undefined {
  return Array.isArray(v) ? v[0] : v;
}

const PERIOD_CHOICES = [4, 8, 12, 26];

/** Parse the page-local retention params (`rcohort`, `rreturn`, `rgran`, `rperiods`). */
function parseRetentionParams(raw: Record<string, string | string[] | undefined>): {
  cohortEvent: string;
  returnEvent: string;
  granularity: "day" | "week";
  periods: number;
} {
  const cohortEvent = (one(raw.rcohort) ?? "").trim();
  const returnEvent = (one(raw.rreturn) ?? "any").trim() || "any";
  const granularity = one(raw.rgran) === "day" ? "day" : "week";
  const p = Number(one(raw.rperiods));
  const periods = PERIOD_CHOICES.includes(p) ? p : 8;
  return { cohortEvent, returnEvent, granularity, periods };
}

export default async function RetentionPage({ searchParams }: { searchParams: SearchParams }) {
  const raw = await searchParams;
  const sp = await resolveScope(raw);
  const scope: Scope = { role: sp.role, tenant: sp.tenant, includeSelf: sp.includeSelf };

  // Like funnel, the retention store runs within one tenant — prompt operators
  // (who default to the "all" scope) to pin one.
  const singleTenant = sp.tenant && sp.tenant !== "all";

  // Distinct event names power the cohort/return datalists. 90-day range —
  // retention cohorts look further back than the topbar window.
  const now = Date.now();
  const lookback = { fromMs: now - 90 * 86_400_000, toMs: now };
  const suggestions = singleTenant
    ? (await aggregateEnvelopes({ ...lookback, kind: "event", limit: 50, reportOnly: true }, "name", scope).catch(() => []))
        .map((g) => g.key)
        .filter(Boolean)
    : [];

  let { cohortEvent } = parseRetentionParams(raw);
  const { returnEvent, granularity, periods } = parseRetentionParams(raw);
  // Seed with the tenant's most common event so the screen renders a real
  // matrix on first load rather than an empty form.
  const seeded = !cohortEvent && suggestions.length > 0;
  if (seeded) cohortEvent = suggestions[0];

  const matrix: RetentionMatrix | null =
    singleTenant && cohortEvent
      ? await fetchRetention({ cohortEvent, returnEvent, granularity, periods }, scope).catch(
          () => null,
        )
      : null;

  // Heatmap values as % of cohort size — raw counts would let period 0 drown
  // the gradient. Cohort sizes ride along in the row label.
  const cohorts = matrix?.cohorts ?? [];
  const heat = {
    rows: cohorts.map((c) => `${c.cohort} · ${nfShort(c.sizes[0] ?? 0)}`),
    cols: (matrix?.period_labels ?? []).map((p) => `${granularity === "week" ? "wk" : "d"} ${p}`),
    values: cohorts.map((c) => {
      const size = c.sizes[0] ?? 0;
      return (matrix?.period_labels ?? []).map((_, i) => {
        const v = c.sizes[i] ?? 0;
        return size > 0 ? Math.round((v / size) * 100) : 0;
      });
    }),
  };

  const totalCohortIdentities = cohorts.reduce((acc, c) => acc + (c.sizes[0] ?? 0), 0);
  // Average period-1 return rate across cohorts that have a period 1.
  const p1 = cohorts.filter((c) => c.sizes.length > 1 && (c.sizes[0] ?? 0) > 0);
  const p1Rate =
    p1.length > 0
      ? p1.reduce((acc, c) => acc + c.sizes[1] / c.sizes[0], 0) / p1.length
      : 0;

  return (
    <div className="page fade-in" style={{ maxWidth: 1100 }}>
      <div className="row between" style={{ alignItems: "flex-end", marginBottom: 16 }}>
        <div>
          <div className="eyebrow">
            Retention · {singleTenant ? tenantName(sp.tenant) : "select a tenant"}
          </div>
          <h1 className="page-h1">Cohort retention</h1>
          <p className="page-lede">
            Identities bucketed by the period of their first <code>{cohortEvent || "cohort"}</code>{" "}
            event; each cell is the share still active <em>n</em> periods later. Counts only — no
            raw events transit here. 90-day cohort lookback, on Postgres.
          </p>
        </div>
        {matrix ? (
          <span className="chip" style={{ ["--chip-c" as string]: "var(--ok)" }}>
            <span className="chip-dot" />
            live · {granularity}
          </span>
        ) : null}
      </div>

      {!singleTenant ? (
        <div className="panel panel-pad">
          <EmptyState
            glyph="filter"
            title="Pick a tenant to build cohorts"
            hint="Retention is scoped to one tenant. Choose a tenant in the top bar (operators default to all tenants)."
          />
        </div>
      ) : (
        <>
          <RetentionControls
            cohortEvent={cohortEvent}
            returnEvent={returnEvent}
            granularity={granularity}
            periods={periods}
            suggestions={suggestions}
          />

          {seeded ? (
            <p className="muted" style={{ fontSize: 12, margin: "0 0 14px" }}>
              Showing cohorts for this tenant&apos;s most common event. Change the cohort event
              above to build your own.
            </p>
          ) : null}

          {matrix && cohorts.length > 0 ? (
            <>
              <div className="grid" style={{ gridTemplateColumns: "repeat(3, 1fr)", marginBottom: 14 }}>
                <StatTile
                  label="Cohorts"
                  icon="retention"
                  value={nf(cohorts.length)}
                  sub={<span className="muted">{granularity === "week" ? "weekly" : "daily"} buckets</span>}
                />
                <StatTile
                  label="Identities"
                  icon="user"
                  value={nfShort(totalCohortIdentities)}
                  accent="var(--c-iris)"
                  sub={<span className="muted">entered a cohort</span>}
                />
                <StatTile
                  label={`Period-1 return`}
                  icon="check"
                  value={`${(p1Rate * 100).toFixed(1)}`}
                  unit="%"
                  accent={p1Rate < 0.1 ? "var(--c-terracotta)" : "var(--ok)"}
                  sub={<span className="muted">avg across cohorts</span>}
                />
              </div>

              <div className="panel">
                <div className="panel-head">
                  <span className="panel-title">
                    {cohortEvent} → {returnEvent === "any" ? "any activity" : returnEvent}
                  </span>
                  <div className="spacer" />
                  <span className="muted" style={{ fontSize: 11 }}>
                    % of cohort active per period · row label shows cohort size
                  </span>
                </div>
                <div className="panel-pad">
                  <Heatmap data={heat} />
                </div>
              </div>
            </>
          ) : matrix ? (
            <div className="panel panel-pad">
              <EmptyState
                glyph="empty"
                title="No cohorts in the lookback window"
                hint="No identities performed the cohort event in the last 90 days. Try a different event."
              />
            </div>
          ) : !cohortEvent ? (
            <div className="panel panel-pad">
              <EmptyState
                glyph="filter"
                title="Pick a cohort event"
                hint={
                  suggestions.length
                    ? "Choose an event above to bucket identities into cohorts."
                    : "This tenant has no event-kind signals in the last 90 days yet."
                }
              />
            </div>
          ) : (
            <div className="panel panel-pad">
              <EmptyState glyph="empty" title="Retention query failed" hint="Try a different event or fewer periods." />
            </div>
          )}
        </>
      )}
    </div>
  );
}

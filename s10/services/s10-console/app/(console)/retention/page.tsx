import { goalFor } from "@/lib/siteGoals";
import { isAction } from "@/lib/sites";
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

  let days = one(raw.lookback) === "90" ? 90 : 28;
  // Distinct event names power the cohort/return datalists.
  // retention cohorts look further back than the topbar window.
  const now = Date.now();
  const lookback = { fromMs: now - days * 86_400_000, toMs: now };
  let failed = false;
  const suggestions = singleTenant
    ? (
        await aggregateEnvelopes(
          { ...lookback, kind: "event", limit: 50, reportOnly: true },
          "name",
          scope,
        ).catch(() => {
          failed = true;
          return [];
        })
      )
        .map((g) => g.key)
        .filter(isAction)
    : [];

  let { cohortEvent } = parseRetentionParams(raw);
  const { returnEvent, granularity, periods } = parseRetentionParams(raw);
  const goal = singleTenant ? await goalFor(sp.tenant) : "";
  const seeded = !cohortEvent && !!goal;
  if (seeded) cohortEvent = goal;
  const chosenReturn = seeded && !raw.rreturn ? goal : returnEvent;
  // Keep a shorter, explicitly labelled report available on slow installations.

  const run = () =>
    fetchRetention(
      { cohortEvent, returnEvent: chosenReturn, granularity, periods, fromMs: now - days * 86400000 },
      scope,
    );
  let matrix: RetentionMatrix | null = null;
  if (singleTenant && cohortEvent) {
    try {
      matrix = await run();
    } catch {
      if (days === 90) {
        days = 28;
        matrix = await run().catch(() => null);
      }
    }
  }
  const period = (granularity === "day" ? 1 : 7) * 86400000;
  const complete = (date: string, i: number) => Date.parse(date) + (i + 1) * period <= now;
  const cohorts = matrix?.cohorts ?? [];
  const heat = {
    rows: cohorts.map((c) => `${c.cohort} · ${nfShort(c.sizes[0] ?? 0)}`),
    cols: (matrix?.period_labels ?? []).map((p) => `${granularity === "week" ? "wk" : "d"} ${p}`),
    values: cohorts.map((c) => {
      const size = c.sizes[0] ?? 0;
      return (matrix?.period_labels ?? []).map((_, i) => {
        if (i > 0 && !complete(c.cohort, i)) return null;
        const v = c.sizes[i] ?? 0;
        return size > 0 ? Math.round((v / size) * 100) : 0;
      });
    }),
  };

  const totalCohortIdentities = cohorts.reduce((acc, c) => acc + (c.sizes[0] ?? 0), 0);
  // Average period-1 return rate across cohorts that have a period 1.
  const p1 = cohorts.filter((c) => complete(c.cohort, 1) && c.sizes.length > 1 && (c.sizes[0] ?? 0) > 0);
  const p1Rate = p1.length > 0 ? p1.reduce((acc, c) => acc + c.sizes[1] / c.sizes[0], 0) / p1.length : 0;

  return (
    <div className="page fade-in" style={{ maxWidth: 1100 }}>
      <div className="row between" style={{ alignItems: "flex-end", marginBottom: 16 }}>
        <div>
          <div className="eyebrow">
            Retention · {singleTenant ? tenantName(sp.tenant) : "select a tenant"}
          </div>
          <h1 className="page-h1">Cohort retention</h1>
          <p className="page-lede">
            Identities bucketed by the period of their first <code>{cohortEvent || "cohort"}</code> event;
            each cell is the share still active <em>n</em> periods later. Counts only — no raw events transit
            here. {days}-day lookback. A dash means the period has not ended.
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
            returnEvent={chosenReturn}
            granularity={granularity}
            periods={periods}
            suggestions={suggestions}
          />

          {failed && <p role="alert">Event suggestions unavailable. Enter the event name manually.</p>}
          <nav className="site-nav">
            {[28, 90].map((d) => {
              const params = new URLSearchParams({
                role: sp.role,
                tenant: sp.tenant,
                win: sp.win,
                rcohort: cohortEvent,
                rreturn: chosenReturn,
                rgran: granularity,
                rperiods: String(periods),
                lookback: String(d),
              });
              return (
                <a key={d} href={"/retention?" + params}>
                  {d} days
                </a>
              );
            })}
          </nav>
          {days === 28 && one(raw.lookback) === "90" && (
            <p role="alert">The 90-day query failed. Showing the 28-day query instead.</p>
          )}
          {seeded ? (
            <p className="muted" style={{ fontSize: 12, margin: "0 0 14px" }}>
              Showing repeat activity for the site goal. Change the cohort event above to build your own.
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
                  value={p1.length ? (p1Rate * 100).toFixed(1) : "—"}
                  unit={p1.length ? "%" : ""}
                  accent={p1Rate < 0.1 ? "var(--c-terracotta)" : "var(--ok)"}
                  sub={<span className="muted">avg across cohorts</span>}
                />
              </div>

              <div className="panel">
                <div className="panel-head">
                  <span className="panel-title">
                    {cohortEvent} → {chosenReturn === "any" ? "any activity" : chosenReturn}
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
                hint="No identified participants in the selected lookback. Try a different event."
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
                    : "Enter a meaningful action to measure repeat visits."
                }
              />
            </div>
          ) : (
            <div className="panel panel-pad">
              <EmptyState
                glyph="empty"
                title="Retention query failed"
                hint="Try a different event or fewer periods."
              />
            </div>
          )}
        </>
      )}
    </div>
  );
}

import { isAction } from "@/lib/sites";
import { goalFor } from "@/lib/siteGoals";
import { EmptyState } from "@/app/components/charts";
import { FunnelControls } from "@/app/components/FunnelControls";
import { StatTile } from "@/app/components/screen-bits";
import { nf, nfShort, resolveScope, tenantName, windowLabel } from "@/lib/enums";
import { aggregateEnvelopes, funnel, type Scope } from "@/lib/s10";

export const dynamic = "force-dynamic";

type SearchParams = Promise<Record<string, string | string[] | undefined>>;

const WINDOW_CHOICES = [1, 24, 168, 720];

function one(v: string | string[] | undefined): string | undefined {
  return Array.isArray(v) ? v[0] : v;
}

/** Parse the page-local `fsteps` (comma list) and `fwin` (hours) params. */
function parseFunnelParams(raw: Record<string, string | string[] | undefined>): {
  steps: string[];
  windowHours: number;
} {
  const steps = (one(raw.fsteps) ?? "")
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean)
    .slice(0, 8);
  const w = Number(one(raw.fwin));
  const windowHours = WINDOW_CHOICES.includes(w) ? w : 24;
  return { steps, windowHours };
}

function pct(n: number): string {
  return `${(n * 100).toFixed(n >= 0.1 || n === 0 ? 1 : 2)}%`;
}

export default async function FunnelPage({ searchParams }: { searchParams: SearchParams }) {
  const raw = await searchParams;
  const sp = await resolveScope(raw);
  const scope: Scope = { role: sp.role, tenant: sp.tenant, includeSelf: sp.includeSelf };
  const winLabel = windowLabel(sp.win);
  const range = { fromMs: sp.fromMs, toMs: sp.toMs };

  // The funnel store runs within one tenant. Operators default to the "all"
  // scope, which has no single-tenant path — prompt them to pin a tenant.
  const singleTenant = sp.tenant && sp.tenant !== "all";

  // Distinct event names for this tenant power the step datalist. Reuse the RBAC
  // aggregate path (group_by name) rather than the legacy dimensions endpoint.
  let failed = false;
  const suggestions = singleTenant
    ? (
        await aggregateEnvelopes(
          { ...range, kind: "event", reportOnly: true, limit: 100 },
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

  const { windowHours } = parseFunnelParams(raw);
  let { steps } = parseFunnelParams(raw);
  const goal = singleTenant ? await goalFor(sp.tenant) : "";
  const startEvent = ["site_access_verified", "navigation.viewed", "session_start", "page_view"].find(
    (name) => name !== goal && suggestions.includes(name),
  );
  const seeded = !steps.length && !!goal && !!startEvent;
  if (seeded) steps = [startEvent!, goal];

  const result =
    singleTenant && steps.length >= 2
      ? await funnel({ steps, windowHours, ...range }, scope).catch(() => null)
      : null;

  const start = result?.steps[0]?.count ?? 0;
  const end = result?.steps[result.steps.length - 1]?.count ?? 0;
  const overall = start > 0 ? end / start : 0;

  return (
    <div className="page fade-in" style={{ maxWidth: 980 }}>
      <div className="row between" style={{ alignItems: "flex-end", marginBottom: 16 }}>
        <div>
          <div className="eyebrow">Funnel · {singleTenant ? tenantName(sp.tenant) : "select a tenant"}</div>
          <h1 className="page-h1">Conversion funnel</h1>
          <p className="page-lede">
            Distinct identities reaching each ordered event, where every step must follow the previous within
            the conversion window. Use Views to save this journey for the selected site.
          </p>
        </div>
        {result ? (
          <span className="chip" style={{ ["--chip-c" as string]: "var(--ok)" }}>
            <span className="chip-dot" />
            live · {winLabel}
          </span>
        ) : null}
      </div>

      {!singleTenant ? (
        <div className="panel panel-pad">
          <EmptyState
            glyph="filter"
            title="Pick a tenant to build a funnel"
            hint="A funnel is scoped to one tenant. Choose a tenant in the top bar (operators default to all tenants)."
          />
        </div>
      ) : (
        <>
          <FunnelControls steps={steps} windowHours={windowHours} suggestions={suggestions} />

          {failed && <p role="alert">Event suggestions unavailable. Enter steps manually.</p>}
          {seeded ? (
            <p className="muted" style={{ fontSize: 12, margin: "0 0 14px" }}>
              Suggested journey from a recorded entry event to your site goal. Edit the steps above to build
              your own.
            </p>
          ) : null}

          {result && result.steps.length >= 2 ? (
            <>
              <div className="grid" style={{ gridTemplateColumns: "repeat(3, 1fr)", marginBottom: 14 }}>
                <StatTile
                  label="Entered funnel"
                  icon="user"
                  value={nfShort(start)}
                  accent="var(--c-iris)"
                  sub={<span className="muted">{result.steps[0].name}</span>}
                />
                <StatTile
                  label="Completed"
                  icon="check"
                  value={nfShort(end)}
                  sub={<span className="muted">{result.steps[result.steps.length - 1].name}</span>}
                />
                <StatTile
                  label="Overall conversion"
                  icon="funnel"
                  value={pct(overall)}
                  accent={overall < 0.1 ? "var(--c-terracotta)" : "var(--ok)"}
                  sub={
                    <span className="muted">
                      within{" "}
                      {result.windowHours >= 24 ? `${result.windowHours / 24}d` : `${result.windowHours}h`}
                    </span>
                  }
                />
              </div>

              <div className="panel">
                <div className="panel-head">
                  <span className="panel-title">Steps</span>
                  <div className="spacer" />
                  <span className="muted" style={{ fontSize: 11 }}>
                    {result.steps.length} steps · % of start · drop-off
                  </span>
                </div>
                <div className="panel-pad">
                  {result.steps.map((s, i) => {
                    const widthPct = start > 0 ? (s.count / start) * 100 : 0;
                    const dropped = i > 0 ? 1 - s.pct_of_prev : 0;
                    return (
                      <div key={`${s.name}-${i}`} className="funnel-step">
                        <div className="funnel-step-head">
                          <span className="funnel-step-num">{i + 1}</span>
                          <span className="funnel-step-name">{s.name}</span>
                          <span className="funnel-step-count">{nf(s.count)}</span>
                        </div>
                        <div className="funnel-track">
                          <div className="funnel-fill" style={{ width: `${widthPct}%` }} />
                        </div>
                        <div className="funnel-step-meta">
                          <span>{pct(s.pct_of_start)} of start</span>
                          {i > 0 ? (
                            <>
                              <span>{pct(s.pct_of_prev)} of previous</span>
                              {dropped > 0 ? <span className="drop">−{pct(dropped)} drop-off</span> : null}
                            </>
                          ) : null}
                        </div>
                      </div>
                    );
                  })}
                </div>
              </div>
            </>
          ) : result ? (
            <div className="panel panel-pad">
              <EmptyState
                glyph="empty"
                title="No identities entered this funnel"
                hint="No identities matched the first step in this window, so there is nothing to convert. Try a wider window or different events."
              />
            </div>
          ) : steps.length < 2 ? (
            <div className="panel panel-pad">
              <EmptyState
                glyph="filter"
                title="Add at least two steps"
                hint={
                  suggestions.length
                    ? "Pick two or more event names above to build a funnel."
                    : "Choose an entry action and your intended outcome."
                }
              />
            </div>
          ) : (
            <div className="panel panel-pad">
              <EmptyState
                glyph="empty"
                title="Funnel query failed"
                hint="Try a narrower step list or window."
              />
            </div>
          )}
        </>
      )}
    </div>
  );
}

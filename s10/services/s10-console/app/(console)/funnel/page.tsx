import { journey, points } from "@/lib/journeys";
import { isAction, prior } from "@/lib/sites";
import { goalFor } from "@/lib/siteGoals";
import { EmptyState } from "@/app/components/charts";
import { FunnelControls } from "@/app/components/FunnelControls";
import { StatTile } from "@/app/components/screen-bits";
import { nf, nfShort, resolveScope, tenantName, windowLabel } from "@/lib/enums";
import { breakdown, funnel, type Scope } from "@/lib/s10";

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

  const { windowHours, steps: selected } = parseFunnelParams(raw);
  const previous = prior(sp);
  let failed = false;
  const options = async (kind: "page" | "event") => {
    if (!singleTenant) return [];
    try {
      const rows = await breakdown(
        { ...range, kind, dim: kind === "page" ? "page_path" : "name", measure: "uniques", limit: 100 },
        scope,
      );
      return rows
        .filter(
          ({ count, key }) =>
            count > 0 &&
            !key.includes(",") &&
            (kind === "page" ? key.startsWith("/") : isAction(key) && !key.startsWith("page:/")),
        )
        .map(({ key }) => (kind === "page" ? "page:" + key : key));
    } catch {
      failed = true;
      return [];
    }
  };
  const [pages, events, goal] = await Promise.all([
    options("page"),
    options("event"),
    singleTenant ? goalFor(sp.tenant) : "",
  ]);
  const suggestions = [...pages, ...events];
  const first =
    pages.find((p) => !/^page:\/(verify|robots\.txt|sitemap)/i.test(p)) ??
    events.find((e) => e !== goal && ["site_access_verified", "session_start", "page_view"].includes(e));
  const seeded = !selected.length && !!first && !!goal && events.includes(goal);
  const steps = seeded ? [first!, goal] : selected;
  const run = (fromMs: number, toMs: number) =>
    singleTenant && steps.length >= 2
      ? funnel({ steps, windowHours, fromMs, toMs }, scope).catch(() => null)
      : null;
  const [result, before] = await Promise.all([
    run(sp.fromMs, sp.toMs),
    run(previous.fromMs, previous.toMs),
  ]);
  const { entered: start, completed: end, rate, loss } = journey(result);
  const priorRate = journey(before).rate;
  const overall = rate == null ? "—" : pct(rate);
  const comparison = !before
    ? "Prior report unavailable"
    : priorRate == null
      ? "No prior entrants"
      : points(rate, priorRate) + " vs " + pct(priorRate) + " prior";

  return (
    <div className="page fade-in" style={{ maxWidth: 980 }}>
      <div className="row between" style={{ alignItems: "flex-end", marginBottom: 16 }}>
        <div>
          <div className="eyebrow">Funnel · {singleTenant ? tenantName(sp.tenant) : "select a tenant"}</div>
          <h1 className="page-h1">Conversion funnel</h1>
          <p className="page-lede">
            Distinct visitor IDs following these steps within {windowHours} hours of entry. Compared with
            the preceding {winLabel}.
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
          <details key={steps.join(",") + windowHours} open={!result || !start} className="funnel-editor">
            <summary>
              Edit steps · {windowHours} hours {seeded ? "· Suggested journey" : ""}
            </summary>
            <p>
              Choose a recorded page or action. Use page:/pricing for an exact path. Suggestions require a
              visitor ID. Save the journey with Views.
            </p>
            <FunnelControls steps={steps} windowHours={windowHours} suggestions={suggestions} />
          </details>
          {failed && <p role="alert">Some suggestions are unavailable. Enter steps manually.</p>}
          {result && start > 0 && result.steps.length >= 2 ? (
            <>
              <div className="journey-stats">
                <StatTile
                  label="Completed"
                  icon="check"
                  value={nfShort(end) + " / " + nfShort(start)}
                  sub={<span className="muted">of entering IDs</span>}
                />
                <StatTile
                  label="Conversion"
                  icon="funnel"
                  value={overall}
                  sub={<span className="muted">{comparison}</span>}
                />
                <StatTile
                  label="Largest step loss"
                  icon="user"
                  value={loss ? nf(loss.count) + " · " + pct(loss.rate) : "None"}
                  sub={
                    <span className="muted">
                      {loss ? loss.from + " → " + loss.to : "All entrants completed"}
                    </span>
                  }
                />
              </div>

              <div className="panel">
                <div className="panel-head">
                  <span className="panel-title">Steps</span>
                  <div className="spacer" />
                  <span className="muted" style={{ fontSize: 11 }}>
                    {result.steps.length} steps · visitor IDs
                  </span>
                </div>
                <div className="panel-pad">
                  {result.steps.map((s, i) => {
                    const widthPct = start > 0 ? (s.count / start) * 100 : 0;
                    const lost = i > 0 ? result.steps[i - 1].count - s.count : 0;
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
                          {lost > 0 && (
                            <span className="drop">
                              {nf(lost)} lost · {pct(1 - s.pct_of_prev)} of previous
                            </span>
                          )}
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
                title="No eligible IDs"
                hint="No records with visitor IDs matched the first step. Check ID coverage, the path and the date range before interpreting conversion."
              />
            </div>
          ) : steps.length < 2 ? (
            <div className="panel panel-pad">
              <EmptyState
                glyph="filter"
                title={!failed && !suggestions.length ? "No eligible IDs" : "Add at least two steps"}
                hint={
                  suggestions.length
                    ? "Pick two or more pages or actions above to build a funnel."
                    : "No identified steps to suggest. Check ID coverage or enter a journey manually."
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

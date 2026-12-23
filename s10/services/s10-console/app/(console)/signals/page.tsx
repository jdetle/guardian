import { domainOf, pathOf, navigationLabel, historicalPath } from "@/lib/sites";
import { ErrorState } from "@/app/components/charts";
import { SignalsExplorer } from "@/app/components/SignalsExplorer";
import { attributeFiltersForCorrelation, readCorrelation } from "@/lib/correlation";
import { resolveScope, windowLabel } from "@/lib/enums";
import { queryEnvelopes, type EnvelopeRow, type Scope } from "@/lib/s10";

export const dynamic = "force-dynamic";

type SearchParams = Promise<Record<string, string | string[] | undefined>>;

function one(v: string | string[] | undefined): string | undefined {
  return Array.isArray(v) ? v[0] : v;
}

export default async function SignalsPage({ searchParams }: { searchParams: SearchParams }) {
  const raw = await searchParams;
  const sp = await resolveScope(raw);
  const corr = readCorrelation(raw);
  const scope: Scope = { role: sp.role, tenant: sp.tenant, includeSelf: sp.includeSelf };
  const redacted = sp.role === "viewer" || sp.role === "query_key";
  const beta = one(raw.beta) === "1";
  const attrFilters = attributeFiltersForCorrelation(corr);

  let rows: EnvelopeRow[] = [];
  let error: string | null = null;
  try {
    rows = await queryEnvelopes(
      {
        fromMs: sp.fromMs,
        toMs: sp.toMs,
        kind: one(raw.kind),
        name: one(raw.name),
        limit: 500,
        order: "newest",
        attributeFilters: attrFilters,
      },
      scope,
    );
    if (!redacted && sp.tenant === "agentdds" && one(raw.history) === "1" && one(raw.kind) === "page") {
      const earlier = await queryEnvelopes(
        { fromMs: sp.fromMs, toMs: sp.toMs, kind: "event", name: "navigation.viewed",
          limit: 500, order: "newest", attributeFilters: attrFilters },
        scope,
      );
      rows = rows.concat(earlier.filter((r) => historicalPath(sp.tenant, r.envelope)))
        .sort((a, b) => b.ingested_at_ms - a.ingested_at_ms).slice(0, 500);
    }
  } catch (e) {
    error = e instanceof Error ? e.message : String(e);
  }

  if (error) {
    return (
      <div className="page fade-in">
        <div className="row between" style={{ alignItems: "flex-end", marginBottom: 16 }}>
          <div>
            <div className="eyebrow">Explore</div>
            <h1 className="page-h1">Signals Explorer</h1>
          </div>
        </div>
        <div className="panel">
          <ErrorState message={error} />
        </div>
      </div>
    );
  }

  const path = one(raw.path),
    domain = one(raw.domain),
    screen = one(raw.screen),
    size = rows.length;
  if (!redacted && (path || domain || screen)) {
    rows = rows.filter((row) => {
      const e = row.envelope;
      const c = e?.context as Record<string, string> | undefined;
      const attrs = e?.attributes as Record<string, string> | undefined;
      const actual = historicalPath(sp.tenant, e) ?? pathOf(String(c?.pathname || c?.current_url || attrs?.pathname || e?.name || ""));
      const ref = domainOf(String(c?.referrer || ""));
      return (
        (!path || path === actual) &&
        (!screen || screen === navigationLabel(attrs)) &&
        (!domain || domain === ref || (domain === "Internal" && ref === domainOf(c?.current_url || "")))
      );
    });
  }
  return (
    <>
      {!redacted && (path || domain || screen) && (
        <p className="panel panel-pad">
          {rows.length} matches for {path || domain || screen} in the newest {size} records. Older matches may
          exist.{" "}
          <a href={"/analytics?" + new URLSearchParams({ tenant: sp.tenant, role: sp.role, win: sp.win })}>
            Return to site report
          </a>
        </p>
      )}
      <SignalsExplorer
        rows={rows}
        redacted={redacted}
        winLabel={windowLabel(sp.win)}
        scope={scope}
        win={sp.win}
        beta={beta}
        correlation={corr}
      />
    </>
  );
}

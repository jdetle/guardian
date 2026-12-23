import { flagMetrics } from "@/lib/flagMetrics";
import { nf } from "@/lib/enums";
import type { Scope } from "@/lib/s10";
import { StatTile } from "./screen-bits";

const percent = (rate: number) => (100 * rate).toFixed(1) + "%";

export async function FlagMetrics({ scope, range }: {
  scope: Scope;
  range: { fromMs: number; toMs: number };
}) {
  const m = await flagMetrics(range, scope).catch(() => "error" as const);
  if (!m) return null;
  if (m === "error") return <p role="alert">Feature flag counters are unavailable for this window.</p>;
  return (
    <section aria-label="Feature flag cache" style={{ marginBottom: 20 }}>
      <div className="row between" style={{ marginBottom: 8 }}>
        <h2 className="panel-title">Feature flag cache</h2>
        <span className="muted">{nf(m.summaries)} five-minute {m.summaries === 1 ? "summary" : "summaries"}</span>
      </div>
      <div className="grid" style={{ gridTemplateColumns: "repeat(auto-fit, minmax(210px, 1fr))" }}>
        <StatTile label="Flag evaluations" value={nf(m.evaluations)}
          sub={nf(m.local_hits) + " served from local memory"} />
        <StatTile label="Redis hit rate" value={m.hitRate == null ? "—" : percent(m.hitRate)}
          sub={m.probes ? nf(m.redis_hits) + " hits · " + nf(m.redis_misses) + " misses" : "No completed Redis probes"} />
        <StatTile label="Evaluations requiring DB" value={nf(m.db_evaluations)}
          sub={percent(m.dbShare) + " of evaluations"} />
        <StatTile label="DB lookups" value={nf(m.db_lookups)}
          sub={nf(m.fresh_lookups) + " forced fresh reads"} />
      </div>
      <p className="muted" style={{ fontSize: 12, marginTop: 8 }}>
        One database lookup can serve several evaluations. The Redis rate excludes local reads, bypasses and errors.
        {" "}{nf(m.redis_errors)} Redis errors. Only summaries received in this window are counted.
      </p>
    </section>
  );
}

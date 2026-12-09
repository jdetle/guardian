import { Chip } from "@/app/components/chips";
import { EmptyState } from "@/app/components/charts";
import { rollupSourceIngest } from "@/lib/ingestHealth";
import { nf } from "@/lib/enums";
import { queryEnvelopes, type Scope } from "@/lib/s10";

/** Per-source ingest counters from dogfood metric envelopes (`_internal` tenant). */
export async function SourceIngestPanel({
  scope,
  fromMs,
  toMs,
}: {
  scope: Scope;
  fromMs: number;
  toMs: number;
}) {
  let rows = await queryEnvelopes(
    {
      tenantId: "_internal",
      kind: "metric",
      name: "source.ingest_events_total",
      fromMs,
      toMs,
      limit: 200,
      order: "newest",
    },
    scope,
  ).catch(() => []);

  const rolled = rollupSourceIngest(rows);
  if (!rolled.length) {
    return (
      <div className="panel" style={{ marginBottom: 14 }}>
        <div className="panel-head">
          <span className="panel-title">Source ingest</span>
        </div>
        <div className="panel-pad">
          <EmptyState
            glyph="empty"
            title="No source.ingest_events_total in window"
            hint="Adapters emit this metric into tenant _internal when forwarding is live."
          />
        </div>
      </div>
    );
  }

  const bySource = new Map<string, { ok: number; other: number }>();
  for (const r of rolled) {
    const cur = bySource.get(r.source) ?? { ok: 0, other: 0 };
    if (r.status === "ok" || r.status === "success") cur.ok += r.total;
    else cur.other += r.total;
    bySource.set(r.source, cur);
  }

  return (
    <div className="panel" style={{ marginBottom: 14 }}>
      <div className="panel-head">
        <span className="panel-title">Source ingest</span>
        <span className="muted" style={{ fontSize: 11 }}>
          `source.ingest_events_total` · _internal
        </span>
      </div>
      <div className="panel-pad">
        <div className="grid" style={{ gridTemplateColumns: "repeat(auto-fill, minmax(140px, 1fr))", gap: 10 }}>
          {[...bySource.entries()].map(([source, counts]) => {
            const degraded = counts.other > 0;
            return (
              <div key={source} className="ingest-tile">
                <Chip type="source" value={source} size="sm" />
                <div className="ingest-tile-stat">
                  <span className={degraded ? "warn" : "ok"}>{nf(counts.ok)}</span>
                  {counts.other > 0 ? (
                    <span className="muted" style={{ fontSize: 10 }}>
                      +{nf(counts.other)} non-ok
                    </span>
                  ) : null}
                </div>
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
}

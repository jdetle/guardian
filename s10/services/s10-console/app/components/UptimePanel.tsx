// Uptime panel for /alerts: availability % and latency per synthetic check
// over the page window, from `uptime.check` events under the `_platform`
// tenant (sampled every sentinel cycle). Server-rendered — data arrives as
// props from the page's metrics-aggregate fetches.

import { EmptyState } from "@/app/components/charts";
import { nf } from "@/lib/enums";

export type UptimeCheckRow = {
  check: string;
  /** mean of measurements.ok over the window (0..1). */
  availability: number;
  /** sample count in the window. */
  samples: number;
  avgLatencyMs: number | null;
  p95LatencyMs: number | null;
};

export function UptimePanel({ rows }: { rows: UptimeCheckRow[] }) {
  return (
    <div className="panel" style={{ marginBottom: 14 }}>
      <div className="panel-head">
        <span className="panel-title">Uptime</span>
        <div className="spacer" />
        <span className="muted" style={{ fontSize: 11 }}>
          synthetic checks · sampled every 5 min
        </span>
      </div>
      <div className="panel-pad">
        {rows.length === 0 ? (
          <EmptyState
            glyph="globe"
            title="No uptime samples yet"
            hint="The s10-sentinel job emits uptime.check events for the targets in alerts/uptime.yaml."
          />
        ) : (
          <table className="tbl">
            <thead>
              <tr>
                <th style={{ width: 80 }}>status</th>
                <th>check</th>
                <th style={{ width: 130 }}>availability</th>
                <th style={{ width: 110 }}>samples</th>
                <th style={{ width: 110 }}>avg latency</th>
                <th style={{ width: 110 }}>p95 latency</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((r) => {
                const up = r.availability >= 0.99;
                return (
                  <tr key={r.check}>
                    <td>
                      <span
                        className="chip sm"
                        style={{ ["--chip-c" as string]: up ? "var(--ok)" : "var(--c-clay)" }}
                      >
                        <span className="chip-dot" /> {up ? "up" : "degraded"}
                      </span>
                    </td>
                    <td className="mono" style={{ fontSize: 12 }}>
                      {r.check}
                    </td>
                    <td className="mono" style={{ fontSize: 12 }}>
                      {(r.availability * 100).toFixed(r.availability >= 0.999 ? 1 : 2)}%
                    </td>
                    <td className="mono muted" style={{ fontSize: 12 }}>
                      {nf(r.samples)}
                    </td>
                    <td className="mono muted" style={{ fontSize: 12 }}>
                      {r.avgLatencyMs == null ? "—" : `${nf(Math.round(r.avgLatencyMs))}ms`}
                    </td>
                    <td className="mono muted" style={{ fontSize: 12 }}>
                      {r.p95LatencyMs == null ? "—" : `${nf(Math.round(r.p95LatencyMs))}ms`}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>
    </div>
  );
}

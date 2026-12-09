"use client";

/* ============================================================================
   <AskReport /> — renders the summary + chart_spec returned by askSonnet.
   Sits inline in the SignalsExplorer Ask panel. `semiotic_*` chart kinds are
   delegated to <SemioticChart> (beta only — Sonnet only picks them when
   beta=true).
   ============================================================================ */

import { AreaChart, BarChart, DataTable, EmptyState, StatBig } from "@/app/components/charts";
import { Icon } from "@/app/components/Icon";
import { SemioticChart } from "@/app/components/SemioticChart";
import type { ChartSpec, ToolCall } from "@/app/(console)/signals/tools";

type SeriesPoint = { t: number; [k: string]: number };

function ChartFromSpec({ spec }: { spec: ChartSpec | null }) {
  if (!spec) return null;
  switch (spec.kind) {
    case "area":
    case "line": {
      // ChartSpec for area/line uses { series: [{key,label,color?}], points: [{t,...}] }
      const series = spec.series.map((s, i) => ({
        key: s.key,
        label: s.label,
        c: s.color || (["var(--c-mustard)", "var(--c-slate)", "var(--c-iris)", "var(--c-clay)"][i] ?? "var(--c-mustard)"),
      }));
      const visible: Record<string, boolean> = {};
      for (const s of series) visible[s.key] = true;
      const data = spec.points as unknown as SeriesPoint[];
      if (!Array.isArray(data) || data.length === 0) {
        return <EmptyState title="No data in this window" glyph="empty" />;
      }
      return (
        <AreaChart
          data={data}
          series={series}
          visible={visible}
          height={240}
          mode={spec.kind === "area" ? "area" : "line"}
        />
      );
    }
    case "bar": {
      if (!spec.bars || spec.bars.length === 0) {
        return <EmptyState title="No data in this window" glyph="empty" />;
      }
      return (
        <BarChart
          data={spec.bars.map((b) => ({ key: b.key, count: b.count, c: b.color }))}
        />
      );
    }
    case "stat": {
      return <StatBig value={spec.value ?? 0} unit={spec.unit} label={spec.label} />;
    }
    case "table": {
      if (!spec.rows || spec.rows.length === 0) {
        return <EmptyState title="No rows in this window" glyph="empty" />;
      }
      return (
        <DataTable
          data={{
            cols: spec.columns,
            rows: spec.rows.map((r) => r.map((c) => (c == null ? "" : c))) as (string | number)[][],
          }}
        />
      );
    }
    case "semiotic_xy":
    case "semiotic_ordinal":
    case "semiotic_network":
    case "semiotic_sankey":
    case "semiotic_heatmap":
    case "semiotic_scatter":
    case "semiotic_violin":
    case "semiotic_treemap":
      return <SemioticChart spec={spec} />;
  }
}

export function AskReport({
  report,
  beta,
  onRetry,
}: {
  report: { summary: string; chart_spec: ChartSpec | null; trace: ToolCall[] };
  beta: boolean;
  onRetry?: () => void;
}) {
  const rejected = report.summary.startsWith("Ask was rejected:");
  return (
    <div className="ask-report" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
      <div style={{ display: "flex", alignItems: "flex-start", gap: 12 }}>
        <span
          className="chip sm"
          style={{
            ["--chip-c" as string]: rejected ? "var(--c-clay)" : "var(--c-iris)",
            flex: "0 0 auto",
          }}
        >
          <span className="chip-dot" />
          {rejected ? "rejected" : "summary"}
        </span>
        <div style={{ flex: 1, whiteSpace: "pre-wrap", lineHeight: 1.5 }}>{report.summary}</div>
        {onRetry ? (
          <button className="ctl" onClick={onRetry} title="Ask again">
            <Icon name="refresh" size={12} /> retry
          </button>
        ) : null}
      </div>

      {report.chart_spec ? (
        <div className="panel" style={{ overflow: "hidden" }}>
          <div className="panel-head">
            <span className="panel-title">Auto-selected · {report.chart_spec.kind}</span>
            {beta && report.chart_spec.kind.startsWith("semiotic_") ? (
              <span className="chip sm" style={{ ["--chip-c" as string]: "var(--c-mustard)" }}>
                <Icon name="info" size={10} /> beta
              </span>
            ) : null}
            <div className="spacer" />
          </div>
          <div className="panel-pad">
            <ChartFromSpec spec={report.chart_spec} />
          </div>
        </div>
      ) : null}

      {report.trace.length > 0 ? (
        <details>
          <summary className="muted" style={{ fontSize: 11, cursor: "pointer" }}>
            tool trace · {report.trace.length} call{report.trace.length === 1 ? "" : "s"}
          </summary>
          <table className="tbl" style={{ marginTop: 6 }}>
            <thead>
              <tr>
                <th>tool</th>
                <th>input</th>
                <th>preview</th>
                <th className="num">ms</th>
              </tr>
            </thead>
            <tbody>
              {report.trace.map((t, i) => (
                <tr key={i}>
                  <td className="mono" style={{ fontSize: 11 }}>{t.name}</td>
                  <td className="mono muted" style={{ fontSize: 10.5, maxWidth: 260, wordBreak: "break-all" }}>
                    {JSON.stringify(t.input).slice(0, 160)}
                  </td>
                  <td className="mono muted" style={{ fontSize: 10.5, maxWidth: 360, wordBreak: "break-all" }}>
                    {t.result_preview}
                  </td>
                  <td className="num">{t.ms}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </details>
      ) : null}
    </div>
  );
}

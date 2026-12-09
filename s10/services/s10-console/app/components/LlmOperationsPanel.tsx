import { EmptyState } from "@/app/components/charts";
import { nf } from "@/lib/enums";
import { LLM_OPERATION_DIMS, type LlmOperationDim, type LlmOperationMetrics, type LlmOperationReport } from "@/lib/s10";

const percent = (value: number | null) => value === null ? "—" : `${(value * 100).toFixed(1)}%`;
const latency = (value: number | null, samples: number) =>
  value === null ? "—" : `${nf(Math.round(value))} ms (${nf(samples)})`;
const count = (value: number, label: string) => `${nf(value)} ${label}${value === 1 ? "" : "s"}`;
const usd = (value: number | null) => value === null ? "—" : `$${value.toFixed(4)}`;

function MetricsCells({ metrics: m }: { metrics: LlmOperationMetrics }) {
  return (
    <>
      <td>{nf(m.completed)}/{nf(m.operations)} ({percent(m.completion_rate)})</td>
      <td>{nf(m.attempts)}</td>
      <td>{nf(m.recovered)}/{nf(m.retry_operations)} ({percent(m.retry_recovery_rate)})</td>
      <td>{latency(m.first_output_avg_ms, m.first_output_samples)}</td>
      <td>{latency(m.end_to_end_avg_ms, m.end_to_end_samples)}</td>
      <td>{usd(m.known_cost_per_completed_usd)}</td>
      <td>{usd(m.measured_cost_usd)} ({nf(m.measured_attempts)})</td>
      <td>{usd(m.estimated_cost_usd)} ({nf(m.estimated_attempts)})</td>
      <td>{count(m.operations_with_unknown_cost, "operation")} · {count(m.unknown_cost_attempts, "attempt")}</td>
      <td>{count(m.attempts_missing_usage, "attempt")}</td>
    </>
  );
}

export function LlmOperationsPanel({
  report, groupBy, baseQs, tab,
}: {
  report: LlmOperationReport | null;
  groupBy: LlmOperationDim;
  baseQs: string;
  tab: "overview" | "generations";
}) {
  const dimensionHref = (dim: LlmOperationDim) => {
    const params = new URLSearchParams(baseQs);
    params.set("og", dim);
    if (tab === "generations") params.set("tab", tab);
    return `/llm?${params}`;
  };
  const traceHref = (tenant: string, traceId: string) => {
    const params = new URLSearchParams(baseQs);
    params.set("tenant", tenant);
    params.set("trace", traceId);
    return `/bug?${params}`;
  };
  return (
    <section className="panel" style={{ marginBottom: 14 }} aria-labelledby="llm-operations-title">
      <div className="panel-head">
        <h2 id="llm-operations-title" className="panel-title">AI operations</h2>
        <div className="spacer" />
        <nav aria-label="Break down AI operations by" className="row" style={{ gap: 6, flexWrap: "wrap" }}>
          {LLM_OPERATION_DIMS.map((dim) => (
            <a key={dim} className={`ctl${groupBy === dim ? " primary" : ""}`}
              aria-current={groupBy === dim ? "page" : undefined} href={dimensionHref(dim)}>{dim}</a>
          ))}
        </nav>
      </div>
      <div className="panel-pad">
        {report?.totals.operations ? (
          <>
            <p className="muted">
              Metrics cover operation and attempt spans received in this window. Each operation is grouped by
              its latest observed attempt when available. Latency averages show sample counts. Cost per completion includes known
              spend on all attempts in the cohort and is partial when costs are unknown.
            </p>
            <div style={{ overflowX: "auto" }} role="region" aria-label="AI operation metrics" tabIndex={0}>
              <table className="tbl" style={{ width: "100%", textAlign: "left" }}>
                <thead>
                  <tr>
                    {[groupBy, "Completed", "Attempts", "Recovered", "First output", "End to end",
                      "Known cost / completion", "Measured spend", "Estimated spend", "Unknown cost",
                      "Missing usage", "Sample traces"].map((heading) => <th key={heading} scope="col">{heading}</th>)}
                  </tr>
                </thead>
                <tbody>
                  <tr><th scope="row">All</th><MetricsCells metrics={report.totals} /><td>—</td></tr>
                  {report.groups.map((group) => (
                    <tr key={group.key}>
                      <th scope="row">{group.key || "(unknown)"}</th>
                      <MetricsCells metrics={group.metrics} />
                      <td>
                        {group.sample_traces.length ? group.sample_traces.map(({ tenant_id, trace_id }) => (
                          <div key={`${tenant_id}/${trace_id}`}>
                            <a href={traceHref(tenant_id, trace_id)} aria-label={`View trace ${trace_id} in ${tenant_id}`}>
                              {trace_id.slice(0, 12)}…
                            </a>
                          </div>
                        )) : "—"}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </>
        ) : (
          <EmptyState title={report ? "No AI operations in this window" : "AI operation metrics unavailable"} glyph="empty" />
        )}
      </div>
    </section>
  );
}

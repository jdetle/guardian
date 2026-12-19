import { releaseImpact } from "@/lib/release-impact";
import { fetchCorrelation, fetchLlmOperations, type AiOperationStep, type Scope } from "@/lib/s10";

const retryCase = {
  name: "Recover once after provider throttling",
  input: "Summarize this synthetic example.",
  mockedResponses: [{ status: 429 }, { status: 200, text: "Example summary" }],
  expected: { attempts: 2, outcome: "success", duplicateToolCalls: 0 },
};

export async function Investigation({ step, scope, range, requestId }: {
  step?: AiOperationStep;
  scope: Scope;
  range: { fromMs: number; toMs: number };
  requestId?: string;
}) {
  if (!step || !requestId || scope.tenant === "all") return null;
  const { service, operation, release, trace_id: trace } = step;
  const link = new URLSearchParams({
    tenant: scope.tenant, role: scope.role, tab: "generations", provider_request_id: requestId,
    from: String(range.fromMs), to: String(range.toMs),
  });
  const [report, correlation] = await Promise.all([
    service && operation ? fetchLlmOperations({ ...range, service, operation, groupBy: "release" }, scope)
      .catch(() => null) : null,
    trace && scope.role !== "viewer"
      ? fetchCorrelation({ pivot: "trace_id", id: trace, ...range }, scope).catch(() => null) : null,
  ]);
  const logs = correlation?.by_kind.log?.filter(row => row.tenant_id === scope.tenant) ?? [];
  return (
    <section className="panel" aria-label="Release investigation" style={{ marginBottom: 14 }}>
      <div className="panel-head">
        <h2 className="panel-title">Release comparison</h2>
        <a href={`/llm?${link}`}>Permalink to this investigation</a>
      </div>
      <div className="panel-pad">
        <p>{service || "Unknown service"} · {operation || "Unknown operation"} · {new Date(range.fromMs).toISOString()} to {new Date(range.toMs).toISOString()}</p>
        {!service || !operation ? <p>Instrument service and operation to compare releases.</p>
          : !report ? <p role="status">Release metrics unavailable.</p>
          : report.groups.length === 0 ? <p>No operations in this window.</p>
          : <div style={{ overflowX: "auto" }}>
            <table style={{ width: "100%", textAlign: "left", minWidth: 920 }}>
              <thead><tr>
                <th>Release</th><th>Operations</th><th>Retried</th><th>Succeeded</th>
                <th>Final failures</th><th>Unresolved</th><th>Mean first output</th>
                <th>Spend (USD)</th><th>Known cost / success</th>
              </tr></thead>
              <tbody>{report.groups.map(({ key, metrics: m }) => {
                const impact = releaseImpact(m);
                return (
                  <tr key={key}>
                    <th scope="row">{key || "Unknown"}{key && key === release ? " · selected" : ""}</th>
                    <td>{m.operations}</td>
                    <td>{m.operations ? `${(100 * m.retry_operations / m.operations).toFixed(1)}% (${m.retry_operations}/${m.operations})` : "—"}</td>
                    <td>{m.completed}</td>
                    <td>{impact.failure}</td>
                    <td>{impact.unresolved}</td>
                    <td>{m.first_output_avg_ms == null ? "—" : `${Math.round(m.first_output_avg_ms)} ms (n=${m.first_output_samples})`}</td>
                    <td>{impact.measured} measured<br />{impact.estimated} estimated</td>
                    <td>{impact.perSuccess}<br />{impact.coverage}</td>
                  </tr>
                );
              })}</tbody>
            </table>
            <p className="muted">Final failure rates exclude unresolved operations. Cost per success includes known spend on retries and failed operations. Unpriced attempts are excluded.</p>
            {report.groups.length < 2 && <p>Only one release in this window.</p>}
          </div>}
        <h3>Correlated logs</h3>
        {!trace ? <p>No trace recorded.</p> : scope.role === "viewer" ? <p>Logs require tenant admin access.</p>
          : !correlation ? <p role="status">Logs unavailable.</p>
          : logs.length ? <ul>{logs.slice(0, 10).map((row, i) =>
            <li key={row.signal_id ?? i}>{new Date(row.ingested_at_ms).toISOString()} · {typeof row.envelope?.name === "string" ? row.envelope.name : "Log event"}</li>
          )}</ul> : <p>No matching logs in the returned trace window.</p>}
        {trace && scope.role !== "viewer" && <a href={`/bug?${new URLSearchParams({ tenant: scope.tenant, role: scope.role, trace,
          from: String(range.fromMs), to: String(range.toMs) })}`}>Open trace</a>}
        {step.http_status === 429 && <details style={{ marginTop: 16 }}>
          <summary>Review synthetic retry case</summary>
          <p>Only mocked responses. No production text, IDs or credentials are included.</p>
          <pre style={{ overflowX: "auto" }}>{JSON.stringify(retryCase, null, 2)}</pre>
          <a download="retry-case.json" href={`data:application/json;charset=utf-8,${encodeURIComponent(JSON.stringify(retryCase, null, 2))}`}>Download synthetic case</a>
        </details>}
      </div>
    </section>
  );
}

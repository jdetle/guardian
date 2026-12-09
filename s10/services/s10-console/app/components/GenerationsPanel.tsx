// Langfuse-style generations log: one row per ai.generation span, expandable
// to the scrubbed prompt/completion text. Server-rendered — rows expand with
// native <details> (same idiom as the log-signals reader), so no client state.

import { EmptyState } from "@/app/components/charts";
import { nf } from "@/lib/enums";
import type { GenerationRecord } from "@/lib/s10";

function usd(n: number): string {
  return `$${n.toFixed(n < 1 ? 4 : 2)}`;
}

function fmtTime(ms: number): string {
  return new Date(ms).toISOString().replace("T", " ").slice(0, 19);
}

const PRE_STYLE: React.CSSProperties = {
  whiteSpace: "pre-wrap",
  wordBreak: "break-word",
  fontSize: 12,
  background: "var(--panel-2, rgba(0,0,0,0.15))",
  borderRadius: 6,
  padding: "8px 10px",
  margin: "4px 0 0",
  maxHeight: 320,
  overflow: "auto",
};

export function GenerationsPanel({
  rows,
  baseQs,
  selected,
}: {
  rows: GenerationRecord[];
  /** Current scope query string, preserved on the trace drill-in link. */
  baseQs: string;
  selected?: string;
}) {
  if (!rows.length) {
    return (
      <div className="panel">
        <div className="panel-pad">
          <EmptyState
            title="No ai.generation spans in this window"
            hint="Emitters send kind=span, name=ai.generation with ai.* attributes and token measurements."
            glyph="empty"
          />
        </div>
      </div>
    );
  }

  return (
    <div className="panel">
      <div className="panel-head">
        <span className="panel-title">Generations</span>
        <div className="spacer" />
        <span className="muted" style={{ fontSize: 11 }}>
          {rows.length} rows · text scrubbed at ingest, hidden for viewers
        </span>
      </div>
      <div className="panel-pad" style={{ display: "flex", flexDirection: "column", gap: 6 }}>
        {rows.map((g) => {
          const traceParams = new URLSearchParams(baseQs);
          traceParams.set("tenant", g.tenant_id);
          if (g.trace_id) traceParams.set("trace", g.trace_id);
          const traceHref = g.trace_id ? `/bug?${traceParams}` : null;
          const detailParams = new URLSearchParams(baseQs);
          detailParams.set("tab", "generations");
          detailParams.set("tenant", g.tenant_id);
          detailParams.set("generation", g.signal_id);
          const releaseParams = new URLSearchParams(baseQs);
          releaseParams.set("tab", "generations");
          releaseParams.set("tenant", g.tenant_id);
          if (g.service) releaseParams.set("service", g.service);
          if (g.operation) releaseParams.set("operation", g.operation);
          if (g.release) releaseParams.set("release", g.release);
          for (const key of ["issue", "offset"]) releaseParams.delete(key);
          const isError = g.status === "error" || g.outcome === "failure";
          return (
            <details key={`${g.tenant_id}/${g.signal_id}`} open={selected === g.signal_id || undefined} className="gen-row" style={{ borderBottom: "1px solid var(--line, rgba(255,255,255,0.06))", paddingBottom: 6 }}>
              <summary
                style={{
                  cursor: "pointer",
                  display: "grid",
                  gridTemplateColumns: "150px 1.4fr 1fr 110px 90px 80px 60px",
                  gap: 10,
                  alignItems: "baseline",
                  fontSize: 12,
                  listStyle: "none",
                }}
              >
                <span className="muted mono">{fmtTime(g.occurred_at_ms)}</span>
                <span className="mono">{g.model || "(unknown model)"}</span>
                <span className="muted">{g.operation || "—"}</span>
                <span className="mono" title={`${nf(g.input_tokens)} in / ${nf(g.output_tokens)} out`}>
                  {nf(g.total_tokens)} tok
                </span>
                <span className="mono">
                  {g.cost_source === "unknown" ? "Unknown" : `${g.cost_estimated ? "~" : ""}${usd(g.cost_usd)}`}
                </span>
                <span className="mono muted">{g.duration_ms != null ? `${nf(g.duration_ms)}ms` : "—"}</span>
                <span style={{ color: isError ? "var(--err, #e5534b)" : "var(--ok)" }}>
                  {g.outcome || g.status || "—"}
                </span>
              </summary>
              <div style={{ padding: "8px 4px 2px", fontSize: 12 }}>
                <div className="row" style={{ gap: 14, flexWrap: "wrap", marginBottom: 6 }}>
                  <span className="muted mono" style={{ fontSize: 11 }}>
                    {g.provider || "?"} · {nf(g.input_tokens)} in → {nf(g.output_tokens)} out
                    {g.cost_source === "measured" ? " · measured cost" : ""}
                    {g.cost_source === "estimated" ? " · estimated cost" : ""}
                    {g.missing_usage ? " · usage missing" : ""}
                    {g.operation_id ? ` · operation ${g.operation_id}` : ""}
                    {g.attempt != null ? ` · attempt ${g.attempt}` : ""}
                    {g.first_output_ms != null ? ` · first output ${nf(g.first_output_ms)} ms` : ""}
                  </span>
                  {g.operation_id && (
                    <a href={`/llm?${detailParams}`}>View AI operation</a>
                  )}
                  {g.release ? (
                    <a href={`/llm?${releaseParams}`} style={{ fontSize: 11 }}>
                      release {g.release}
                    </a>
                  ) : null}
                  <span className="muted mono" style={{ fontSize: 11 }}>{g.signal_id}</span>
                  {traceHref ? (
                    <a href={traceHref} style={{ fontSize: 11 }}>
                      view trace {g.trace_id?.slice(0, 12)}…
                    </a>
                  ) : null}
                </div>
                {g.text_redacted ? (
                  <p className="muted" style={{ fontSize: 11, margin: 0 }}>
                    Prompt/completion text is hidden for this role — operator and tenant_admin
                    reads include the scrubbed text.
                  </p>
                ) : (
                  <>
                    <div className="muted" style={{ fontSize: 11 }}>prompt</div>
                    <pre style={PRE_STYLE}>{g.prompt || "(none recorded)"}</pre>
                    <div className="muted" style={{ fontSize: 11, marginTop: 8 }}>completion</div>
                    <pre style={PRE_STYLE}>{g.completion || "(none recorded)"}</pre>
                  </>
                )}
              </div>
            </details>
          );
        })}
      </div>
    </div>
  );
}

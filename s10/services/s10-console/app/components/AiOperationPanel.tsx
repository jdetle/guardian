import { nf } from "@/lib/enums";
import type { AiOperationStep, AiOperationTrace } from "@/lib/s10";

const LABELS = {
  "ai.operation": "Operation",
  "ai.queue": "Queue",
  "ai.generation": "Provider attempt",
  "ai.tool": "Tool execution",
};

function timing(ms: number | null): string {
  return ms == null ? "unknown" : `${nf(ms)} ms`;
}

function Timing({ label, value }: { label: string; value: number | null }) {
  return <div><dt className="muted">{label}</dt><dd style={{ margin: 0 }}>{timing(value)}</dd></div>;
}

function Step({ step, selected, attempt }: {
  step: AiOperationStep;
  selected: boolean;
  attempt?: number | null;
}) {
  return (
    <li id={`attempt-${step.signal_id}`} style={{ paddingBlock: 8, borderBottom: "1px solid var(--line)" }}>
      <div className="row" style={{ flexWrap: "wrap", gap: 10 }}>
        <strong>{LABELS[step.name]}{step.name === "ai.generation" && step.attempt != null ? ` ${step.attempt}` : ""}
          {attempt != null ? ` · attempt ${attempt}` : ""}</strong>
        <span>{step.outcome ?? step.status ?? "unknown"}</span>
        {step.http_status != null && <span>HTTP {step.http_status}</span>}
        {step.failure_reason && <span>{step.failure_reason}</span>}
        {selected && <span className="chip">Selected attempt</span>}
      </div>
      {step.provider_request_id && <div className="muted">Provider request ID <code>{step.provider_request_id}</code></div>}
      <dl className="row" style={{ flexWrap: "wrap", gap: 16, marginBlock: 6 }}>
        {step.name === "ai.generation" ? (
          <>
            <Timing label="Queue wait" value={step.queue_wait_ms} />
            <Timing label="Provider latency" value={step.provider_latency_ms} />
            <Timing label="First output" value={step.first_output_ms} />
            {step.tool_ms != null && <Timing label="Tool execution" value={step.tool_ms} />}
          </>
        ) : (
          <Timing label={step.name === "ai.queue" ? "Queue wait" : "Duration"} value={step.duration_ms} />
        )}
      </dl>
    </li>
  );
}

export function AiOperationPanel({ operation, selectedId, selectedHref }: {
  operation: AiOperationTrace | null;
  selectedId?: string;
  selectedHref?: string;
}) {
  const hasSelected = operation?.steps.some((step) => step.signal_id === selectedId);
  const attempts = new Map<string, AiOperationStep>();
  for (const step of operation?.steps ?? []) {
    if (step.name === "ai.generation" && step.trace_id && step.span_id) {
      attempts.set(`${step.trace_id}/${step.span_id}`, step);
    }
  }
  return (
    <section className="panel" aria-label="AI operation" style={{ marginBottom: 14 }}>
      <div className="panel-head"><h2 className="panel-title">AI operation</h2></div>
      <div className="panel-pad">
        {operation ? (
          <>
            <p>Operation ID <code>{operation.operation_id}</code> · Final outcome <strong>{operation.outcome ?? "unknown"}</strong></p>
            {selectedId && hasSelected && <a href={`#attempt-${selectedId}`}>Jump to matching attempt</a>}
            {operation.truncated && <p className="muted">The timeline is limited to the first page of recorded spans.</p>}
            <ol style={{ paddingInlineStart: 24 }}>
              {operation.steps.map((step) => (
                <Step
                  key={step.signal_id}
                  step={step}
                  selected={step.signal_id === selectedId}
                  attempt={step.name === "ai.tool" ? attempts.get(`${step.trace_id}/${step.parent_span_id}`)?.attempt : undefined}
                />
              ))}
            </ol>
          </>
        ) : <p className="muted">This generation has no recorded operation trace.</p>}
        {selectedHref && <a href={selectedHref}>Open matching generation</a>}
      </div>
    </section>
  );
}

import { PageHead } from "@/app/components/PageHead";
import { EmptyState, ErrorState } from "@/app/components/charts";
import { StartFeed } from "@/app/components/Guide";
import { Chip } from "@/app/components/chips";
import { Icon } from "@/app/components/Icon";
import { JsonBlock } from "@/app/components/json";
import { readCorrelation } from "@/lib/correlation";
import { ROLES, absTime, nf, relTime, resolveScope, tenantName, windowLabel } from "@/lib/enums";
import { fetchLogSignals, type LogSignal, type Scope } from "@/lib/s10";

export const dynamic = "force-dynamic";

type SearchParams = Promise<Record<string, string | string[] | undefined>>;

/** Has the log any expandable detail beyond the one-line message? */
function hasDetail(l: LogSignal): boolean {
  return (
    l.stack != null ||
    l.body != null ||
    l.structured_body != null ||
    (l.attributes != null && Object.keys(l.attributes).length > 0)
  );
}

function LogRow({ log }: { log: LogSignal }) {
  const time = log.occurred_at_ms;
  const detail = hasDetail(log);
  return (
    <div className="log-row" style={{ borderBottom: "1px solid var(--line)", padding: "10px 14px" }}>
      <div className="row" style={{ gap: 10, alignItems: "baseline" }}>
        <span className="muted mono nowrap" style={{ fontSize: 12 }} title={absTime(time)}>
          {relTime(time)}
        </span>
        {log.severity ? <Chip type="severity" value={log.severity} size="sm" /> : null}
        {log.source ? <Chip type="source" value={log.source} size="sm" showIcon={false} /> : null}
        <span
          className="mono"
          style={{ fontSize: 12.5, whiteSpace: "pre-wrap", wordBreak: "break-word", flex: 1 }}
        >
          {log.message ?? <span className="muted">(no message)</span>}
        </span>
      </div>
      {detail ? (
        <details style={{ marginTop: 6 }}>
          <summary className="muted" style={{ cursor: "pointer", fontSize: 12 }}>
            <Icon name="layers" size={11} /> details
          </summary>
          <div style={{ display: "flex", flexDirection: "column", gap: 10, marginTop: 8 }}>
            {log.stack != null ? (
              <div>
                <div className="fgroup-label">stack</div>
                <pre
                  className="mono"
                  style={{
                    fontSize: 12,
                    whiteSpace: "pre-wrap",
                    wordBreak: "break-word",
                    margin: 0,
                    color: "var(--ink)",
                  }}
                >
                  {String(log.stack)}
                </pre>
              </div>
            ) : null}
            {log.structured_body != null ? (
              <div>
                <div className="fgroup-label">structured_body</div>
                <JsonBlock value={log.structured_body} />
              </div>
            ) : null}
            {log.body != null ? (
              <div>
                <div className="fgroup-label">body</div>
                <JsonBlock value={log.body} />
              </div>
            ) : null}
            {log.attributes != null && Object.keys(log.attributes).length > 0 ? (
              <div>
                <div className="fgroup-label">attributes</div>
                <JsonBlock value={log.attributes} />
              </div>
            ) : null}
          </div>
        </details>
      ) : null}
    </div>
  );
}

export default async function LogSignalsPage({ searchParams }: { searchParams: SearchParams }) {
  const raw = await searchParams;
  const sp = await resolveScope(raw);
  const corr = readCorrelation(raw);
  const scope: Scope = { role: sp.role, tenant: sp.tenant };
  const crossTenant = sp.tenant === "all";

  let logs: LogSignal[] = [];
  let error: string | null = null;
  try {
    const fetched = await fetchLogSignals(
      { fromMs: sp.fromMs, toMs: sp.toMs, limit: 500, order: "newest" },
      scope,
    );
    if (corr.traceId) {
      const tid = corr.traceId;
      logs = fetched.filter((l) => {
        const a = l.attributes ?? {};
        const nested = a.trace_context;
        if (nested && typeof nested === "object" && !Array.isArray(nested)) {
          const id = (nested as Record<string, unknown>).trace_id;
          if (typeof id === "string" && id === tid) return true;
        }
        const flat = a["trace_context.trace_id"];
        return typeof flat === "string" && flat === tid;
      });
    } else {
      logs = fetched;
    }
  } catch (e) {
    error = e instanceof Error ? e.message : String(e);
  }

  return (
    <div className="page fade-in">
      <PageHead
        title="App logs"
        how={<>These are the signals with <code>kind:&quot;log&quot;</code>: the message, the severity, the body and the stack. The owner of a site and an operator read them in full.</>}
      >
        The log lines your apps send. For containers and the platform, open Server logs.
      </PageHead>

      <div className="panel" style={{ overflow: "hidden" }}>
        <div className="panel-head">
          <span className="panel-title">
            {crossTenant ? "All tenants" : tenantName(sp.tenant)}
          </span>
          <div className="spacer" />
          <span className="muted mono" style={{ fontSize: 12 }}>
            {nf(logs.length)} log{logs.length === 1 ? "" : "s"} · window {windowLabel(sp.win)}
          </span>
        </div>
        {error ? (
          <ErrorState message={error} />
        ) : logs.length === 0 ? (
          <EmptyState
            glyph="empty"
            title="No logs in this window"
            hint={corr.traceId ? "No log carries this trace ID." : "Try a longer window in the top bar."}
            action={corr.traceId ? undefined : <StartFeed id="logs" />}
          />
        ) : (
          <div style={{ maxHeight: "calc(100vh - 240px)", overflowY: "auto" }}>
            {logs.map((l) => (
              <LogRow key={l.signal_id} log={l} />
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

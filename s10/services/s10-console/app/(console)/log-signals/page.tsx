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
        <span className="muted mono nowrap" style={{ fontSize: 11 }} title={absTime(time)}>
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
          <summary className="muted" style={{ cursor: "pointer", fontSize: 11 }}>
            <Icon name="layers" size={11} /> details
          </summary>
          <div style={{ display: "flex", flexDirection: "column", gap: 10, marginTop: 8 }}>
            {log.stack != null ? (
              <div>
                <div className="fgroup-label">stack</div>
                <pre
                  className="mono"
                  style={{
                    fontSize: 11,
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
    <div className="page page-wide fade-in" style={{ maxWidth: 1200 }}>
      <div className="row between" style={{ alignItems: "flex-end", marginBottom: 16 }}>
        <div>
          <div className="eyebrow">Explore · your log-kind signals</div>
          <h1 className="page-h1">Signal logs</h1>
          <p className="page-lede">
            The actual content of the{" "}
            <span className="mono" style={{ fontSize: 11.5 }}>
              kind:&quot;log&quot;
            </span>{" "}
            signals you ingest — message, severity, body, stack, and structured body. Readable in
            full for the tenant&apos;s owner and the operator. (Container / infra logs live under{" "}
            <span className="mono" style={{ fontSize: 11.5 }}>
              Logs
            </span>
            .)
          </p>
        </div>
        <span className={"role-badge role-" + sp.role}>
          <span className="role-dot" />
          {ROLES[sp.role].label}
        </span>
      </div>

      <div className="panel" style={{ overflow: "hidden" }}>
        <div className="panel-head">
          <span className="panel-title">
            {crossTenant ? "All tenants" : tenantName(sp.tenant)}
          </span>
          <div className="spacer" />
          <span className="muted mono" style={{ fontSize: 11 }}>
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

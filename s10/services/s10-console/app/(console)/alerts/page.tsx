import { PageHead } from "@/app/components/PageHead";
import Link from "next/link";
import { summarizeAlerts } from "@/lib/alert-summary";
import { EmptyState } from "@/app/components/charts";
import { StatTile } from "@/app/components/screen-bits";
import { UptimePanel, type UptimeCheckRow } from "@/app/components/UptimePanel";
import { absTime, nf, relTime, resolveScope, tenantName, windowLabel } from "@/lib/enums";
import {
  fetchAlerts,
  fetchMetricsAggregate,
  queryEnvelopes,
  type AlertState,
  type EnvelopeRow,
  type Scope,
} from "@/lib/s10";

export const dynamic = "force-dynamic";

type SearchParams = Promise<Record<string, string | string[] | undefined>>;

function obj(v: unknown): Record<string, unknown> {
  return v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : {};
}
function str(v: unknown): string {
  return typeof v === "string" ? v : "";
}

const SEV_COLOR: Record<string, string> = {
  critical: "var(--bad)",
  warning: "var(--warn)",
  info: "var(--sev-info)",
};

export default async function AlertsPage({ searchParams }: { searchParams: SearchParams }) {
  const sp = await resolveScope(await searchParams);
  const scope: Scope = { role: sp.role, tenant: sp.tenant, includeSelf: sp.includeSelf };
  const crossTenant = sp.role === "operator";
  const winLabel = windowLabel(sp.win);

  // Uptime samples live under _platform — an operator-scope read like the
  // history panel; scoped roles just see their rule states.
  const platformScope: Scope = { ...scope, tenant: "_platform" };
  const uptimeRange = { fromMs: sp.fromMs, toMs: sp.toMs };
  const [alerts, history, availability, latency] = await Promise.all([
    fetchAlerts(scope).catch(() => null),
    // Transition history is the alert.* event stream under _platform — an
    // operator-scope read; scoped roles just see the states table.
    crossTenant
      ? queryEnvelopes(
          { fromMs: sp.fromMs, toMs: sp.toMs, kind: "event", name: "alert.fired", limit: 50, order: "newest" },
          platformScope,
        ).catch(() => null)
      : Promise.resolve([] as EnvelopeRow[]),
    crossTenant
      ? fetchMetricsAggregate(
          { name: "uptime.check", kind: "event", value: "measurements.ok", groupBy: "attributes.check", ...uptimeRange },
          platformScope,
        ).catch(() => null)
      : Promise.resolve([]),
    crossTenant
      ? fetchMetricsAggregate(
          { name: "uptime.check", kind: "event", value: "measurements.latency_ms", groupBy: "attributes.check", ...uptimeRange },
          platformScope,
        ).catch(() => null)
      : Promise.resolve([]),
  ]);

  const latencyByCheck = new Map((latency ?? []).map((r) => [r.key, r]));
  const uptimeRows: UptimeCheckRow[] = (availability ?? [])
    .map((r) => ({
      check: r.key || "(unnamed)",
      availability: r.avg,
      samples: r.count,
      avgLatencyMs: latencyByCheck.get(r.key)?.avg ?? null,
      p95LatencyMs: latencyByCheck.get(r.key)?.p95 ?? null,
    }))
    .sort((a, b) => a.check.localeCompare(b.check));

  const states: AlertState[] = alerts ?? [];
  const summary = summarizeAlerts(alerts, Date.now());
  const { firing, newestEval } = summary;
  const status = {
    unavailable: "Unavailable",
    awaiting: "Awaiting evaluation",
    stale: "Evaluation stale",
    firing: `${nf(firing)} firing`,
    clear: "all clear",
  }[summary.kind];

  const historyRows = (history ?? []).map((row) => {
    const env = obj(row.envelope);
    const attrs = obj(env.attributes);
    return {
      at: row.ingested_at_ms,
      ruleId: str(attrs.rule_id) || "(unknown rule)",
      title: str(attrs.title),
      severity: str(attrs.severity) || "warning",
      runbook: str(attrs.runbook_url),
    };
  });

  return (
    <div className="page fade-in">
      <PageHead
        title="Alerts"
        how={<>A job checks each rule in <code>services/s10/alerts/rules.yaml</code> every 5 minutes. A change sends a message and is kept in s10 as an <code>alert.fired</code> or <code>alert.resolved</code> event.</>}
        side={
          <span className="chip" style={{ ["--chip-c" as string]: summary.kind === "clear" ? "var(--ok)" : "var(--bad)" }}>
            <span className="chip-dot" />
            {status}
          </span>
        }
      >
        Which rules are firing, and which sites answer, for {crossTenant ? "all tenants" : tenantName(sp.tenant)}.
      </PageHead>

      <div className="grid" style={{ gridTemplateColumns: "repeat(3, 1fr)", marginBottom: 14 }}>
        <StatTile
          label="Rules"
          icon="alert"
          value={alerts == null ? "—" : nf(states.length)}
          sub={<span className="muted">evaluated every 5 min</span>}
        />
        <StatTile
          label="Firing"
          icon="bug"
          value={summary.kind === "firing" || summary.kind === "clear" ? nf(firing) : "—"}
          accent={summary.kind === "clear" ? undefined : "var(--bad)"}
          sub={<span className="muted">{summary.kind === "unavailable" || summary.kind === "stale" ? "No current evaluation" : "Rule states"}</span>}
        />
        <StatTile
          label="Last evaluation"
          icon="clock"
          value={newestEval ? relTime(newestEval) : "—"}
          sub={<span className="muted">sentinel heartbeat</span>}
        />
      </div>

      <div className="panel" style={{ marginBottom: 14 }}>
        <div className="panel-head">
          <span className="panel-title">Rule states</span>
          <div className="spacer" />
          <span className="muted" style={{ fontSize: 12 }}>
            {nf(states.length)} rules · firing first
          </span>
        </div>
        <div className="panel-pad">
          {states.length === 0 ? (
            <EmptyState
              glyph="alert"
              title={alerts == null ? "Alerts endpoint unreachable" : "No alert states yet"}
              hint="States appear after the first s10-sentinel cycle runs against rules.yaml."
            />
          ) : (
            <table className="tbl">
              <thead>
                <tr>
                  <th style={{ width: 90 }}>status</th>
                  <th>rule</th>
                  <th style={{ width: 110 }}>severity</th>
                  <th style={{ width: 160 }}>value vs threshold</th>
                  <th style={{ width: 120 }}>tenant</th>
                  <th style={{ width: 110 }}>since</th>
                  <th style={{ width: 90 }}>details</th>
                </tr>
              </thead>
              <tbody>
                {states.map((a) => (
                  <tr key={a.rule_id}>
                    <td>
                      <span
                        className="chip sm"
                        style={{
                          ["--chip-c" as string]:
                            a.status === "firing" ? "var(--c-clay)" : "var(--ok)",
                        }}
                      >
                        <span className="chip-dot" /> {a.status}
                      </span>
                    </td>
                    <td className="cell-summary">
                      <div style={{ fontSize: 12.5 }}>{a.title || a.rule_id}</div>
                      <div className="muted mono" style={{ fontSize: 12, marginTop: 2 }}>
                        {a.rule_id}
                      </div>
                    </td>
                    <td>
                      <span
                        className="chip sm ghost"
                        style={{ ["--chip-c" as string]: SEV_COLOR[a.severity] ?? "var(--c-slate)" }}
                      >
                        {a.severity}
                      </span>
                    </td>
                    <td className="mono" style={{ fontSize: 12 }}>
                      {a.last_value.toFixed(a.last_value < 10 ? 3 : 1)} {a.comparison}{" "}
                      {a.threshold}
                    </td>
                    <td className="mono muted" style={{ fontSize: 12 }}>
                      {a.tenant_id}
                    </td>
                    <td className="nowrap muted mono" style={{ fontSize: 12 }} title={absTime(a.since_ms)}>
                      {relTime(a.since_ms)}
                    </td>
                    <td>
                      {a.runbook_url ? (
                        <a href={a.runbook_url} target="_blank" rel="noreferrer" style={{ fontSize: 12 }}>
                          {a.runbook_url.includes("/llm?tab=generations") ? "cohort" : "runbook"} ↗
                        </a>
                      ) : (
                        <span className="muted">—</span>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>
      </div>

      {crossTenant ? availability == null
        ? <EmptyState glyph="alert" title="Uptime data unavailable" />
        : <UptimePanel rows={uptimeRows} /> : null}

      {crossTenant ? (
        <div className="panel">
          <div className="panel-head">
            <span className="panel-title">Firing history</span>
            <div className="spacer" />
            <span className="muted" style={{ fontSize: 12 }}>
              alert.fired events · {winLabel}
            </span>
          </div>
          <div className="panel-pad">
            {historyRows.length === 0 ? (
              <EmptyState glyph="check" title={history == null ? "Alert history unavailable" : "No alerts fired in this window"} hint="Transitions land here as alert.fired events under the _platform tenant." />
            ) : (
              <table className="tbl">
                <thead>
                  <tr>
                    <th style={{ width: 140 }}>when</th>
                    <th>rule</th>
                    <th style={{ width: 110 }}>severity</th>
                    <th style={{ width: 90 }}>details</th>
                  </tr>
                </thead>
                <tbody>
                  {historyRows.map((h, i) => (
                    <tr key={`${h.ruleId}-${h.at}-${i}`}>
                      <td className="nowrap muted mono" style={{ fontSize: 12 }} title={absTime(h.at)}>
                        {relTime(h.at)}
                      </td>
                      <td className="cell-summary">
                        <div style={{ fontSize: 12.5 }}>{h.title || h.ruleId}</div>
                        <div className="muted mono" style={{ fontSize: 12 }}>{h.ruleId}</div>
                      </td>
                      <td>
                        <span
                          className="chip sm ghost"
                          style={{ ["--chip-c" as string]: SEV_COLOR[h.severity] ?? "var(--c-slate)" }}
                        >
                          {h.severity}
                        </span>
                      </td>
                      <td>
                          <Link href={"/logs?"+new URLSearchParams({role:sp.role,tenant:sp.tenant,win:sp.win,query_id:"container_app_errors"})}>Azure errors ↗</Link>{" "}
                        {h.runbook ? (
                          <a href={h.runbook} target="_blank" rel="noreferrer" style={{ fontSize: 12 }}>
                            {h.runbook.includes("/llm?tab=generations") ? "cohort" : "runbook"} ↗
                          </a>
                        ) : (
                          <span className="muted">—</span>
                        )}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </div>
        </div>
      ) : null}
    </div>
  );
}

import { logFindings } from "@/lib/log-findings";
import { PageHead } from "@/app/components/PageHead";
import Link from "next/link";

import { EmptyState } from "@/app/components/charts";
import { Chip } from "@/app/components/chips";
import { Icon } from "@/app/components/Icon";
import { ROLES, absTime, nf, relTime, windowHours, resolveScope } from "@/lib/enums";
import { fetchAdminLogs, type AdminLogQueryId, type AdminLogRow } from "@/lib/s10";

export const dynamic = "force-dynamic";

type SearchParams = Promise<Record<string, string | string[] | undefined>>;

const QUERIES: { id: AdminLogQueryId; label: string; sub: string }[] = [
  { id: "container_app_stdout", label: "Container App stdout", sub: "every emitted log line" },
  { id: "container_app_errors", label: "Container App errors", sub: "error · panic · exception · traceback · fatal" },
  { id: "activity_log_errors", label: "Activity Log errors", sub: "Azure Resource Manager non-success events" },
  { id: "app_traces", label: "App traces", sub: "Application Insights traces (where wired)" },
];

const SERVICES = ["ca-s10-query", "ca-s10-ingest", "ca-s10-console", "ca-s10-mcp", "ca-prism-platform"];
const HOURS_OPTS = [1, 6, 24, 72, 168];

function one(v: string | string[] | undefined): string | undefined {
  return Array.isArray(v) ? v[0] : v;
}

function isQueryId(s: string | undefined): s is AdminLogQueryId {
  return QUERIES.some((q) => q.id === s);
}

function fmtTime(value: unknown): string {
  if (typeof value !== "string") return "—";
  const t = Date.parse(value);
  if (Number.isNaN(t)) return value;
  return `${relTime(t)} · ${absTime(t)}`;
}

function valueAsString(v: unknown): string {
  if (v === null || v === undefined) return "";
  if (typeof v === "string") return v;
  if (typeof v === "number" || typeof v === "boolean") return String(v);
  return JSON.stringify(v);
}

function LogTable({ queryId, rows }: { queryId: AdminLogQueryId; rows: AdminLogRow[] }) {
  if (queryId === "activity_log_errors") {
    return (
      <table className="tbl">
        <thead>
          <tr>
            <th>time</th>
            <th>caller</th>
            <th>operation</th>
            <th>status</th>
            <th>resource</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((r, i) => (
            <tr key={i}>
              <td className="muted mono nowrap" style={{ fontSize: 12 }}>{fmtTime(r.time)}</td>
              <td className="mono" style={{ fontSize: 12 }}>{valueAsString(r.caller) || "—"}</td>
              <td>{valueAsString(r.operation) || "—"}</td>
              <td>
                <span
                  className="chip sm"
                  style={{ ["--chip-c" as string]: "var(--c-clay)" }}
                >
                  <span className="chip-dot" />
                  {valueAsString(r.status)}
                </span>
              </td>
              <td className="mono" style={{ fontSize: 12, wordBreak: "break-all" }}>
                {valueAsString(r.resource_id)}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    );
  }

  if (queryId === "app_traces") {
    return (
      <table className="tbl">
        <thead>
          <tr>
            <th>time</th>
            <th>service</th>
            <th>severity</th>
            <th>message</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((r, i) => (
            <tr key={i}>
              <td className="muted mono nowrap" style={{ fontSize: 12 }}>{fmtTime(r.time)}</td>
              <td className="mono" style={{ fontSize: 12 }}>{valueAsString(r.service) || "—"}</td>
              <td className="mono" style={{ fontSize: 12 }}>{valueAsString(r.severity)}</td>
              <td style={{ whiteSpace: "pre-wrap" }}>{valueAsString(r.message)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    );
  }

  // Keep the diagnosis scoped to rows already authorized for this operator.
  const findings = logFindings(rows);
  return (
    <>
      {findings.length > 0 && (
        <section className="panel-pad" aria-label="Findings in returned logs">
          <h2>Findings in these rows</h2>
          {findings.map(({ service, title, matches, next }) => (
            <p key={JSON.stringify([service, title])}>
              <strong>{service} · {title}</strong> · {matches} matching {matches === 1 ? "line" : "lines"}
              <br />{next}
            </p>
          ))}
        </section>
      )}
    <table className="tbl">
      <thead>
        <tr>
          <th>time</th>
          <th>service</th>
          <th>message</th>
        </tr>
      </thead>
      <tbody>
        {rows.map((r, i) => (
          <tr key={i}>
            <td className="muted mono nowrap" style={{ fontSize: 12 }}>{fmtTime(r.time)}</td>
            <td className="mono" style={{ fontSize: 12 }}>{valueAsString(r.service) || "—"}</td>
            <td style={{ whiteSpace: "pre-wrap", fontFamily: "var(--font-mono)", fontSize: 12 }}>
              {valueAsString(r.message)}
            </td>
          </tr>
        ))}
      </tbody>
    </table>
    </>
  );
}

function paramHref(
  base: { role: string; tenant: string },
  overrides: { query_id?: string; service?: string | null; hours?: number },
  existing: { query_id: AdminLogQueryId; service?: string; hours: number },
): string {
  const sp = new URLSearchParams();
  sp.set("role", base.role);
  sp.set("tenant", base.tenant);
  sp.set("query_id", overrides.query_id ?? existing.query_id);
  // `null` means "clear the service filter"; undefined means "keep existing".
  const svc = "service" in overrides ? overrides.service : existing.service;
  if (svc) sp.set("service", svc);
  sp.set("hours", String(overrides.hours ?? existing.hours));
  return `/logs?${sp.toString()}`;
}

export default async function LogsPage({ searchParams }: { searchParams: SearchParams }) {
  const raw = await searchParams;
  const sp = await resolveScope(raw);
  const operatorOrAdmin = sp.role === "operator" || sp.role === "tenant_admin";

  const queryId: AdminLogQueryId = isQueryId(one(raw.query_id))
    ? (one(raw.query_id) as AdminLogQueryId)
    : "container_app_stdout";
  const service = one(raw.service);
  const hoursRaw = Number.parseInt(one(raw.hours) ?? "", 10);
  const hours = HOURS_OPTS.includes(hoursRaw) ? hoursRaw : Math.min(168,Math.max(1,windowHours(sp.win)));

  let result: { rows: AdminLogRow[]; workspace_id: string; row_count: number } = {
    rows: [],
    workspace_id: "",
    row_count: 0,
  };
  let fetchError: string | null = null;
  let unauthorized = false;

  if (operatorOrAdmin) {
    try {
      const r = await fetchAdminLogs({ query_id: queryId, hours, service: service, limit: 200 });
      result = { rows: r.rows, workspace_id: r.workspace_id, row_count: r.row_count };
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      // 403 / 401 from s10-query (act-as escalation, bad token, etc.). The
      // UI does not surface the bearer or upstream detail.
      if (msg.includes("403") || msg.includes("401")) {
        unauthorized = true;
      } else {
        fetchError = "Log source degraded — Azure Monitor returned an error.";
      }
    }
  }

  return (
    <div className="page fade-in">
      <PageHead
        title="Server logs"
        how={<>These come from Azure Monitor: container output, platform errors and traces. Personal data is removed before they reach this page.</>}
      >
        What the containers and the platform wrote, last {hours}h. For lines your apps send, open <Link href={"/log-signals?"+new URLSearchParams({tenant:sp.tenant,role:sp.role,win:sp.win})}>App logs</Link>.
      </PageHead>

      {!operatorOrAdmin ? (
        <div className="panel">
          <EmptyState
            glyph="lock"
            title="Logs are restricted to Operator and Tenant Admin"
            hint="Switch role to view Azure Monitor logs through s10-query."
          />
        </div>
      ) : (
        <>
          {/* query selector chips */}
          <div className="panel" style={{ marginBottom: 14 }}>
            <div className="panel-head">
              <span className="panel-title">Source</span>
              <div className="spacer" />
              <span className="muted" style={{ fontSize: 12 }}>
                {QUERIES.length} curated queries
              </span>
            </div>
            <div className="panel-pad" style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
              {QUERIES.map((q) => {
                const active = q.id === queryId;
                return (
                  <Link
                    key={q.id}
                    href={paramHref(
                      { role: sp.role, tenant: sp.tenant },
                      { query_id: q.id },
                      { query_id: queryId, service, hours },
                    )}
                    className={"chip " + (active ? "" : "ghost")}
                    style={{
                      ["--chip-c" as string]: active ? "var(--c-iris)" : "var(--line)",
                      textDecoration: "none",
                    }}
                    title={q.sub}
                  >
                    <span className="chip-dot" />
                    {q.label}
                  </Link>
                );
              })}
            </div>
          </div>

          {/* filter row */}
          <div className="panel" style={{ marginBottom: 14 }}>
            <div className="panel-head">
              <span className="panel-title">Filters</span>
              <div className="spacer" />
              <span className="muted" style={{ fontSize: 12 }}>
                {nf(result.row_count)} row{result.row_count === 1 ? "" : "s"} in the last {hours}h
              </span>
            </div>
            <div className="panel-pad" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              {/* service filter */}
              <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
                <span className="muted" style={{ fontSize: 12, marginRight: 4 }}>
                  service:
                </span>
                <Link
                  href={paramHref(
                    { role: sp.role, tenant: sp.tenant },
                    { service: null },
                    { query_id: queryId, service, hours },
                  )}
                  className={"chip sm " + (!service ? "" : "ghost")}
                  style={{
                    ["--chip-c" as string]: !service ? "var(--c-slate)" : "var(--line)",
                    textDecoration: "none",
                  }}
                >
                  <span className="chip-dot" />
                  all
                </Link>
                {SERVICES.map((s) => {
                  const active = s === service;
                  return (
                    <Link
                      key={s}
                      href={paramHref(
                        { role: sp.role, tenant: sp.tenant },
                        { service: s },
                        { query_id: queryId, service, hours },
                      )}
                      className={"chip sm " + (active ? "" : "ghost")}
                      style={{
                        ["--chip-c" as string]: active ? "var(--c-slate)" : "var(--line)",
                        textDecoration: "none",
                        fontFamily: "var(--font-mono)",
                        fontSize: 12,
                      }}
                    >
                      <span className="chip-dot" />
                      {s}
                    </Link>
                  );
                })}
                {(queryId === "activity_log_errors" || queryId === "app_traces") && service ? (
                  <Chip type="kind" value="ignored" size="sm" />
                ) : null}
              </div>

              {/* hours selector */}
              <div style={{ display: "flex", gap: 6, alignItems: "center" }}>
                <span className="muted" style={{ fontSize: 12, marginRight: 4 }}>
                  window:
                </span>
                {HOURS_OPTS.map((h) => {
                  const active = h === hours;
                  return (
                    <Link
                      key={h}
                      href={paramHref(
                        { role: sp.role, tenant: sp.tenant },
                        { hours: h },
                        { query_id: queryId, service, hours },
                      )}
                      className={"chip sm " + (active ? "" : "ghost")}
                      style={{
                        ["--chip-c" as string]: active ? "var(--c-mustard)" : "var(--line)",
                        textDecoration: "none",
                      }}
                    >
                      <span className="chip-dot" />
                      {h}h
                    </Link>
                  );
                })}
              </div>
            </div>
          </div>

          {/* result */}
          <div className="panel" style={{ overflow: "hidden" }}>
            <div className="panel-head">
              <span className="panel-title">{QUERIES.find((q) => q.id === queryId)?.label}</span>
              <span className="pii-chip" style={{ marginLeft: 4 }}>
                <Icon name="shieldcheck" size={11} /> scrubbed
              </span>
              <div className="spacer" />
              {result.workspace_id ? (
                <span className="muted mono" style={{ fontSize: 12 }}>
                  ws · {result.workspace_id.slice(0, 8)}…
                </span>
              ) : null}
            </div>
            {unauthorized ? (
              <EmptyState
                glyph="lock"
                title="s10-query refused the Azure Monitor request"
                hint="Confirm the runner identity has Log Analytics Reader on the workspace and AZURE_MONITOR_USE_MSI is set."
              />
            ) : fetchError ? (
              <EmptyState glyph="alert" title={fetchError} />
            ) : result.rows.length === 0 ? (
              <EmptyState
                glyph="empty"
                title="No log lines in this window"
                hint="Try a wider time window, clear the service filter, or pick a different source."
              />
            ) : (
              <LogTable queryId={queryId} rows={result.rows} />
            )}
          </div>
        </>
      )}
    </div>
  );
}

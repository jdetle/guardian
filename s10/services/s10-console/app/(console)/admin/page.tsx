import {Telemetry} from "@/app/components/Telemetry";
import {Probes} from "@/app/components/Probes";
import {Suspense} from "react";
import { EmptyState, Sparkline } from "@/app/components/charts";
import { Chip } from "@/app/components/chips";
import { Icon } from "@/app/components/Icon";
import { IngestHealthDot, StatTile } from "@/app/components/screen-bits";
import {
  ROLES,
  absTime,
  nf,
  nfShort,
  relTime,
  resolveScope,
  tenantName,
} from "@/lib/enums";
import {
  fetchTenantSparks,
  health,
  listRejections,
  listScrubEvents,
  listTenants,
} from "@/lib/s10";

export const dynamic = "force-dynamic";

type SearchParams = Promise<Record<string, string | string[] | undefined>>;

function reasonChip(reason: string) {
  const c =
    reason === "consent"
      ? "var(--c-sage)"
      : reason === "quota"
        ? "var(--c-mustard)"
        : reason === "cardinality"
          ? "var(--c-terracotta)"
          : "var(--muted-ink)";
  return (
    <span className="chip sm" style={{ ["--chip-c" as string]: c }}>
      <span className="chip-dot" />
      {reason}
    </span>
  );
}

export default async function AdminPage({ searchParams }: { searchParams: SearchParams }) {
  const sp = await resolveScope(await searchParams);
  const params=await searchParams;
  if(params.telemetry==="1") return <Telemetry searchParams={searchParams}/>;
  const operator = sp.role === "operator";

  const hp = await health();
  const healthy = hp.db === "ok" || hp.status === "ok";

  const [tenants, rejections, scrubs] = operator
    ? await Promise.all([
        listTenants({ role: "operator", tenant: "all" }).catch(() => []),
        listRejections(200).catch(() => []),
        listScrubEvents(200).catch(() => []),
      ])
    : [[], [], []];

  // 14-day daily sparkline per tenant (operator scope, tenant-filtered).
  const now = Date.now();
  const sparks = operator ? await fetchTenantSparks(tenants) : [];

  const scrubHits = scrubs.reduce((a, s) => a + s.hits, 0);
  const reasonCount = new Set(rejections.map((r) => r.reason)).size;
  const ruleCount = new Set(scrubs.map((s) => s.rule_label)).size;

  return (
    <div className="page page-wide fade-in" style={{ maxWidth: 1500 }}>
      <div className="row between" style={{ alignItems: "flex-end", marginBottom: 16 }}>
        <div>
          <div className="eyebrow">Operations · {operator ? "operator scope" : "restricted"}</div>
          <h1 className="page-h1">Admin</h1>
          <nav className="site-nav"><a href={`/admin?telemetry=1&tenant=${encodeURIComponent(sp.tenant)}&role=${sp.role}&win=${sp.win}`}>Signal volume</a>
          <a href="/states">Data states</a><a href="/dag">Decomposition DAG</a><a href={"/roadmap?"+new URLSearchParams({tenant:sp.tenant,win:sp.win,role:sp.role})}>Signal coverage</a></nav>
          {operator&&<details><summary>Analytics endpoint status</summary><Suspense fallback="Checking endpoints…"><Probes sp={sp}/></Suspense></details>}
          <p className="page-lede">
            Cross-tenant operational data — counts, integrity rejections, and the PII-scrub audit.
          </p>
        </div>
        <span className={"role-badge role-" + sp.role}>
          <span className="role-dot" />
          {ROLES[sp.role].label}
        </span>
      </div>

      {/* health */}
      <div className="grid" style={{ gridTemplateColumns: "repeat(4,1fr)", marginBottom: 14 }}>
        <StatTile
          label="s10-query"
          icon="database"
          value={
            <span className="row" style={{ gap: 7 }}>
              <IngestHealthDot status={healthy ? "ok" : "down"} />
              {healthy ? "healthy" : "unreachable"}
            </span>
          }
          sub={<span className="muted">db · {hp.db}</span>}
        />
        <StatTile label="Status" icon="layers" value={hp.status} sub={<span className="muted">/health</span>} />
        <StatTile
          label="Rejections"
          icon="alert"
          value={operator ? nf(rejections.length) : "—"}
          sub={<span className="muted">{operator ? `${reasonCount} reasons` : "operator only"}</span>}
          accent="var(--c-terracotta)"
        />
        <StatTile
          label="Scrub hits"
          icon="shieldcheck"
          value={operator ? nfShort(scrubHits) : "—"}
          sub={<span className="muted">{operator ? `${ruleCount} rules` : "operator only"}</span>}
          accent="var(--c-sage)"
        />
      </div>

      {/* tenants — operator only */}
      <div className="panel" style={{ marginBottom: 14, overflow: "hidden" }}>
        <div className="panel-head">
          <span className="panel-title">Tenants</span>
          {!operator ? (
            <span className="chip sm" style={{ ["--chip-c" as string]: "var(--c-mustard)", marginLeft: 4 }}>
              <Icon name="lock" size={10} />operator only
            </span>
          ) : (
            <span className="muted" style={{ fontSize: 11 }}>
              {tenants.length} tenants
            </span>
          )}
          <div className="spacer" />
        </div>
        {!operator ? (
          <EmptyState
            glyph="lock"
            title="Cross-tenant data is restricted"
            hint="Switch to the Operator role to see per-tenant counts, first/last seen, and volume sparklines."
          />
        ) : tenants.length === 0 ? (
          <EmptyState glyph="empty" title="No tenants reporting" />
        ) : (
          <table className="tbl">
            <thead>
              <tr>
                <th>tenant_id</th>
                <th className="num" title="Signals ingested in the trailing 24h">signals · 24h</th>
                <th>first seen</th>
                <th>last seen</th>
                <th style={{ width: 140 }}>14d volume</th>
              </tr>
            </thead>
            <tbody>
              {tenants.map((t, i) => {
                const live = now - t.last_seen_ms < 600_000;
                return (
                  <tr key={t.tenant_id} style={{ cursor: "default" }}>
                    <td>
                      <div className="row" style={{ gap: 8 }}>
                        <span className="who-av" style={{ width: 18, height: 18 }} />
                        <span>
                          <a href={"/analytics?"+new URLSearchParams({tenant:t.tenant_id,win:sp.win,role:sp.role})}>{tenantName(t.tenant_id)} · tracking coverage →</a>{" "}
                          <span className="mono muted" style={{ fontSize: 10.5 }}>
                            {t.tenant_id}
                          </span>
                        </span>
                      </div>
                    </td>
                    <td className="num">{nf(t.count)}</td>
                    <td className="muted nowrap" style={{ fontSize: 11.5 }}>
                      {relTime(t.first_seen_ms)}
                    </td>
                    <td className="nowrap">
                      <span
                        className="chip sm"
                        style={{ ["--chip-c" as string]: live ? "var(--ok)" : "var(--muted-ink)" }}
                      >
                        <span className="chip-dot" />
                        {live ? "now" : relTime(t.last_seen_ms)}
                      </span>
                    </td>
                    <td>
                      {sparks[i] && sparks[i].length > 1 ? (
                        <Sparkline
                          points={sparks[i]}
                          w={120}
                          h={24}
                          c={live ? "var(--olive)" : "var(--muted-ink)"}
                        />
                      ) : (
                        <span className="muted" style={{ fontSize: 11 }}>
                          —
                        </span>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>

      {operator ? (
        <div className="grid" style={{ gridTemplateColumns: "1fr 1fr", gap: 14 }}>
          {/* rejections */}
          <div className="panel" style={{ overflow: "hidden" }}>
            <div className="panel-head">
              <span className="panel-title">Rejections log</span>
              <span className="muted" style={{ fontSize: 11 }}>
                consent · quota · cardinality
              </span>
            </div>
            {rejections.length === 0 ? (
              <EmptyState glyph="empty" title="No rejections" />
            ) : (
              <table className="tbl">
                <thead>
                  <tr>
                    <th>time</th>
                    <th>tenant</th>
                    <th>kind</th>
                    <th>signal_name</th>
                    <th>reason</th>
                  </tr>
                </thead>
                <tbody>
                  {rejections.slice(0, 50).map((r, i) => (
                    <tr key={i} style={{ cursor: "default" }}>
                      <td className="muted nowrap mono" style={{ fontSize: 11 }}>
                        {relTime(r.rejected_at_ms)}
                      </td>
                      <td className="mono" style={{ fontSize: 11 }}>
                        {r.tenant_id}
                      </td>
                      <td>
                        <Chip type="kind" value={r.kind} size="sm" />
                      </td>
                      <td className="mono" style={{ fontSize: 11 }}>
                        {r.name}
                      </td>
                      <td>{reasonChip(r.reason)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </div>

          {/* scrub */}
          <div className="panel" style={{ overflow: "hidden" }}>
            <div className="panel-head">
              <span className="panel-title">PII scrub audit</span>
              <span className="pii-chip" style={{ marginLeft: 2 }}>
                <Icon name="shieldcheck" size={11} /> rules
              </span>
            </div>
            {scrubs.length === 0 ? (
              <EmptyState glyph="empty" title="No scrub events" />
            ) : (
              <table className="tbl">
                <thead>
                  <tr>
                    <th>time</th>
                    <th>tenant</th>
                    <th>kind</th>
                    <th>rule</th>
                    <th className="num">hits</th>
                  </tr>
                </thead>
                <tbody>
                  {scrubs.slice(0, 50).map((s, i) => (
                    <tr key={i} style={{ cursor: "default" }}>
                      <td className="muted nowrap mono" style={{ fontSize: 11 }}>
                        {relTime(s.occurred_at_ms)}
                      </td>
                      <td className="mono" style={{ fontSize: 11 }}>
                        {s.tenant_id}
                      </td>
                      <td>
                        <Chip type="kind" value={s.kind} size="sm" />
                      </td>
                      <td>
                        <span className="chip sm" style={{ ["--chip-c" as string]: "var(--c-sage)" }}>
                          <Icon name="shieldcheck" size={10} />
                          {s.rule_label}
                        </span>
                      </td>
                      <td className="num">{nf(s.hits)}</td>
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

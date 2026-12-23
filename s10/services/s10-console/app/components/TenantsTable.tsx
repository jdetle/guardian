/* ============================================================================
   s10 Console — Tenants table (client). The server page fetches the tenant
   roster + per-tenant 14-day volume; this renders it and makes each row a
   drill-in to that tenant's Signals (preserving the current role/window).
   ============================================================================ */
"use client";

import { useRouter, useSearchParams } from "next/navigation";

import { EmptyState, Sparkline } from "@/app/components/charts";
import { absTime, nf, relTime, tenantName } from "@/lib/enums";
import type { TenantSummary } from "@/lib/s10";

export function TenantsTable({
  tenants,
  sparks,
  nowMs,
}: {
  tenants: TenantSummary[];
  sparks: number[][];
  nowMs: number;
}) {
  const router = useRouter();
  const params = useSearchParams();

  const openTenant = (tenantId: string) => {
    const next = new URLSearchParams(params.toString());
    next.set("tenant", tenantId);
    router.push(`/analytics?${next.toString()}`);
  };

  if (tenants.length === 0) {
    return (
      <EmptyState
        glyph="empty"
        title="No tenants reporting"
        hint="Once any app sends a signal with a valid ingest key, its tenant appears here."
      />
    );
  }

  return (
    <table className="tbl">
      <thead>
        <tr>
          <th>tenant</th>
          <th className="num" title="Signals ingested in the trailing 24h">signals · 24h</th>
          <th>first seen</th>
          <th>last seen</th>
          <th style={{ width: 140 }}>14d volume</th>
        </tr>
      </thead>
      <tbody>
        {tenants.map((t, i) => {
          const live = nowMs - t.last_seen_ms < 600_000;
          return (
            <tr
              key={t.tenant_id}
              onClick={() => openTenant(t.tenant_id)}
              style={{ cursor: "pointer" }}
              title={`Explore ${t.tenant_id} in Analytics`}
            >
              <td>
                <div className="row" style={{ gap: 8 }}>
                  <span className="who-av" style={{ width: 18, height: 18 }} />
                  <span>
                    <b style={{ fontWeight: 600 }}>{tenantName(t.tenant_id)}</b>{" "}
                    <span className="mono muted" style={{ fontSize: 10.5 }}>
                      {t.tenant_id}
                    </span>
                  </span>
                </div>
              </td>
              <td className="num">{nf(t.count)}</td>
              <td className="muted nowrap" style={{ fontSize: 11.5 }} title={absTime(t.first_seen_ms)}>
                {relTime(t.first_seen_ms)}
              </td>
              <td className="nowrap">
                <span
                  className="chip sm"
                  style={{ ["--chip-c" as string]: live ? "var(--ok)" : "var(--muted-ink)" }}
                  title={absTime(t.last_seen_ms)}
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
  );
}

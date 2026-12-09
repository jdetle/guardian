import { s10AdminKey, s10QueryUrl } from "@/lib/env";
import type { Scope } from "@/lib/s10";

export type AnalyticsTile = {
  id: string;
  title: string;
  description: string;
  platformNote: string;
  /** When the panel ships as its own screen, link to it from the shelf. */
  href?: string;
};

export const ANALYTICS_TILES: AnalyticsTile[] = [
  {
    id: "funnel",
    title: "Funnel",
    description: "Step conversion on named events (2–8 steps).",
    platformNote: "Live on Postgres via /v1/funnel; ClickHouse is the scale-out path, not a prerequisite.",
    href: "/funnel",
  },
  {
    id: "retention",
    title: "Retention",
    description: "Cohort × period matrix for a cohort event and optional return event.",
    platformNote: "Live on Postgres via /v1/retention (RBAC path, like funnel).",
    href: "/retention",
  },
  {
    id: "breakdown",
    title: "Breakdown",
    description: "Dimensional breakdown of event counts.",
    platformNote: "Live on Postgres via /v1/breakdown — explorer below on this page.",
  },
  {
    id: "llm_cost",
    title: "LLM cost",
    description: "Token spend and model mix from ai.usage rollups.",
    platformNote: "Live on Postgres via /v1/llm/cost; ClickHouse is the scale graduation, not required.",
  },
  {
    id: "alerts",
    title: "Alert inbox",
    description: "Firing rules, transitions, runbook links.",
    platformNote: "Live via s10-sentinel (cron job) + /v1/alerts; rules in alerts/rules.yaml.",
    href: "/alerts",
  },
];

export type ProbeResult = {
  id: string;
  status: number;
  label: string;
  detail?: string;
};

function actAsHeaders(scope: Scope, tenant: string): HeadersInit {
  const h: Record<string, string> = {
    authorization: `Bearer ${s10AdminKey()}`,
  };
  if (scope.role !== "operator") {
    h["x-s10-act-as"] = scope.role === "query_key" ? "viewer" : scope.role;
  }
  if (tenant && tenant !== "all") h["x-s10-act-as-tenant"] = tenant;
  return h;
}

/** Lightweight GET probes for analytics endpoints (operator diagnostics). */
export async function probeAnalyticsShelf(
  scope: Scope,
  tenant: string,
): Promise<ProbeResult[]> {
  const effectiveTenant = tenant === "all" ? "rust-blog" : tenant;
  const base = s10QueryUrl();
  const headers = actAsHeaders(scope, effectiveTenant);

  const probes: { id: string; path: string }[] = [
    // funnel is on the RBAC path now — operators must pin a tenant.
    { id: "funnel", path: `/v1/funnel?steps=page_view,checkout&tenant_id=${effectiveTenant}` },
    // retention is on the RBAC path now — operators must pin a tenant.
    {
      id: "retention",
      path: `/v1/retention?cohort_event=page_view&granularity=week&periods=4&tenant_id=${effectiveTenant}`,
    },
    // breakdown is on the RBAC path now — operators must pin a tenant.
    { id: "breakdown", path: `/v1/breakdown?kind=event&dim=source&tenant_id=${effectiveTenant}` },
    // llm_cost is live on Postgres — probe the real endpoint, don't assume blocked.
    { id: "llm_cost", path: "/v1/llm/cost" },
    // alerts is live via s10-sentinel — states land in alert_states.
    { id: "alerts", path: "/v1/alerts" },
  ];

  const out: ProbeResult[] = [];
  for (const p of probes) {
    const url = new URL(p.path, `${base}/`);
    try {
      const res = await fetch(url.href, { headers, cache: "no-store" });
      const label =
        res.status === 501
          ? "not implemented"
          : res.ok
            ? "available"
            : res.status === 502
              ? "query failed"
              : `HTTP ${res.status}`;
      let detail: string | undefined;
      if (!res.ok) {
        detail = (await res.text()).slice(0, 120);
      }
      out.push({ id: p.id, status: res.status, label, detail });
    } catch (e) {
      out.push({
        id: p.id,
        status: 0,
        label: "unreachable",
        detail: e instanceof Error ? e.message : String(e),
      });
    }
  }

  return out;
}

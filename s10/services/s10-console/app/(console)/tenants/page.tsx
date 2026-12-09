import { EmptyState } from "@/app/components/charts";
import { Icon } from "@/app/components/Icon";
import { TenantsTable } from "@/app/components/TenantsTable";
import { ROLES, resolveScope } from "@/lib/enums";
import { fetchTimeseries, listTenants, type Scope } from "@/lib/s10";

export const dynamic = "force-dynamic";

type SearchParams = Promise<Record<string, string | string[] | undefined>>;

export default async function TenantsPage({ searchParams }: { searchParams: SearchParams }) {
  const sp = await resolveScope(await searchParams);
  // Listing every tenant is inherently cross-tenant — operator only. Other roles
  // are scoped to their own tenant, so the roster view is not meaningful.
  const operator = sp.role === "operator";

  const tenants = operator
    ? await listTenants({ role: "operator", tenant: "all" }).catch(() => [])
    : [];

  // 14-day daily volume sparkline per tenant (same source as Admin).
  const now = Date.now();
  const sparks = operator
    ? await Promise.all(
        tenants.map((t) =>
          fetchTimeseries(
            { fromMs: now - 14 * 86_400_000, toMs: now, bucket: "day" },
            { role: "operator", tenant: t.tenant_id } as Scope,
          )
            .then((pts) => pts.map((p) => p.count))
            .catch(() => [] as number[]),
        ),
      )
    : [];

  return (
    <div className="page page-wide fade-in" style={{ maxWidth: 1500 }}>
      <div className="row between" style={{ alignItems: "flex-end", marginBottom: 16 }}>
        <div>
          <div className="eyebrow">Explore · {operator ? "operator scope" : "restricted"}</div>
          <h1 className="page-h1">Tenants</h1>
          <p className="page-lede">
            Every tenant reporting to s10 — signal volume, first/last seen, and 14-day trend.
            Click a row to explore that tenant&apos;s signals.
          </p>
        </div>
        <span className={"role-badge role-" + sp.role}>
          <span className="role-dot" />
          {ROLES[sp.role].label}
        </span>
      </div>

      <div className="panel" style={{ overflow: "hidden" }}>
        <div className="panel-head">
          <span className="panel-title">Tenants</span>
          {operator ? (
            <span className="muted" style={{ fontSize: 11 }}>
              {tenants.length} tenants
            </span>
          ) : (
            <span
              className="chip sm"
              style={{ ["--chip-c" as string]: "var(--c-mustard)", marginLeft: 4 }}
            >
              <Icon name="lock" size={10} />
              operator only
            </span>
          )}
          <div className="spacer" />
        </div>
        {operator ? (
          <TenantsTable tenants={tenants} sparks={sparks} nowMs={now} />
        ) : (
          <EmptyState
            glyph="lock"
            title="Cross-tenant data is restricted"
            hint="Switch to the Operator role to see every tenant, its signal counts, and activity."
          />
        )}
      </div>
    </div>
  );
}

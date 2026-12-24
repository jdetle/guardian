import { PageHead } from "@/app/components/PageHead";
import { EmptyState } from "@/app/components/charts";
import { Icon } from "@/app/components/Icon";
import { TenantsTable } from "@/app/components/TenantsTable";
import { ROLES, resolveScope } from "@/lib/enums";
import { fetchTenantSparks, listTenants } from "@/lib/s10";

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
  const sparks = operator ? await fetchTenantSparks(tenants) : [];

  return (
    <div className="page fade-in">
      <PageHead title="Tenants">
        Everything that reports to s10, with infrastructure and this console. Choose one to open its traffic.
      </PageHead>

      <div className="panel" style={{ overflow: "hidden" }}>
        <div className="panel-head">
          <span className="panel-title">Tenants</span>
          {operator ? (
            <span className="muted" style={{ fontSize: 12 }}>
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

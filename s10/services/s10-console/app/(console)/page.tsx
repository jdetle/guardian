import Link from "next/link";
import { SiteReport } from "@/app/components/SiteReport";
import { resolveScope } from "@/lib/enums";
export const dynamic = "force-dynamic";

type SearchParams = Promise<Record<string, string | string[] | undefined>>;

export default async function OverviewPage({ searchParams }: { searchParams: SearchParams }) {
  const raw = await searchParams;
  const sp = resolveScope(raw);
  return (
    <div className="page page-wide fade-in" style={{ maxWidth: 1450 }}>
      <SiteReport scope={sp} sort={String(raw.sort ?? "")} />
      <Link
        href={`/admin?${new URLSearchParams({ role: sp.role, tenant: sp.tenant, win: sp.win, telemetry: "1" })}`}
      >
        Inspect signal volume and ingest health →
      </Link>
    </div>
  );
}

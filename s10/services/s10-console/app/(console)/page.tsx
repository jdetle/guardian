/* The first screen: what needs you, then how every site is doing. */
import Link from "next/link";

import { NeedsYou } from "@/app/components/NeedsYou";
import { SiteReport } from "@/app/components/SiteReport";
import { resolveScope } from "@/lib/enums";

export const dynamic = "force-dynamic";

type SearchParams = Promise<Record<string, string | string[] | undefined>>;

export default async function OverviewPage({ searchParams }: { searchParams: SearchParams }) {
  const raw = await searchParams;
  const sp = resolveScope(raw);
  const inspect = new URLSearchParams({ role: sp.role, tenant: sp.tenant, win: sp.win, telemetry: "1" });
  return (
    <div className="page fade-in">
      <SiteReport
        scope={sp}
        sort={String(raw.sort ?? "")}
        first={<NeedsYou scope={sp} />}
        last={<Link href={`/admin?${inspect}`}>Signal volume and ingest health</Link>}
      />
    </div>
  );
}

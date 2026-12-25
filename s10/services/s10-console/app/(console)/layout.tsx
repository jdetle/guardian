import { cookies } from "next/headers";
import { redirect } from "next/navigation";

import { ConsoleShell } from "@/app/components/ConsoleShell";
import { SemioticThemeStyle } from "@/app/components/SemioticThemeStyle";
import { aggregateEnvelopes, listTenants } from "@/lib/s10";
import { notice, readBill } from "@/lib/cloud";
import { tenantName, windowRange } from "@/lib/enums";
import { SESSION_COOKIE, verifySession } from "@/lib/session";

export const dynamic = "force-dynamic";

const NOW_THRESHOLD_MS = 10 * 60 * 1000;
const TENANTS_TIMEOUT_MS = 5_000;

export default async function ConsoleLayout({ children }: { children: React.ReactNode }) {
  const jar = await cookies();
  const session = await verifySession(jar.get(SESSION_COOKIE)?.value);
  if (!session) redirect("/login");

  // Started first, so it adds no wait of its own to the two reads below.
  const billing = readBill();

  // The switcher always lists every tenant (operator scope); per-role scoping
  // happens on the data screens themselves. This await sits on every page's
  // render path, so it gets a short deadline: a slow backend degrades to an
  // empty switcher (tenant is still selectable via ?tenant=) instead of
  // holding the page until the ingress gives up.
  let tenants: { id: string; name: string; last?: string }[] = [];
  try {
    const rows = await listTenants(undefined, { timeoutMs: TENANTS_TIMEOUT_MS });
    const now = Date.now();
    tenants = rows
      .sort((a, b) => b.count - a.count)
      .map((t) => ({
        id: t.tenant_id,
        name: tenantName(t.tenant_id),
        last: now - t.last_seen_ms < NOW_THRESHOLD_MS ? "now" : "idle",
      }));
  } catch {
    tenants = [];
  }

  // Live bug count for the rail badge (last 24h, cross-tenant). Best-effort.
  let bugCount: number | null = null;
  try {
    const { fromMs, toMs } = windowRange("24h");
    const groups = await aggregateEnvelopes({ kind: "bug", fromMs, toMs, limit: 1 }, "kind");
    bugCount = groups.reduce((a, g) => a + g.count, 0);
  } catch {
    bugCount = null;
  }

  const cost = notice(await billing, Date.now());

  return (
    <>
      <SemioticThemeStyle />
      <ConsoleShell user={{ name: session.name }} tenants={tenants} bugCount={bugCount} cost={cost} theme={jar.get("s10_theme")?.value ?? ""}>
        {children}
      </ConsoleShell>
    </>
  );
}

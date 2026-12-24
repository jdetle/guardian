/* Some screens can only answer for one site. This offers the sites in place,
   so the next step is one press and not a hunt through the top bar. */
"use client";

import Link from "next/link";
import { usePathname, useSearchParams } from "next/navigation";
import { createContext, useContext } from "react";

import { Icon } from "@/app/components/Icon";
import { screenHref } from "@/lib/nav";

export type TenantLite = { id: string; name: string; last?: string };
export const Tenants = createContext<TenantLite[]>([]);

export function PickSite({ title, hint }: { title: string; hint: string }) {
  const tenants = useContext(Tenants).filter((t) => !t.id.startsWith("_"));
  const pathname = usePathname();
  const params = useSearchParams();
  return (
    <div className="panel empty">
      <Icon name="globe" size={26} />
      <h2 className="e-title" style={{ margin: 0 }}>{title}</h2>
      <div>{tenants.length ? hint : "No site has sent anything yet, or the list did not load."}</div>
      <div className="pick">
        {tenants.map((t) => (
          <Link key={t.id} className="ctl" href={screenHref(params, pathname, { tenant: t.id })}>
            <span className="dot" style={{ ["--dot" as string]: t.last === "now" ? "var(--ok)" : "var(--muted-ink)" }} />
            {t.name}
          </Link>
        ))}
        {tenants.length ? null : (
          <Link className="ctl" href={screenHref(params, "/", { tenant: "all" }) + "#guide"}>
            Connect your first site
          </Link>
        )}
      </div>
    </div>
  );
}

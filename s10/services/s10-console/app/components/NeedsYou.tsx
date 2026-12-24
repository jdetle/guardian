/* The first thing on the first screen: what needs a person now. */
import Link from "next/link";

import { Icon } from "@/app/components/Icon";
import { relTime, tenantName, windowLabel, type ScreenScope } from "@/lib/enums";
import { needs } from "@/lib/needs";
import { fetchAlerts, fetchIssues, fetchProductionIssues, listTenants } from "@/lib/s10";

const SHOWN = 5;
const LIMIT = { timeoutMs: 8_000 };
const TONE = { bad: "var(--bad)", warn: "var(--warn)", info: "var(--sev-info)" };

async function read(s: ScreenScope) {
  const all = s.tenant === "all";
  const sites = s.role === "operator" ? await listTenants(s, LIMIT).catch(() => null) : [];
  const mine = sites && (all ? sites : sites.filter((t) => t.tenant_id === s.tenant));
  const [alerts, issues] = await Promise.all([
    fetchAlerts(s).catch(() => null),
    all
      ? mine && s.role === "operator"
        ? fetchProductionIssues(mine.map((t) => t.tenant_id).filter((id) => !id.startsWith("_")), s.fromMs, s.toMs, LIMIT)
            .then((r) => r.issues.filter((i) => i.occurrence_kind === "bug"))
            .catch(() => null)
        : null
      : fetchIssues({ fromMs: s.fromMs, toMs: s.toMs, limit: 50 }, s)
          .then((rows) => rows.map((i) => ({ ...i, tenant: s.tenant })))
          .catch(() => null),
  ]);
  const own = alerts && (all ? alerts : alerts.filter((a) => a.tenant_id === s.tenant));
  return needs({ alerts: own, issues, sites: mine, fromMs: s.fromMs }, Date.now());
}

export async function NeedsYou({ scope: s }: { scope: ScreenScope }) {
  const { items, unread } = await read(s);
  const href = (path: string, extra: Record<string, string> = {}) =>
    `${path}?${new URLSearchParams({ role: s.role, tenant: s.tenant, win: s.win, ...extra })}`;
  const missing = unread.length ? `Could not read ${unread.join(" and ")}, so this may be incomplete.` : "";
  return (
    <section className="needs panel" aria-labelledby="needs-title">
      <div className="panel-head">
        <h2 className="panel-title" id="needs-title">Needs you</h2>
        <span className="muted">{items.length || ""}</span>
        <div className="spacer" />
        <span className="muted">last {windowLabel(s.win)}</span>
      </div>
      {items.length ? (
        <ul className="needs-list">
          {items.slice(0, SHOWN).map((n) => (
            <li key={n.id}>
              <Link href={href(n.to.path, n.to.extra)} style={{ ["--dot" as string]: TONE[n.tone] }}>
                <span className="dot" />
                <span className="what">{n.what}</span>
                <b>{n.title}</b>
                <span className="why">
                  {[n.tenant === "all" ? "" : tenantName(n.tenant), n.note, relTime(n.sinceMs)].filter(Boolean).join(" · ")}
                </span>
              </Link>
            </li>
          ))}
        </ul>
      ) : (
        <p className="needs-clear">
          <Icon name={missing ? "info" : "check"} size={17} />
          {missing || "Nothing needs you. No alert is firing, and no bug is new or back."}
        </p>
      )}
      {items.length > SHOWN || (items.length && missing) ? (
        <div className="panel-foot">
          {missing}
          {items.length > SHOWN ? (
            <span>{items.length - SHOWN} more in <Link href={href("/alerts")}>Alerts</Link> and <Link href={href("/bug")}>Bugs</Link>.</span>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}

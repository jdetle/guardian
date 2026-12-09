/* ============================================================================
   s10 Console — shell: nav rail, topbar, and the role / tenant / time-window
   switchers. State lives in the URL (?role=&tenant=&win=) so server components
   can read it and fetch live data. Ported from the design bundle's app.jsx.
   ============================================================================ */
"use client";

import Link from "next/link";
import { usePathname, useRouter, useSearchParams } from "next/navigation";
import {
  cloneElement,
  useEffect,
  useRef,
  useState,
  type ReactElement,
  type ReactNode,
} from "react";

import { CorrelationBar } from "@/app/components/CorrelationBar";
import { SavedViewsMenu } from "@/app/components/SavedViewsMenu";
import { Icon } from "@/app/components/Icon";
import {
  ROLES,
  WINDOWS,
  tenantName as displayTenant,
  type RoleKey,
} from "@/lib/enums";
import { signOut } from "@/app/actions/auth";

type TenantLite = { id: string; name: string; last?: string };

const NAV = [
  { id: "overview", label: "Overview", icon: "overview", href: "/" },
  { id: "signals", label: "Signals", icon: "signals", href: "/signals" },
  { id: "llm", label: "LLM cost", icon: "ask", href: "/llm" },
  { id: "funnel", label: "Funnel", icon: "funnel", href: "/funnel" },
  { id: "retention", label: "Retention", icon: "retention", href: "/retention" },
  { id: "perf", label: "Performance", icon: "clock", href: "/perf" },
  { id: "alerts", label: "Alerts", icon: "alert", href: "/alerts" },
  { id: "log-signals", label: "Signal logs", icon: "log", href: "/log-signals" },
  { id: "bug", label: "Bug context", icon: "bug", href: "/bug" },
  { id: "ask", label: "Ask", icon: "ask", href: "/ask" },
  { id: "analytics", label: "Analytics", icon: "retention", href: "/analytics" },
];
const NAV_OPS = [
  { id: "tenants", label: "Tenants", icon: "group", href: "/tenants" },
  { id: "admin", label: "Admin", icon: "admin", href: "/admin" },
  { id: "logs", label: "Logs", icon: "log", href: "/logs" },
  { id: "states", label: "States", icon: "layers", href: "/states" },
  { id: "dag", label: "DAG", icon: "branch", href: "/dag" },
  { id: "roadmap", label: "Roadmap", icon: "roadmap", href: "/roadmap" },
];
const SCREENS: Record<string, string> = {
  "/": "Overview",
  "/signals": "Signals Explorer",
  "/llm": "LLM cost",
  "/funnel": "Funnel",
  "/retention": "Retention",
  "/perf": "Performance",
  "/alerts": "Alerts",
  "/log-signals": "Signal logs",
  "/bug": "Bug context",
  "/ask": "Ask",
  "/analytics": "Analytics",
  "/tenants": "Tenants",
  "/admin": "Admin",
  "/logs": "Logs",
  "/states": "States",
  "/dag": "Decomposition DAG",
  "/roadmap": "Roadmap",
};

/* click-outside popover (ported from app.jsx) */
function Popover({
  trigger,
  children,
  align = "right",
  width = 240,
}: {
  trigger: ReactElement<{ onClick?: () => void }>;
  children: ReactNode;
  align?: "left" | "right";
  width?: number;
}) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const h = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", h);
    return () => document.removeEventListener("mousedown", h);
  }, [open]);
  return (
    <div ref={ref} style={{ position: "relative" }}>
      {cloneElement(trigger, { onClick: () => setOpen((o) => !o) })}
      {open ? (
        <div
          style={{
            position: "absolute",
            top: "calc(100% + 6px)",
            [align]: 0,
            zIndex: 60,
            width,
            background: "rgba(7,18,28,0.98)",
            border: "1px solid var(--line-strong)",
            borderRadius: "var(--radius-md)",
            boxShadow: "var(--shadow-pop)",
            padding: 6,
            backdropFilter: "blur(8px)",
            animation: "fade 120ms ease",
          }}
          onClick={() => setOpen(false)}
        >
          {children}
        </div>
      ) : null}
    </div>
  );
}

function MenuItem({
  active,
  icon,
  children,
  sub,
  onClick,
  dot,
}: {
  active?: boolean;
  icon?: string;
  children: ReactNode;
  sub?: ReactNode;
  onClick?: () => void;
  dot?: string;
}) {
  return (
    <div
      onClick={onClick}
      style={{
        display: "flex",
        alignItems: "center",
        gap: 9,
        padding: "7px 9px",
        borderRadius: 7,
        cursor: "pointer",
        background: active ? "var(--surface-3)" : "transparent",
        color: active ? "var(--ink)" : "var(--muted-ink)",
      }}
      onMouseEnter={(e) => {
        if (!active) e.currentTarget.style.background = "var(--surface-2)";
      }}
      onMouseLeave={(e) => {
        if (!active) e.currentTarget.style.background = "transparent";
      }}
    >
      {dot ? (
        <span style={{ width: 8, height: 8, borderRadius: 999, background: dot, flex: "none" }} />
      ) : null}
      {icon ? <Icon name={icon} size={14} /> : null}
      <span style={{ flex: 1 }}>
        {children}
        {sub ? (
          <span
            style={{
              display: "block",
              fontSize: 10.5,
              color: "var(--muted-ink)",
              letterSpacing: "0.04em",
            }}
          >
            {sub}
          </span>
        ) : null}
      </span>
      {active ? <Icon name="check" size={13} style={{ color: "var(--mustard)" }} /> : null}
    </div>
  );
}

export function ConsoleShell({
  user,
  tenants,
  bugCount,
  children,
}: {
  user: { name: string };
  tenants: TenantLite[];
  bugCount: number | null;
  children: ReactNode;
}) {
  const router = useRouter();
  const pathname = usePathname();
  const params = useSearchParams();

  const role = (params.get("role") as RoleKey) || "operator";
  const tenant = params.get("tenant") || "all";
  const win = params.get("win") || "24h";
  const selfOn = params.get("self") === "1";
  const roleMeta = ROLES[role] || ROLES.operator;

  // Build an href that preserves the current query while overriding some keys.
  const withParams = (updates: Record<string, string>) => {
    const next = new URLSearchParams(params.toString());
    for (const [k, v] of Object.entries(updates)) next.set(k, v);
    return `${pathname}?${next.toString()}`;
  };

  const go = (updates: Record<string, string>) => router.push(withParams(updates));

  // non-operator roles are single-tenant; force off "all".
  const setRole = (next: RoleKey) => {
    const updates: Record<string, string> = { role: next };
    if (next !== "operator" && tenant === "all") {
      updates.tenant = tenants[0]?.id || "all";
    }
    go(updates);
  };
  const setTenant = (next: string) => go({ tenant: next });
  const setWin = (next: string) => go({ win: next });
  const toggleSelf = () => go({ self: selfOn ? "0" : "1" });

  const activeHref = pathname === "/" ? "/" : "/" + (pathname.split("/")[1] || "");
  const screenName = SCREENS[activeHref] || "Console";
  const tenantLabel = displayTenant(tenant);

  return (
    <div className="app">
      {/* nav rail */}
      <nav className="rail">
        <Link href={withParamsHref(pathname, params, "/")} className="rail-brand">
          <div className="rail-mark">s10</div>
          <div>
            <div className="rail-name">s10 Console</div>
            <div className="rail-sub">telemetry</div>
          </div>
        </Link>

        <div className="rail-section">
          <div className="rail-section-label">Explore</div>
          {NAV.map((n) => (
            <Link
              key={n.id}
              href={withParamsHref(pathname, params, n.href)}
              className={"nav-item" + (activeHref === n.href ? " active" : "")}
            >
              <Icon name={n.icon} size={17} className="nav-ico" />
              {n.label}
              {n.id === "bug" && bugCount != null ? (
                <span
                  className="nav-badge"
                  style={{ color: "var(--c-clay)", borderColor: "rgba(200,90,60,0.3)" }}
                >
                  {bugCount}
                </span>
              ) : null}
            </Link>
          ))}
        </div>

        <div className="rail-section">
          <div className="rail-section-label">Operate</div>
          {NAV_OPS.map((n) => {
            const restrictedToOpAdmin =
              n.id === "admin" || n.id === "logs" || n.id === "tenants";
            const locked =
              restrictedToOpAdmin && (role === "query_key" || role === "viewer");
            if (locked) {
              const title =
                n.id === "logs"
                  ? "Logs requires Operator or Tenant Admin"
                  : "Admin is unavailable for query keys / viewers";
              return (
                <div key={n.id} className="nav-item locked" title={title}>
                  <Icon name={n.icon} size={17} className="nav-ico" />
                  {n.label}
                  <span className="nav-badge">
                    <Icon name="lock" size={10} />
                  </span>
                </div>
              );
            }
            return (
              <Link
                key={n.id}
                href={withParamsHref(pathname, params, n.href)}
                className={"nav-item" + (activeHref === n.href ? " active" : "")}
              >
                <Icon name={n.icon} size={17} className="nav-ico" />
                {n.label}
                {restrictedToOpAdmin && role !== "operator" ? (
                  <span className="nav-badge">
                    <Icon name="lock" size={10} />
                  </span>
                ) : null}
              </Link>
            );
          })}
          <div className="nav-item soon" style={{ cursor: "default" }} title="Coming soon">
            <Icon name="funnel" size={17} className="nav-ico" />
            Funnel
            <span className="nav-badge">soon</span>
          </div>
          <div className="nav-item soon" style={{ cursor: "default" }} title="Coming soon">
            <Icon name="retention" size={17} className="nav-ico" />
            Retention
            <span className="nav-badge">soon</span>
          </div>
        </div>

        <div className="rail-foot">
          <div className="who">
            <span className="who-av" />
            <div style={{ minWidth: 0 }}>
              <div className="who-name">{user.name}</div>
              <div className="who-meta mono">{roleMeta.label}</div>
            </div>
          </div>
          <form action={signOut}>
            <button className="rail-signout" type="submit" title="Sign out">
              <Icon name="external" size={13} /> Sign out
            </button>
          </form>
        </div>
      </nav>

      {/* main column */}
      <div className="col">
        <header className="topbar">
          <div className="crumb">
            <span className="crumb-dim">Console</span> / {screenName}
          </div>
          <div className="spacer" />

          <SavedViewsMenu />

          {/* tenant switcher */}
          <Popover
            align="right"
            width={250}
            trigger={
              <button className="ctl" title="Tenant">
                <Icon name="admin" size={14} />
                <span>{tenantLabel}</span>
                <Icon name="chevdown" size={13} />
              </button>
            }
          >
            <div
              style={{
                padding: "4px 9px 6px",
                fontSize: 10,
                letterSpacing: "0.14em",
                textTransform: "uppercase",
                color: "var(--muted-ink)",
              }}
            >
              Tenant
            </div>
            {role === "operator" ? (
              <MenuItem active={tenant === "all"} icon="layers" onClick={() => setTenant("all")}>
                All tenants
              </MenuItem>
            ) : null}
            {tenants.map((t) => (
              <MenuItem
                key={t.id}
                active={tenant === t.id}
                dot={t.last === "now" ? "var(--ok)" : "var(--muted-ink)"}
                sub={t.id}
                onClick={() => setTenant(t.id)}
              >
                {t.name}
              </MenuItem>
            ))}
            {role !== "operator" ? (
              <div
                style={{
                  padding: "6px 9px",
                  fontSize: 10.5,
                  color: "var(--mustard)",
                  display: "flex",
                  gap: 6,
                  alignItems: "center",
                }}
              >
                <Icon name="lock" size={11} />
                Single-tenant scope for this role
              </div>
            ) : null}
          </Popover>

          {/* time window */}
          <div className="seg">
            {WINDOWS.map((w) => (
              <button key={w.key} className={win === w.key ? "on" : ""} onClick={() => setWin(w.key)}>
                {w.key}
              </button>
            ))}
          </div>

          {/* self-telemetry toggle — the console's own data (s10-console) is
              hidden from cross-tenant views by default. */}
          <button
            className={"ctl" + (selfOn ? " on" : "")}
            onClick={toggleSelf}
            title={
              selfOn
                ? "Showing s10-console self-telemetry — click to hide"
                : "s10-console self-telemetry is hidden — click to show"
            }
            aria-pressed={selfOn}
          >
            <Icon name="beaker" size={14} />
            <span>self</span>
          </button>

          {/* role badge */}
          <Popover
            align="right"
            width={230}
            trigger={
              <button className={"role-badge role-" + role} title="RBAC role">
                <span className="role-dot" />
                <span
                  style={{
                    display: "flex",
                    flexDirection: "column",
                    lineHeight: 1.05,
                    alignItems: "flex-start",
                  }}
                >
                  <span>{roleMeta.label}</span>
                  <span className="role-cap">{roleMeta.cap}</span>
                </span>
                <Icon name="chevdown" size={13} style={{ marginLeft: 2 }} />
              </button>
            }
          >
            <div
              style={{
                padding: "4px 9px 6px",
                fontSize: 10,
                letterSpacing: "0.14em",
                textTransform: "uppercase",
                color: "var(--muted-ink)",
              }}
            >
              View as role
            </div>
            {(Object.entries(ROLES) as [RoleKey, { label: string; cap: string }][]).map(
              ([k, v]) => (
                <MenuItem key={k} active={role === k} sub={v.cap} onClick={() => setRole(k)}>
                  {v.label}
                </MenuItem>
              ),
            )}
            <div
              style={{
                padding: "7px 9px 4px",
                fontSize: 10.5,
                color: "var(--muted-ink)",
                borderTop: "1px solid var(--line)",
                marginTop: 4,
              }}
            >
              The UI degrades for lower roles — redacted IDs, no attribute filters, single-tenant
              scope.
            </div>
          </Popover>
        </header>

        <CorrelationBar />

        {/* scroll body — keyed so each screen/scope change remounts (fade-in) */}
        <div className="scroll" key={`${activeHref}|${role}|${tenant}|${win}|${params.get("trace") ?? ""}|${params.get("did") ?? ""}`}>
          {children}
        </div>
      </div>
    </div>
  );
}

/** href that preserves current query params while pointing at a new path. */
function withParamsHref(
  pathname: string,
  params: URLSearchParams,
  href: string,
): string {
  void pathname;
  const qs = params.toString();
  return qs ? `${href}?${qs}` : href;
}

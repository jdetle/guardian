/* The frame around every screen: the rail, the top bar, the finder and the
   keys. The site, the time range and the role live in the address, so the
   server reads them and a link carries them. */
"use client";

import Link, { useLinkStatus } from "next/link";
import { usePathname, useRouter, useSearchParams } from "next/navigation";
import { useEffect, useId, useRef, useState, useTransition, type ReactNode } from "react";

import { signOut } from "@/app/actions/auth";
import { CorrelationBar } from "@/app/components/CorrelationBar";
import { CostBanner } from "@/app/components/CostBanner";
import { Finder, KeySheet } from "@/app/components/Finder";
import { Icon } from "@/app/components/Icon";
import { Tenants, type TenantLite } from "@/app/components/PickSite";
import { SavedViewsMenu } from "@/app/components/SavedViewsMenu";
import type { Notice } from "@/lib/cloud";
import { ROLES, WINDOWS, tenantName as displayTenant, type RoleKey } from "@/lib/enums";
import type { Found } from "@/lib/finder";
import { GROUPS, SCREENS, isLocked, screenHref } from "@/lib/nav";

/** Filters that belong to one site. They mean nothing for the next one. */
const SITE_FILTERS = ["fsteps", "rcohort", "rreturn", "name", "kind", "trace", "did", "issue", "generation", "domain", "screen", "path", "lookback"];
const THEMES = [["", "Match this device"], ["light", "Light"], ["dark", "Dark"]] as const;

function Menu({
  label,
  className,
  trigger,
  up,
  children,
}: {
  label: string;
  className: string;
  trigger: ReactNode;
  up?: boolean;
  children: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const host = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const id = useId();
  useEffect(() => {
    if (!open) return;
    const panel = host.current?.querySelector<HTMLElement>('[role="menu"]');
    (panel?.querySelector<HTMLElement>('[aria-checked="true"]') ?? panel?.querySelector<HTMLElement>("button"))?.focus();
    const away = (e: PointerEvent) => {
      if (!host.current?.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("pointerdown", away);
    return () => document.removeEventListener("pointerdown", away);
  }, [open]);
  return (
    <div
      ref={host}
      className="pop-host"
      onKeyDown={(e) => {
        if (!open) return;
        if (e.key === "Escape") {
          e.stopPropagation();
          setOpen(false);
          button.current?.focus();
        }
        if (e.key === "ArrowDown" || e.key === "ArrowUp") {
          e.preventDefault();
          const items = [...(host.current?.querySelectorAll<HTMLElement>('[role="menu"] button') ?? [])];
          const at = items.indexOf(document.activeElement as HTMLElement);
          items[(at + (e.key === "ArrowDown" ? 1 : -1) + items.length) % items.length]?.focus();
        }
      }}
    >
      <button
        ref={button}
        type="button"
        className={className}
        aria-label={label}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        onClick={() => setOpen(!open)}
      >
        {trigger}
      </button>
      {open ? (
        <div id={id} className={"pop" + (up ? " up" : "")} role="menu" aria-label={label} onClick={() => setOpen(false)}>
          {children}
        </div>
      ) : null}
    </div>
  );
}

function MenuItem({ on, dot, sub, onClick, children }: {
  on: boolean;
  dot?: string;
  sub?: string;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <button type="button" className="pop-item" role="menuitemradio" aria-checked={on} onClick={onClick}>
      {dot ? <span className="dot" style={{ ["--dot" as string]: dot }} /> : null}
      <span>
        {children}
        {sub ? <small>{sub}</small> : null}
      </span>
      {on ? <Icon name="check" size={15} /> : null}
    </button>
  );
}

/** Says that a pressed link is on its way. */
function LinkWait() {
  const { pending } = useLinkStatus();
  return <span className={"nav-wait" + (pending ? " on" : "")} aria-hidden />;
}

export function ConsoleShell({
  user,
  tenants,
  bugCount,
  cost,
  theme: savedTheme,
  children,
}: {
  user: { name: string };
  tenants: TenantLite[];
  bugCount: number | null;
  cost: Notice | null;
  theme: string;
  children: ReactNode;
}) {
  const router = useRouter();
  const pathname = usePathname();
  const params = useSearchParams();
  const [waiting, startWaiting] = useTransition();
  const [sheet, setSheet] = useState<"find" | "keys" | null>(null);
  const [railOpen, setRailOpen] = useState(false);
  const [theme, setTheme] = useState(savedTheme);

  const role = (params.get("role") as RoleKey) || "operator";
  const tenant = params.get("tenant") || "all";
  const win = params.get("win") || "24h";
  const selfOn = params.get("self") === "1";
  const roleMeta = ROLES[role] || ROLES.operator;
  const activeHref = "/" + (pathname.split("/")[1] || "");

  const open = (href: string) => startWaiting(() => router.push(href));
  const go = (updates: Record<string, string>) => {
    const next = new URLSearchParams(params.toString());
    if (updates.tenant && updates.tenant !== tenant) for (const key of SITE_FILTERS) next.delete(key);
    for (const [k, v] of Object.entries(updates)) next.set(k, v);
    open(`${pathname}?${next}`);
  };
  // Only an operator can read every site at once.
  const setRole = (next: RoleKey) =>
    go({ role: next, ...(next !== "operator" && tenant === "all" ? { tenant: tenants[0]?.id || "all" } : {}) });
  const pickTheme = (next: string) => {
    setTheme(next);
    document.cookie = `s10_theme=${next}; path=/; max-age=${next ? 31_536_000 : 0}; samesite=lax`;
    if (next) document.documentElement.dataset.theme = next;
    else delete document.documentElement.dataset.theme;
  };
  const pick = ({ act }: Found) => {
    setSheet(null);
    if (act.kind === "scope") go(act.set);
    else open(screenHref(params, act.href, act.kind === "open" ? act.set : {}));
  };

  // The handler always sees the current screen, and the listener is added once.
  const onKey = useRef<(e: KeyboardEvent) => void>(() => {});
  const gAt = useRef(0);
  useEffect(() => {
    onKey.current = (e) => {
      const busy = document.querySelector("dialog[open]");
      if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "k") {
        if (busy) return;
        e.preventDefault();
        setSheet("find");
        return;
      }
      const target = e.target as HTMLElement;
      if (busy || e.metaKey || e.ctrlKey || e.altKey || e.repeat || target.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName)) return;
      const afterG = e.timeStamp - gAt.current < 1200;
      gAt.current = 0;
      if (afterG) {
        const screen = SCREENS.find((s) => s.key === e.key);
        if (screen && !isLocked(screen, role)) {
          e.preventDefault();
          open(screenHref(params, screen.href));
        }
        return;
      }
      const at = WINDOWS.findIndex((w) => w.key === win);
      if (e.key === "g") gAt.current = e.timeStamp;
      else if (e.key === "/") { e.preventDefault(); setSheet("find"); }
      else if (e.key === "?") setSheet("keys");
      else if (e.key === "[" && at > 0) go({ win: WINDOWS[at - 1].key });
      else if (e.key === "]" && at < WINDOWS.length - 1) go({ win: WINDOWS[at + 1].key });
      else if (e.key === "Escape") setRailOpen(false);
    };
  });
  useEffect(() => {
    const listen = (e: KeyboardEvent) => onKey.current(e);
    document.addEventListener("keydown", listen);
    return () => document.removeEventListener("keydown", listen);
  }, []);

  return (
    <Tenants.Provider value={tenants}>
      <div className="app">
        <a className="skip" href="#main">Skip to the screen</a>
        <nav className="rail" aria-label="Screens" data-open={railOpen} onClick={(e) => { if ((e.target as HTMLElement).closest("a")) setRailOpen(false); }}>
          <Link href={screenHref(params, "/")} className="rail-brand">
            <span className="rail-mark" aria-hidden>s10</span>
            <span className="rail-name">s10 Console</span>
          </Link>
          {GROUPS.map((group) => (
            <div className="rail-section" key={group.label}>
              <div className="rail-section-label">{group.label}</div>
              {group.screens.map((s) =>
                isLocked(s, role) ? (
                  <div key={s.href} className="nav-item locked" title={`${s.label} needs the Operator or Tenant Admin role`}>
                    <Icon name={s.icon} size={17} className="nav-ico" />
                    {s.label}
                    <span className="nav-badge"><Icon name="lock" size={12} /></span>
                  </div>
                ) : (
                  <Link
                    key={s.href}
                    href={screenHref(params, s.href)}
                    className={"nav-item" + (activeHref === s.href ? " active" : "")}
                    aria-current={activeHref === s.href ? "page" : undefined}
                  >
                    <Icon name={s.icon} size={17} className="nav-ico" />
                    {s.label}
                    <LinkWait />
                    {s.href === "/bug" && bugCount ? (
                      <span className="nav-badge" style={{ marginLeft: 0 }} title={`${bugCount} bug records in the last 24 hours`}>{bugCount.toLocaleString("en-US")}</span>
                    ) : null}
                  </Link>
                ),
              )}
            </div>
          ))}
          <div className="rail-foot">
            <Menu
              up
              label="Account and view"
              className="who"
              trigger={
                <>
                  <span className="who-av" aria-hidden>{user.name.trim().charAt(0).toUpperCase() || "?"}</span>
                  <span style={{ minWidth: 0, flex: 1 }}>
                    <span className="who-name" style={{ display: "block" }}>{user.name}</span>
                    <span className="who-meta">{roleMeta.label}</span>
                  </span>
                  <Icon name="chevdown" size={14} />
                </>
              }
            >
              <div className="pop-label">See the console as</div>
              {(Object.entries(ROLES) as [RoleKey, { label: string; cap: string }][]).map(([k, v]) => (
                <MenuItem key={k} on={role === k} sub={v.cap} onClick={() => setRole(k)}>{v.label}</MenuItem>
              ))}
              <div className="pop-label">Colors</div>
              {THEMES.map(([k, label]) => (
                <MenuItem key={k} on={theme === k} onClick={() => pickTheme(k)}>{label}</MenuItem>
              ))}
              <div className="pop-label">Data</div>
              <MenuItem on={selfOn} sub="The console also reports to s10" onClick={() => go({ self: selfOn ? "0" : "1" })}>Include the console’s own data</MenuItem>
              <form action={signOut} style={{ borderTop: "1px solid var(--line)", marginTop: 4, paddingTop: 4 }}>
                {/* The menu closes on a press, so this press must not reach it. */}
                <button className="pop-item" type="submit" onClick={(e) => e.stopPropagation()}>
                  <Icon name="external" size={15} /><span>Sign out</span>
                </button>
              </form>
            </Menu>
          </div>
        </nav>
        {railOpen ? <button type="button" className="rail-scrim" aria-label="Close the list of screens" onClick={() => setRailOpen(false)} /> : null}

        <div className="col">
          <header className="topbar">
            <button type="button" className="ctl ctl-icon menu-btn" aria-label="Screens" aria-expanded={railOpen} onClick={() => setRailOpen(true)}>
              <Icon name="menu" size={18} />
            </button>
            <button type="button" className="find" onClick={() => setSheet("find")}>
              <Icon name="search" size={15} />
              <span>Find a screen, site or id</span>
              <kbd className="kbd">/</kbd>
            </button>
            <div className="spacer" />
            <SavedViewsMenu />
            <Menu
              label={`Site: ${displayTenant(tenant)}`}
              className="ctl"
              trigger={<><Icon name="globe" size={15} /><span>{displayTenant(tenant)}</span><Icon name="chevdown" size={13} /></>}
            >
              <div className="pop-label">Site</div>
              {role === "operator" ? <MenuItem on={tenant === "all"} onClick={() => go({ tenant: "all" })}>All tenants</MenuItem> : null}
              {tenants.map((t) => (
                <MenuItem
                  key={t.id}
                  on={tenant === t.id}
                  dot={t.last === "now" ? "var(--ok)" : "var(--muted-ink)"}
                  sub={t.id === t.name ? undefined : t.id}
                  onClick={() => go({ tenant: t.id })}
                >
                  {t.name}
                </MenuItem>
              ))}
              <div className="pop-note">
                {role === "operator" ? "Green means a signal arrived in the last 10 minutes." : "This role reads one site at a time."}
              </div>
            </Menu>
            <div className="seg" role="group" aria-label="Time range">
              {WINDOWS.map((w) => (
                <button key={w.key} type="button" className={win === w.key ? "on" : ""} aria-pressed={win === w.key} title={`Last ${w.label}`} onClick={() => go({ win: w.key })}>
                  {w.key}
                </button>
              ))}
            </div>
            <div className={"waiting-line" + (waiting ? " on" : "")} role="status">
              {waiting ? <span className="sr-only">Loading</span> : null}
            </div>
          </header>

          {cost && role === "operator" ? <CostBanner notice={cost} href={screenHref(params, "/cost")} /> : null}
          <CorrelationBar />

          <main
            id="main"
            tabIndex={-1}
            className="scroll"
            key={`${activeHref}|${role}|${tenant}|${win}|${params.get("trace") ?? ""}|${params.get("did") ?? ""}`}
          >
            {children}
          </main>
        </div>
      </div>
      {sheet === "find" ? <Finder tenants={tenants} role={role} onPick={pick} onClose={() => setSheet(null)} /> : null}
      {sheet === "keys" ? <KeySheet onClose={() => setSheet(null)} /> : null}
    </Tenants.Provider>
  );
}

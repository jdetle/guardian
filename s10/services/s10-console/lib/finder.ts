/* What the finder offers for what a person typed. It is a pure function, so
   the tests can hold its order without a browser. */
import { WINDOWS, type RoleKey } from "./enums";
import { SCREENS, isLocked } from "./nav";

export type Found = {
  id: string;
  group: "Go to" | "Sites" | "Time" | "Look up";
  icon: string;
  label: string;
  note: string;
  act:
    | { kind: "screen"; href: string }
    | { kind: "scope"; set: Record<string, string> }
    | { kind: "open"; href: string; set: Record<string, string> };
};

/** A trace id or a visitor id: long, and only the characters ids use. */
const ID = /^(?=.*\d)[\w-]{12,128}$/;

/** 0 means no match. A match at the start of the name counts most. */
function score(query: string, name: string, more: string): number {
  if (!query) return 1;
  const n = name.toLowerCase();
  if (n.startsWith(query)) return 4;
  if (n.split(/[\s.-]+/).some((word) => word.startsWith(query))) return 3;
  if (n.includes(query)) return 2;
  return query.length > 1 && more.toLowerCase().includes(query) ? 1 : 0;
}

export function find(
  typed: string,
  tenants: { id: string; name: string }[],
  role: RoleKey,
): Found[] {
  const raw = typed.trim();
  const query = raw.toLowerCase();
  const rank = (rows: (Found & { more: string })[]) =>
    rows
      .map((row) => ({ row, points: score(query, row.label, row.more) }))
      .filter((r) => r.points > 0)
      .sort((a, b) => b.points - a.points)
      .map(({ row: { more: _more, ...row } }) => row as Found);

  const lookups: Found[] = [];
  if (ID.test(raw)) {
    lookups.push(
      { id: "trace", group: "Look up", icon: "link", label: "Open this trace", note: raw, act: { kind: "open", href: "/bug", set: { trace: raw } } },
      { id: "did", group: "Look up", icon: "user", label: "Follow this visitor", note: raw, act: { kind: "open", href: "/signals", set: { did: raw } } },
    );
  } else if (raw.length > 1) {
    lookups.push({ id: "name", group: "Look up", icon: "signals", label: "Signals with this exact name", note: raw, act: { kind: "open", href: "/signals", set: { name: raw } } });
  }

  const screens = rank(
    SCREENS.filter((s) => !isLocked(s, role)).map((s) => ({
      id: `go:${s.href}`, group: "Go to" as const, icon: s.icon, label: s.label, note: s.about, more: s.about,
      act: { kind: "screen" as const, href: s.href },
    })),
  );
  const sites = rank([
    ...(role === "operator" ? [{ id: "all", name: "All tenants" }] : []),
    ...tenants,
  ].map((t) => ({
    id: `site:${t.id}`, group: "Sites" as const, icon: "globe", label: t.name, note: t.id === t.name || t.id === "all" ? "" : t.id, more: t.id,
    act: { kind: "scope" as const, set: { tenant: t.id } },
  })));
  const times = rank(WINDOWS.map((w) => ({
    id: `win:${w.key}`, group: "Time" as const, icon: "clock", label: `Last ${w.label}`, note: w.key, more: w.key,
    act: { kind: "scope" as const, set: { win: w.key } },
  })));

  const isId = lookups.length === 2;
  return [
    ...(isId ? lookups : []),
    ...screens,
    ...(query ? sites : sites.slice(0, 6)),
    ...times,
    ...(isId ? [] : lookups),
  ];
}

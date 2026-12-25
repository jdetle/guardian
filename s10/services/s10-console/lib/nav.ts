/* The console's screens, grouped by the question each group answers. The rail,
   the finder and the browser tests all read this list, so a screen has one name
   everywhere. `key` is the letter that opens the screen after `g`. */
import type { RoleKey } from "./enums";

export type Screen = {
  href: string;
  label: string;
  icon: string;
  key?: string;
  /** What a person finds there, in one line. The finder shows and searches it. */
  about: string;
  /** Only an operator or a tenant admin can read it. */
  restricted?: true;
};

export const GROUPS: { label: string; screens: Screen[] }[] = [
  {
    label: "Now",
    screens: [
      { href: "/", label: "Your sites", icon: "overview", key: "s", about: "What needs you, and how every site is doing" },
      { href: "/alerts", label: "Alerts", icon: "alert", key: "a", about: "Rules that are firing, and uptime" },
    ],
  },
  {
    label: "Who is using it?",
    screens: [
      { href: "/analytics", label: "Traffic", icon: "globe", key: "t", about: "Pages, referrers, visitors and goals for one site" },
      { href: "/funnel", label: "Funnel", icon: "funnel", key: "f", about: "Where people stop on the way to a goal" },
      { href: "/retention", label: "Retention", icon: "retention", key: "r", about: "How many people come back" },
    ],
  },
  {
    label: "What went wrong?",
    screens: [
      { href: "/bug", label: "Bugs", icon: "bug", key: "b", about: "Errors grouped into issues, with the stack and the trace" },
      { href: "/machines", label: "Machines", icon: "clock", about: "Idle time and critical pressure from Guardian" },
      { href: "/perf", label: "Performance", icon: "clock", key: "p", about: "Slow and failing requests, and page speed" },
      { href: "/log-signals", label: "App logs", icon: "log", key: "l", about: "Log lines your apps send" },
      { href: "/logs", label: "Server logs", icon: "database", about: "Azure container and platform logs", restricted: true },
    ],
  },
  {
    label: "What does it cost?",
    screens: [
      { href: "/cost", label: "Cloud cost", icon: "metric", key: "o", about: "The hosting bill, its ceiling, and what to fix first", restricted: true },
      { href: "/llm", label: "AI cost", icon: "metric", key: "c", about: "Spend, tokens and reliability of every model call" },
      { href: "/ask", label: "Ask", icon: "ask", key: "k", about: "Pick a question, get a chart, pin it to a board" },
    ],
  },
  {
    label: "The data itself",
    screens: [
      { href: "/signals", label: "Signals", icon: "signals", key: "d", about: "Every record, with filters" },
      { href: "/tenants", label: "Tenants", icon: "group", about: "Everything that reports to s10", restricted: true },
      { href: "/roadmap", label: "Coverage", icon: "roadmap", about: "Which kinds of signal each site sends" },
      { href: "/admin", label: "Admin", icon: "admin", about: "Health, rejected records and removed personal data", restricted: true },
    ],
  },
];

export const SCREENS: Screen[] = GROUPS.flatMap((group) => group.screens);

/** The parts of the address that stay the same when the screen changes. */
const SCOPE_KEYS = ["role", "tenant", "win", "self", "trace", "did"];

export function screenHref(params: URLSearchParams, href: string, extra: Record<string, string> = {}): string {
  const scope = new URLSearchParams();
  for (const key of SCOPE_KEYS) {
    const value = params.get(key);
    if (value) scope.set(key, value);
  }
  for (const [key, value] of Object.entries(extra)) scope.set(key, value);
  const query = scope.toString();
  return query ? `${href}?${query}` : href;
}

export const isLocked = (screen: Screen, role: RoleKey) =>
  !!screen.restricted && (role === "query_key" || role === "viewer");

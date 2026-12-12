import type { AlertState } from "./s10";

export function summarizeAlerts(states: ReadonlyArray<Pick<AlertState, "status" | "last_eval_ms">> | null, now: number) {
  const firing = states?.filter((rule) => rule.status === "firing").length ?? 0;
  const newestEval = states?.reduce((newest, rule) => Math.max(newest, rule.last_eval_ms), 0) ?? 0;
  const stale = states?.some((rule) => now - rule.last_eval_ms > 15 * 60_000) ?? false;
  if (states == null) return { kind: "unavailable", firing, newestEval } as const;
  if (!states.length) return { kind: "awaiting", firing, newestEval } as const;
  if (stale) return { kind: "stale", firing, newestEval } as const;
  return { kind: firing > 0 ? "firing" : "clear", firing, newestEval } as const;
}

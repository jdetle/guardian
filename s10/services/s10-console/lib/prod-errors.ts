// Feed of errors happening in prod right now, for the Guardian menu bar app.
//
// The console holds the s10-query admin key server-side; Guardian holds only a
// separate read token (S10_CONSOLE_GUARDIAN_TOKEN) that unlocks this one feed.
// The feed lists open (or regressed) issues seen within the window, across
// every tenant except the console's own self-telemetry.

import { timingSafeEqual } from "node:crypto";

import { SELF_TENANT } from "@/lib/enums";
import type { IssueRecord } from "@/lib/s10";

export const DEFAULT_WINDOW_MIN = 60;
export const MAX_WINDOW_MIN = 24 * 60;
export const MAX_ERRORS = 100;

export type ProdError = {
  tenant: string;
  fingerprint: string;
  title: string;
  severity: string;
  count: number;
  affected_users: number;
  first_seen_ms: number;
  last_seen_ms: number;
  regressed: boolean;
  /** Absolute console URL that opens this issue's latest occurrence. */
  url: string;
};

export type ProdErrorsFeed = {
  generated_at_ms: number;
  window_ms: number;
  console_url: string;
  environment_scope: "production";
  tenants_checked: number;
  /** Tenants whose issue query failed; their errors are missing from `errors`. */
  tenant_failures: string[];
  errors: ProdError[];
  tenants_succeeded: number;
  has_more: boolean;
};

/** Parse `?window_min=`; anything invalid falls back to the default. */
export function parseWindowMin(raw: string | null): number {
  const n = raw == null ? NaN : Number(raw);
  if (!Number.isFinite(n) || n < 1) return DEFAULT_WINDOW_MIN;
  return Math.min(Math.floor(n), MAX_WINDOW_MIN);
}

/** Constant-time bearer check. An unset expected token never matches. */
export function bearerMatches(header: string | null, expected: string | undefined): boolean {
  if (!expected) return false;
  const m = /^Bearer\s+(.+)$/i.exec(header ?? "");
  if (!m) return false;
  const a = Buffer.from(m[1].trim());
  const b = Buffer.from(expected);
  return a.length === b.length && timingSafeEqual(a, b);
}

/** Tenants worth checking: active in the last 24h, minus the console itself. */
export function tenantsToCheck(tenants: { tenant_id: string; count: number }[]): string[] {
  return tenants
    .filter((t) => t.tenant_id !== SELF_TENANT && t.count > 0)
    .map((t) => t.tenant_id)
    .sort();
}

/**
 * Pure assembly: keep issues that are open (or regressed) and were last seen
 * inside the window, newest first, capped at MAX_ERRORS.
 */
export function buildFeed(input: {
  now: number;
  windowMs: number;
  consoleUrl: string;
  issuesByTenant: Map<string, (IssueRecord & { occurrence_kind?: "bug" | "generation" })[]>;
  failures: string[];
  hasMore?: boolean;
}): ProdErrorsFeed {
  const since = input.now - input.windowMs;
  const base = input.consoleUrl.replace(/\/$/, "");
  const errors: ProdError[] = [];
  for (const [tenant, issues] of input.issuesByTenant) {
    for (const i of issues) {
      const live = i.status === "open" || i.regressed;
      if (!live || i.last_seen_ms < since) continue;
      const qs = new URLSearchParams({ tenant, win: "24h", from: String(since), to: String(input.now) });
      const generation = i.occurrence_kind === "generation";
      if (generation) {
        qs.set("tab", "generations");
        qs.set("issue", i.fingerprint);
      }
      if (i.latest_signal_id) qs.set(generation ? "generation" : "signal", i.latest_signal_id);
      errors.push({
        tenant,
        fingerprint: i.fingerprint,
        title: i.title || "(unnamed issue)",
        severity: i.severity || "error",
        count: i.count,
        affected_users: i.affected_users,
        first_seen_ms: i.first_seen_ms,
        last_seen_ms: i.last_seen_ms,
        regressed: i.regressed,
        url: `${base}/${generation ? "llm" : "bug"}?${qs}`,
      });
    }
  }
  errors.sort((a, b) => b.last_seen_ms - a.last_seen_ms);
  return {
    generated_at_ms: input.now,
    window_ms: input.windowMs,
    console_url: base,
    environment_scope: "production",
    tenants_checked: input.issuesByTenant.size + input.failures.length,
    tenants_succeeded: input.issuesByTenant.size,
    has_more: !!input.hasMore || errors.length > MAX_ERRORS,
    tenant_failures: [...input.failures].sort(),
    errors: errors.slice(0, MAX_ERRORS),
  };
}

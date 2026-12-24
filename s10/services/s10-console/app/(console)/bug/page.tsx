import { headers } from "next/headers";

import { StartFeed } from "@/app/components/Guide";
import { BugContext, type BugView } from "@/app/components/BugContext";
import { BugList, type BugIssue } from "@/app/components/BugList";
import { ErrorState } from "@/app/components/charts";
import { TraceTree } from "@/app/components/TraceTree";
import { attributeFiltersForCorrelation, readCorrelation } from "@/lib/correlation";
import { resolveScope } from "@/lib/enums";
import { deriveFingerprint, issueGroupKey } from "@/lib/issue-grouping";
import {
  fetchIssues,
  fetchBugOccurrence,
  fetchTraceResult,
  queryEnvelopes,
  type EnvelopeRow,
  type Scope,
} from "@/lib/s10";

export const dynamic = "force-dynamic";

type SearchParams = Promise<Record<string, string | string[] | undefined>>;

function obj(v: unknown): Record<string, unknown> {
  return v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : {};
}
function arr<T = unknown>(v: unknown): T[] {
  return Array.isArray(v) ? (v as T[]) : [];
}
function str(v: unknown): string | undefined {
  return typeof v === "string" && v ? v : undefined;
}
function num(v: unknown): number | undefined {
  return typeof v === "number" ? v : undefined;
}

/** Reconstruct a crash view from a kind=bug envelope, tolerating schema drift. */
function toBugView(row: EnvelopeRow): BugView {
  const env = obj(row.envelope);
  const attrs = obj(env.attributes);
  const ctx = obj(env.context);
  const trace = obj(env.trace_context);
  const exception = obj(attrs.exception ?? attrs.error);
  const occ = env.occurred_at;
  const occurredAt =
    typeof occ === "number" ? occ : typeof occ === "string" ? Date.parse(occ) : row.ingested_at_ms;
  const domRaw = attrs.dom ?? attrs.dom_snapshot;
  const dom = domRaw && obj(domRaw).root ? (obj(domRaw) as BugView["dom"]) : undefined;

  return {
    signalId: row.signal_id,
    message:
      str(exception.message) ??
      str(attrs.message) ??
      str(env.name) ??
      "Unhandled error",
    severity: str(env.severity) ?? str(row.severity) ?? "error",
    handled: typeof attrs.handled === "boolean" ? (attrs.handled as boolean) : undefined,
    // Server-side fingerprinting writes bug.fingerprint; older emitters used
    // attributes.fingerprint — read both before the exception-type fallback.
    fingerprint:
      str(obj(env.bug).fingerprint) ?? str(attrs.fingerprint) ?? str(exception.type),
    tenant: str(row.tenant_id),
    environment: str(obj(env.resource).environment) ?? str(ctx.environment),
    release: str(attrs.release) ?? str(ctx.release),
    route: str(attrs.route) ?? str(ctx.route) ?? str(row.route),
    browser: str(ctx.browser) ?? str(attrs.browser),
    occurredAt: Number.isNaN(occurredAt) ? row.ingested_at_ms : occurredAt,
    traceId: str(trace.trace_id),
    count24h: num(attrs.count_24h),
    usersAffected: num(attrs.users_affected),
    correlatedVia: str(attrs.correlated_via),
    stack: arr(exception.stack ?? attrs.stack ?? attrs.stacktrace),
    breadcrumbs: arr(attrs.breadcrumbs),
    dom,
    logs: arr(attrs.logs ?? attrs.correlated_logs),
    envelope: row.envelope,
  };
}

/** Highest severity wins when collapsing occurrences into one issue. */
const SEV_RANK: Record<string, number> = {
  debug: 0,
  info: 1,
  warn: 2,
  warning: 2,
  error: 3,
  critical: 4,
  fatal: 5,
};

/**
 * Collapse kind=bug occurrences into per-(tenant, fingerprint) issues, newest
 * first — the same grouping /v1/issues applies server-side. Envelopes that
 * predate ingest fingerprinting derive the fingerprint ingest would have
 * assigned (lib/issue-grouping mirrors s10-core's fingerprint.rs), so legacy
 * and fingerprinted occurrences of one error land in one row. Raw messages
 * and exception types are never keys: messages split one issue per
 * interpolated id, exception types merge every TypeError into one.
 */
function groupIssues(rows: EnvelopeRow[]): BugIssue[] {
  const map = new Map<string, BugIssue>();
  for (const row of rows) {
    const v = toBugView(row);
    const env = obj(row.envelope);
    const fingerprint =
      str(obj(env.bug).fingerprint) ?? str(obj(env.attributes).fingerprint) ?? deriveFingerprint(env);
    const key = issueGroupKey(row.tenant_id, fingerprint);
    const existing = map.get(key);
    if (!existing) {
      map.set(key, {
        groupKey: key,
        tenant: row.tenant_id,
        signalId: v.signalId,
        message: v.message,
        severity: v.severity,
        fingerprint,
        release: v.release,
        route: v.route,
        count: 1,
        usersAffected: v.usersAffected,
        lastSeen: v.occurredAt,
      });
      continue;
    }
    existing.count += 1;
    if (typeof v.usersAffected === "number") {
      existing.usersAffected = Math.max(existing.usersAffected ?? 0, v.usersAffected);
    }
    if ((SEV_RANK[v.severity] ?? 0) > (SEV_RANK[existing.severity] ?? 0)) {
      existing.severity = v.severity;
    }
    // Newest occurrence becomes the representative the row drills into.
    if (v.occurredAt > existing.lastSeen) {
      existing.lastSeen = v.occurredAt;
      existing.signalId = v.signalId;
      existing.message = v.message;
      existing.route = v.route ?? existing.route;
      existing.release = v.release ?? existing.release;
    }
  }
  return [...map.values()].sort((a, b) => b.lastSeen - a.lastSeen);
}

export default async function BugPage({ searchParams }: { searchParams: SearchParams }) {
  const raw = await searchParams;
  const sp = await resolveScope(raw);
  const from = Number(raw.from);
  const to = Number(raw.to);
  const range = Number.isSafeInteger(from) && Number.isSafeInteger(to) &&
    from > 0 && to > from && to - from <= 30 * 86_400_000
    ? { fromMs: from, toMs: to }
    : { fromMs: sp.fromMs, toMs: sp.toMs };
  const corr = readCorrelation(raw);
  const scope: Scope = { role: sp.role, tenant: sp.tenant, includeSelf: sp.includeSelf };
  const redacted = sp.role === "viewer" || sp.role === "query_key";

  const signalParam = Array.isArray(raw.signal) ? raw.signal[0] : raw.signal;

  // Preserve scope/window params across list↔detail navigation; drop `signal`.
  const baseParams = new URLSearchParams();
  for (const [k, val] of Object.entries(raw)) {
    if (k === "signal" || val == null) continue;
    baseParams.set(k, Array.isArray(val) ? (val[0] ?? "") : val);
  }
  const baseQs = baseParams.toString();

  // Optional ?trace=<id> renders the span tree for that trace above the bug.
  const traceParam = typeof raw.trace === "string" ? raw.trace : undefined;
  const trace = traceParam && sp.role !== "viewer"
    ? await fetchTraceResult(traceParam, scope).catch(() => null)
    : null;
  const traceTree = !traceParam ? null : sp.role === "viewer" ?
    <p role="status">Trace details require additional access.</p> : !trace ?
    <p role="status">Trace unavailable. Check access or retry.</p> : (
      <>
        <p className="muted">The time window filters related bugs. The trace may include spans outside that window.</p>
        {trace.truncated && <p role="status">Partial trace. The query reached its result limit.</p>}
        <TraceTree traceId={traceParam} nodes={trace.nodes} />
      </>
    );

  // Detail view: a specific crash was selected from the list.
  if (signalParam) {
    const match = await fetchBugOccurrence(signalParam, scope).catch(() => null);
    if (match) {
      // Absolute links for the agent brief. The viewer's own request names the
      // host; a viewer-role row carries no signal_id, so it gets no link.
      const h = await headers();
      const host = (h.get("x-forwarded-host") ?? h.get("host"))?.split(",")[0].trim();
      const proto = h.get("x-forwarded-proto")?.split(",")[0].trim() ||
        (/^(localhost|127\.0\.0\.1|\[::1\])(:|$)/.test(host ?? "") ? "http" : "https");
      const traceId = str(obj(obj(match.envelope).trace_context).trace_id);
      const link = (extra: Record<string, string>) => host && match.signal_id
        ? `${proto}://${host}/bug?${new URLSearchParams({ tenant: match.tenant_id, signal: match.signal_id, ...extra })}`
        : undefined;
      return (
        <>
          {traceTree}
          <BugContext
            bug={toBugView(match)}
            redacted={redacted}
            backHref={baseQs ? `?${baseQs}` : "?"}
            issueUrl={link({})}
            traceUrl={traceId ? link({ trace: traceId }) : undefined}
          />
        </>
      );
    }
    return (
      <div className="page">
        <ErrorState message="Occurrence unavailable" />
        <a href={baseQs ? `?${baseQs}` : "?"}>Back to issues</a>
      </div>
    );
  }

  // Single-tenant scopes use the server-grouped issue list (with verdicts);
  // the cross-tenant operator view and the ?signal= drill-in still read raw
  // envelopes. Correlation filters (?trace=/?did=) also force the raw path —
  // issues are not correlation-filterable.
  const singleTenant = !!sp.tenant && sp.tenant !== "all";
  const correlated = !!(corr.traceId || corr.distinctId);
  const useIssues = singleTenant && !correlated;

  let rows: EnvelopeRow[] = [];
  let serverIssues: BugIssue[] | null = null;
  let error: string | null = null;
  try {
    if (useIssues) {
      const records = await fetchIssues(
        { ...range, limit: 200 },
        scope,
      );
      serverIssues = records.map((r) => ({
        groupKey: r.fingerprint || undefined,
        signalId: r.latest_signal_id || undefined,
        message: r.title || "(unnamed issue)",
        severity: r.severity || "error",
        fingerprint: r.fingerprint || undefined,
        count: r.count,
        usersAffected: r.affected_users,
        lastSeen: r.last_seen_ms,
        status: r.status,
        regressed: r.regressed,
        occurrencesHref: r.fingerprint.startsWith("ai-")
          ? `/llm?${new URLSearchParams({
              role: sp.role,
              tenant: sp.tenant,
              win: sp.win,
              tab: "generations",
              issue: r.fingerprint,
              generation: r.latest_signal_id,
              from: String(range.fromMs),
              to: String(range.toMs),
            })}`
          : undefined,
      }));
    }
    // Raw envelopes back the detail drill-in and the fallback list.
    if (!useIssues) {
      rows = await queryEnvelopes(
        {
          kind: "bug",
          ...range,
          limit: 500,
          order: "newest",
          attributeFilters: attributeFiltersForCorrelation(corr),
        },
        scope,
      );
    }
  } catch (e) {
    error = e instanceof Error ? e.message : String(e);
  }

  if (error) {
    return (
      <div className="page fade-in">
        <div className="row" style={{ gap: 10, marginBottom: 4 }}>
          <div className="eyebrow">Bug context</div>
        </div>
        <h1 className="page-h1">Bugs</h1>
        <div className="panel">
          <ErrorState message={error} />
        </div>
      </div>
    );
  }

  return (
    <>
      {traceTree}
      <BugList
        issues={serverIssues ?? groupIssues(rows)}
        redacted={redacted}
        baseQs={baseQs}
        tenant={sp.tenant}
        role={sp.role}
        canAct={useIssues && !redacted}
        start={<StartFeed id="errors" />}
      />
    </>
  );
}

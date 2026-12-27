import { coverage, DAY, type Sample } from "./coverage";
// Server-side client for the s10-query admin API. The admin bearer key never
// leaves the server — these helpers are only ever called from server
// components / route handlers.
//
// The console authenticates with a single S10_ADMIN_KEY (Operator). Role
// degradation is expressed with downgrade-only act-as headers:
//   x-s10-act-as         operator | tenant_admin | viewer
//   x-s10-act-as-tenant  required when an operator drops to a tenant-scoped role
// `query_key` is not a server-side act-as role, so it maps to `viewer` for data
// fetching while the UI still shows the query_key badge.

import { s10AdminKey, s10QueryUrl } from "@/lib/env";
import { SELF_TENANT, type RoleKey } from "@/lib/enums";

export type Scope = {
  role: RoleKey;
  tenant: string;
  /** Include the console's own self-telemetry (SELF_TENANT) in cross-tenant views. */
  includeSelf?: boolean;
};

/** Full row (operator / tenant_admin) or an anonymized row (viewer). */
export type EnvelopeRow = {
  tenant_id: string;
  signal_id?: string;
  kind: string;
  ingested_at_ms: number;
  envelope?: Record<string, unknown>;
  // anonymized-row fields (viewer, non-owned signals):
  anonymized?: boolean;
  route?: string;
  measurements?: Record<string, unknown>;
  severity?: string;
  span_status?: string;
};

export type GroupCount = { key: string; count: number };

export type TenantSummary = {
  tenant_id: string;
  /** Signals in the trailing 24h (`count_window_ms` on the response), not all-time. */
  count: number;
  first_seen_ms: number;
  last_seen_ms: number;
};

export type Rejection = {
  tenant_id: string;
  kind: string;
  name: string;
  reason: string;
  signal_id: string;
  distinct_combos: number;
  attribute_keys: string;
  rejected_at_ms: number;
};

export type ScrubEvent = {
  tenant_id: string;
  kind: string;
  signal_id: string;
  rule_label: string;
  hits: number;
  occurred_at_ms: number;
};

export type QueryFilters = {
  tenantId?: string;
  kind?: string;
  name?: string;
  fromMs?: number;
  toMs?: number;
  limit?: number;
  order?: "newest" | "oldest";
  /** Leave out automatic events (page leaves, uptime checks and the like). */
  reportOnly?: boolean;
  /** Whitelisted equality filters (e.g. trace_context.trace_id). */
  attributeFilters?: Record<string, string>;
};

export type GroupBy = "tenant" | "kind" | "name" | "hour" | "day" | "category";

/** Build the act-as headers for a downgraded scope. Operator → no headers. */
function actAsHeaders(scope?: Scope): Record<string, string> {
  if (!scope || scope.role === "operator") return {};
  const serverRole = scope.role === "query_key" ? "viewer" : scope.role;
  const h: Record<string, string> = { "x-s10-act-as": serverRole };
  if (scope.tenant && scope.tenant !== "all") h["x-s10-act-as-tenant"] = scope.tenant;
  return h;
}

function authHeaders(scope?: Scope): HeadersInit {
  return {
    "content-type": "application/json",
    authorization: `Bearer ${s10AdminKey()}`,
    ...actAsHeaders(scope),
  };
}

/** The tenant_id to send in a query body. "all" / undefined means cross-tenant. */
function effectiveTenantId(scope: Scope | undefined, override?: string): string | undefined {
  const t = override ?? scope?.tenant;
  return t && t !== "all" ? t : undefined;
}

/**
 * Whether to strip SELF_TENANT from a cross-tenant result. Only cross-tenant
 * views ("all" / unscoped) can contain self data; a specific-tenant view either
 * IS the self tenant (explicit opt-in) or cannot contain it, so we never filter
 * those. `includeSelf` is the explicit override (?self=1).
 */
function excludeSelf(scope: Scope | undefined): boolean {
  if (scope?.includeSelf) return false;
  const t = scope?.tenant;
  return !t || t === "all";
}

/** Subtract per-key counts of `self` from `all`, dropping keys that hit zero. */
function subtractGroups(all: GroupCount[], self: GroupCount[]): GroupCount[] {
  const selfByKey = new Map(self.map((g) => [g.key, g.count]));
  return all
    .map((g) => ({ key: g.key, count: g.count - (selfByKey.get(g.key) ?? 0) }))
    .filter((g) => g.count > 0);
}

function queryBody(f: QueryFilters, scope?: Scope): Record<string, unknown> {
  const body: Record<string, unknown> = {
    tenant_id: effectiveTenantId(scope, f.tenantId),
    kind: f.kind,
    name: f.name,
    from_ms: f.fromMs,
    to_ms: f.toMs,
    limit: f.limit ?? 100,
    order: f.order,
  };
  if (f.reportOnly ?? (f.kind === "page")) body.report_only = true;
  if (f.attributeFilters && Object.keys(f.attributeFilters).length > 0) {
    body.attribute_filters = f.attributeFilters;
  }
  return body;
}

/**
 * Per-call deadline. The Container Apps ingress holds a request open for 240s
 * before returning 504, and a server component awaiting that call blocks the
 * whole page for the duration. Every call gets a bounded wait; callers on the
 * render path (the layout's tenant switcher) pass a much shorter one.
 */
export const DEFAULT_TIMEOUT_MS = 30_000;

export type CallOptions = { timeoutMs?: number; signal?: AbortSignal };

class QueryResponseError extends Error {
  constructor(readonly status: number, message: string) {
    super(message);
  }
}

async function call<T>(path: string, init: RequestInit, opts: CallOptions = {}): Promise<T> {
  const timeoutMs = opts.timeoutMs ?? DEFAULT_TIMEOUT_MS;
  let res: Response;
  try {
    res = await fetch(`${s10QueryUrl()}${path}`, {
      ...init,
      cache: "no-store",
      signal: init.signal
        ? AbortSignal.any([init.signal, AbortSignal.timeout(timeoutMs)])
        : AbortSignal.timeout(timeoutMs),
    });
  } catch (e) {
    const name = e instanceof Error ? e.name : "";
    if (name === "TimeoutError" || name === "AbortError") {
      throw new Error(`s10-query ${path} → timed out after ${timeoutMs}ms`);
    }
    throw e;
  }
  if (!res.ok) {
    const detail = await res.text().catch(() => "");
    throw new QueryResponseError(res.status, `s10-query ${path} → ${res.status} ${detail.slice(0, 200)}`);
  }
  return res.json() as Promise<T>;
}

/** Flexible search over recorded envelopes (role-redacted server-side). */
export async function queryEnvelopes(f: QueryFilters, scope?: Scope, opts?: CallOptions): Promise<EnvelopeRow[]> {
  const data = await call<{ rows: EnvelopeRow[] }>("/v1/admin/query", {
    method: "POST",
    headers: authHeaders(scope),
    body: JSON.stringify(queryBody(f, scope)),
  }, opts);
  // The query API has no exclude filter, so self-telemetry is dropped here. The
  // server applied `limit` before this filter, so a self-heavy window may return
  // slightly fewer than `limit` rows — fine for the low volumes this console sees.
  return excludeSelf(scope) ? data.rows.filter((r) => r.tenant_id !== SELF_TENANT) : data.rows;
}

/** Grouped counts over recorded envelopes. */
export async function aggregateEnvelopes(
  f: QueryFilters,
  groupBy: GroupBy,
  scope?: Scope,
): Promise<GroupCount[]> {
  const fetchGroups = (tenantOverride?: string) =>
    call<{ groups: GroupCount[] }>("/v1/admin/aggregate", {
      method: "POST",
      headers: authHeaders(scope),
      body: JSON.stringify({
        ...queryBody(f, scope),
        group_by: groupBy,
        ...(tenantOverride ? { tenant_id: tenantOverride } : {}),
      }),
    }).then((d) => d.groups);

  const groups = await fetchGroups();
  if (!excludeSelf(scope)) return groups;
  // group_by tenant exposes the self bucket directly; drop it.
  if (groupBy === "tenant") return groups.filter((g) => g.key !== SELF_TENANT);
  // Otherwise the self contribution is folded into every bucket — fetch the
  // self-only breakdown and subtract it. Best-effort: on failure, leave totals.
  try {
    return subtractGroups(groups, await fetchGroups(SELF_TENANT));
  } catch {
    return groups;
  }
}

export type TimePoint = { t: number; count: number };

/** Parse an aggregate hour/day key into epoch ms. */
function bucketKeyToMs(key: string, bucket: "hour" | "day"): number {
  if (bucket === "day") return new Date(`${key}T00:00:00Z`).getTime();
  return new Date(key).getTime();
}

/**
 * Continuous timeseries via the aggregate endpoint (group_by hour|day). The
 * aggregate orders by count, and skips empty buckets — so we re-sort and fill
 * gaps with zeros across the requested range.
 */
export async function fetchTimeseries(
  opts: { fromMs: number; toMs: number; bucket: "hour" | "day"; kind?: string;name?:string },
  scope?: Scope,
): Promise<TimePoint[]> {
  const groups = await aggregateEnvelopes(
    { fromMs: opts.fromMs, toMs: opts.toMs, kind: opts.kind,name:opts.name, limit: 1000 },
    opts.bucket,
    scope,
  );
  const byMs = new Map<number, number>();
  for (const g of groups) {
    const ms = bucketKeyToMs(g.key, opts.bucket);
    if (!Number.isNaN(ms)) byMs.set(ms, g.count);
  }
  const stepMs = opts.bucket === "day" ? 86_400_000 : 3_600_000;
  const align = (ms: number) => Math.floor(ms / stepMs) * stepMs;
  const start = align(opts.fromMs);
  const end = align(opts.toMs);
  const out: TimePoint[] = [];
  for (let t = start; t <= end; t += stepMs) out.push({ t, count: byMs.get(t) || 0 });
  return out;
}

/** Per-tenant signal counts and first/last-seen (scoped by principal). */
export async function listTenants(scope?: Scope, opts?: CallOptions): Promise<TenantSummary[]> {
  const data = await call<{ tenants: TenantSummary[] }>(
    "/v1/admin/tenants",
    { method: "GET", headers: authHeaders(scope), signal: opts?.signal },
    opts,
  );
  return data.tenants;
}

/** Most recent rejected envelopes across all tenants (operator/admin only). */
export async function listRejections(limit = 50): Promise<Rejection[]> {
  const data = await call<{ rejections: Rejection[] }>(`/v1/admin/rejections?limit=${limit}`, {
    method: "GET",
    headers: authHeaders(),
  });
  return data.rejections;
}

/** Most recent PII-scrub events across all tenants (operator/admin only). */
export async function listScrubEvents(limit = 50): Promise<ScrubEvent[]> {
  const data = await call<{ scrub_events: ScrubEvent[] }>(`/v1/admin/scrub-events?limit=${limit}`, {
    method: "GET",
    headers: authHeaders(),
  });
  return data.scrub_events;
}

// ── /v1/log-signals — readable content of `log`-kind signals ─────────────────

/** One `log`-kind signal with its content lifted out of the envelope. */
export type LogSignal = {
  signal_id: string;
  tenant_id: string;
  occurred_at_ms: number;
  ingested_at_ms: number;
  severity?: string | null;
  category?: string | null;
  source?: string | null;
  message?: string | null;
  body?: unknown;
  stack?: string | null;
  structured_body?: unknown;
  attributes?: Record<string, unknown> | null;
};

/**
 * Read the actual content of the `log`-kind signals you ingest. Access is by
 * tenant ownership: an operator may read any tenant (or narrow with the scope's
 * tenant); a tenant-scoped key reads its own tenant's logs in full. Distinct
 * from {@link fetchAdminLogs}, which proxies Azure Monitor infra logs.
 */
export async function fetchLogSignals(
  opts: { fromMs?: number; toMs?: number; limit?: number; order?: "newest" | "oldest" },
  scope?: Scope,
): Promise<LogSignal[]> {
  const params = new URLSearchParams();
  if (opts.fromMs != null) params.set("from_ms", String(opts.fromMs));
  if (opts.toMs != null) params.set("to_ms", String(opts.toMs));
  params.set("limit", String(opts.limit ?? 200));
  if (opts.order) params.set("order", opts.order);
  // Operator with a specific tenant narrows the read; "all" omits it (cross-tenant).
  const tenant = effectiveTenantId(scope);
  if (tenant) params.set("tenant", tenant);
  const data = await call<{ logs: LogSignal[] }>(`/v1/log-signals?${params.toString()}`, {
    method: "GET",
    headers: authHeaders(scope),
  });
  return data.logs;
}

/** s10-query /health — DB reachability. Never throws. */
export async function health(): Promise<{ status: string; db: string }> {
  try {
    return await call<{ status: string; db: string }>("/health", { method: "GET" });
  } catch {
    return { status: "unreachable", db: "unreachable" };
  }
}

// ── /v1/admin/logs — Azure Monitor proxy (admin only) ────────────────────────

export type AdminLogQueryId =
  | "container_app_stdout"
  | "container_app_errors"
  | "activity_log_errors"
  | "app_traces";

export type AdminLogsRequest = {
  query_id: AdminLogQueryId;
  hours?: number;
  service?: string;
  limit?: number;
};

export type AdminLogRow = Record<string, unknown>;

export type AdminLogsResponse = {
  query_id: AdminLogQueryId;
  workspace_id: string;
  row_count: number;
  rows: AdminLogRow[];
};

/**
 * Curated KQL queries over the platform Log Analytics workspace.
 * Server-side only — uses the operator admin key. Returns an empty result on
 * `no_log_source` (workspace not mapped) so the UI can render an empty state
 * instead of an error.
 */
export async function fetchAdminLogs(req: AdminLogsRequest): Promise<AdminLogsResponse> {
  try {
    return await call<AdminLogsResponse>("/v1/admin/logs", {
      method: "POST",
      headers: authHeaders(),
      body: JSON.stringify(req),
    });
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e);
    // Any 404 means "no log source available": either s10-query returned
    // `no_log_source` (AZURE_MONITOR_WORKSPACE_MAP unconfigured), or the
    // deployed s10-query image predates the /v1/admin/logs route (version
    // skew). Both are non-fatal — render the EmptyState, not the scary
    // "Azure Monitor returned an error" banner (reserved for real 5xx).
    if (msg.includes("404")) {
      return { query_id: req.query_id, workspace_id: "", row_count: 0, rows: [] };
    }
    throw e;
  }
}

// ── /v1/alerts — alert rule states written by s10-sentinel ────────────────────

export type AlertState = {
  rule_id: string;
  tenant_id: string;
  status: "ok" | "firing";
  since_ms: number;
  last_value: number;
  last_eval_ms: number;
  last_notified_ms: number | null;
  title: string;
  severity: string;
  runbook_url: string;
  threshold: number;
  comparison: string;
};

/**
 * Current alert rule states (the "what is red right now" read). Operators see
 * every rule; scoped roles only rules pinned to their tenant. Firing history
 * is the alert.fired event stream under the `_platform` tenant.
 */
export async function fetchAlerts(scope?: Scope): Promise<AlertState[]> {
  const data = await call<{ data: { alerts: AlertState[] } }>(`/v1/alerts`, {
    method: "GET",
    headers: authHeaders(scope),
  });
  return data.data.alerts ?? [];
}

// ── /v1/llm/cost — LLM spend rollup over ai.usage events + ai.generation spans ─

export type LlmCostDim = "model" | "provider" | "model_provider" | "operation" | "day";
export type LlmCostRow = {
  key: string;
  calls: number;
  input_tokens: number;
  output_tokens: number;
  total_tokens: number;
  cost_usd: number;
};
export type LlmCostRollup = {
  dimension: string;
  rows: LlmCostRow[];
  totals: { calls: number; total_tokens: number; cost_usd: number };
};

/**
 * LLM cost rollup. Aggregates only — the endpoint returns no raw envelope, so
 * prompt/completion text never reaches the console (defense-in-depth alongside
 * the producer contract in lib/ingest.ts `aiUsage`).
 */
export async function fetchLlmCost(
  opts: { fromMs: number; toMs: number; groupBy?: LlmCostDim; limit?: number },
  scope?: Scope,
): Promise<LlmCostRollup> {
  const params = new URLSearchParams({
    group_by: opts.groupBy ?? "model",
    from_ms: String(opts.fromMs),
    to_ms: String(opts.toMs),
    limit: String(opts.limit ?? 25),
  });
  const tenant = effectiveTenantId(scope);
  if (tenant) params.set("tenant_id", tenant);
  const data = await call<{ data: LlmCostRollup }>(`/v1/llm/cost?${params}`, {
    method: "GET",
    headers: authHeaders(scope),
  });
  return data.data;
}

export const LLM_OPERATION_DIMS = ["service", "operation", "release", "model"] as const;
export type LlmOperationDim = (typeof LLM_OPERATION_DIMS)[number];

export type LlmOperationMetrics = {
  operations: number;
  completed: number;
  failed: number;
  retry_operations: number;
  recovered: number;
  attempts: number;
  operations_with_unknown_cost: number;
  attempts_missing_usage: number;
  measured_attempts: number;
  estimated_attempts: number;
  unknown_cost_attempts: number;
  measured_cost_usd: number;
  estimated_cost_usd: number;
  completion_rate: number | null;
  retry_recovery_rate: number | null;
  known_cost_per_completed_usd: number | null;
  first_output_avg_ms: number | null;
  first_output_samples: number;
  end_to_end_avg_ms: number | null;
  end_to_end_samples: number;
};

export type LlmOperationReport = {
  totals: LlmOperationMetrics;
  groups: {
    key: string;
    metrics: LlmOperationMetrics;
    sample_traces: { tenant_id: string; trace_id: string }[];
  }[];
};

export async function fetchLlmOperations(
  opts: { fromMs: number; toMs: number; groupBy: LlmOperationDim; service?: string; operation?: string },
  scope?: Scope,
): Promise<LlmOperationReport> {
  const params = new URLSearchParams({
    from_ms: String(opts.fromMs),
    to_ms: String(opts.toMs),
    group_by: opts.groupBy,
  });
  if (opts.service) params.set("service", opts.service);
  if (opts.operation) params.set("operation", opts.operation);
  const tenant = effectiveTenantId(scope);
  if (tenant) params.set("tenant", tenant);
  return call<LlmOperationReport>(`/v1/llm/operation-metrics?${params}`, {
    method: "GET",
    headers: authHeaders(scope),
  });
}

// ── /v1/llm/generations — Langfuse-style generation log ──────────────────────

export type GenerationRecord = {
  signal_id: string;
  tenant_id: string;
  occurred_at_ms: number;
  ingested_at_ms: number;
  provider: string;
  model: string;
  operation: string;
  service: string | null;
  release: string | null;
  input_tokens: number;
  output_tokens: number;
  total_tokens: number;
  cost_usd: number;
  cost_estimated: boolean;
  cost_source?: "measured" | "estimated" | "unknown";
  missing_usage?: boolean;
  attempt?: number | null;
  outcome?: string;
  first_output_ms?: number | null;
  duration_ms: number | null;
  status: string | null;
  trace_id: string | null;
  span_id: string | null;
  parent_span_id: string | null;
  operation_id?: string | null;
  text_redacted: boolean;
  /** Scrubbed text — present only for operator/tenant_admin reads. */
  prompt?: string | null;
  completion?: string | null;
};

/**
 * List `ai.generation` spans. The backend role-gates prompt/completion text:
 * viewer-scoped reads get metadata rows with `text_redacted: true`.
 */
export async function fetchGenerations(
  opts: {
    fromMs?: number;
    toMs?: number;
    model?: string;
    operation?: string;
    service?: string;
    release?: string;
    issue?: string;
    traceId?: string;
    limit?: number;
    offset?: number;
    order?: "newest" | "oldest";
  },
  scope?: Scope,
): Promise<GenerationRecord[]> {
  const params = new URLSearchParams();
  if (opts.fromMs != null) params.set("from_ms", String(opts.fromMs));
  if (opts.toMs != null) params.set("to_ms", String(opts.toMs));
  if (opts.model) params.set("model", opts.model);
  if (opts.operation) params.set("operation", opts.operation);
  if (opts.service) params.set("service", opts.service);
  if (opts.release) params.set("release", opts.release);
  if (opts.issue) params.set("issue", opts.issue);
  if (opts.traceId) params.set("trace_id", opts.traceId);
  params.set("limit", String(opts.limit ?? 50));
  if (opts.offset) params.set("offset", String(opts.offset));
  if (opts.order) params.set("order", opts.order);
  const tenant = effectiveTenantId(scope);
  if (tenant) params.set("tenant", tenant);
  const data = await call<{ generations: GenerationRecord[] }>(
    `/v1/llm/generations?${params}`,
    { method: "GET", headers: authHeaders(scope) },
  );
  return data.generations ?? [];
}

export type AiOperationStep = {
  service?: string | null;
  operation?: string | null;
  release?: string | null;
  signal_id: string;
  name: "ai.operation" | "ai.queue" | "ai.generation" | "ai.tool";
  trace_id: string | null;
  span_id: string | null;
  parent_span_id: string | null;
  started_at_ms: number | null;
  duration_ms: number | null;
  attempt: number | null;
  provider_request_id: string | null;
  outcome: string | null;
  status: string | null;
  failure_reason: string | null;
  http_status: number | null;
  queue_wait_ms: number | null;
  provider_latency_ms: number | null;
  first_output_ms: number | null;
  tool_ms: number | null;
};

export type AiOperationTrace = {
  operation_id: string;
  outcome: string | null;
  truncated: boolean;
  steps: AiOperationStep[];
};

type GenerationDetail = {
  generation: GenerationRecord;
  operation_trace?: AiOperationTrace | null;
};

export async function fetchGenerationDetail(
  signalId: string,
  scope?: Scope,
): Promise<GenerationDetail> {
  const params = new URLSearchParams();
  const tenant = effectiveTenantId(scope);
  if (tenant) params.set("tenant", tenant);
  const qs = params.size ? `?${params}` : "";
  return call<GenerationDetail>(
    `/v1/llm/generations/${encodeURIComponent(signalId)}${qs}`,
    { method: "GET", headers: authHeaders(scope) },
  );
}

/** One generation by signal id, same role-gated projection as the list. */
export async function fetchGeneration(
  signalId: string,
  scope?: Scope,
): Promise<GenerationRecord | null> {
  const data = await fetchGenerationDetail(signalId, scope);
  return data.generation ?? null;
}

type ProviderRequestMatch =
  | { operation_trace: AiOperationTrace | null; matched_signal_id: string }
  | "not_found"
  | "ambiguous";

export async function lookupProviderRequest(
  requestId: string,
  scope: Scope,
): Promise<ProviderRequestMatch> {
  const params = new URLSearchParams({ provider_request_id: requestId });
  const tenant = effectiveTenantId(scope);
  if (tenant) params.set("tenant", tenant);
  try {
    return await call<Exclude<ProviderRequestMatch, string>>(`/v1/llm/operations?${params}`, {
      method: "GET",
      headers: authHeaders(scope),
    });
  } catch (error) {
    if (error instanceof QueryResponseError) {
      if (error.status === 404) return "not_found";
      if (error.status === 409) return "ambiguous";
    }
    throw error;
  }
}

// ── /v1/issues — fingerprint-grouped bug issues within one tenant ────────────

export type IssueRecord = {
  fingerprint: string;
  title: string;
  count: number;
  first_seen_ms: number;
  last_seen_ms: number;
  affected_users: number;
  latest_signal_id: string;
  severity: string;
  status: "open" | "resolved" | "ignored";
  status_updated_ms: number;
  /** resolved issues seen again after their verdict. */
  regressed: boolean;
};

export type ProductionIssue = IssueRecord & { tenant: string; occurrence_kind: "bug" | "generation" };

export async function fetchProductionIssues(
  tenants: string[], fromMs: number, toMs: number, opts: CallOptions,
): Promise<{ issues: ProductionIssue[]; has_more: boolean }> {
  return call("/v1/issues/production", {
    method: "POST",
    headers: { ...authHeaders({ role: "operator", tenant: "all" }), "content-type": "application/json" },
    signal: opts.signal,
    body: JSON.stringify({ tenants, from_ms: fromMs, to_ms: toMs }),
  }, opts);
}

export async function fetchBugOccurrence(signal: string, scope: Scope): Promise<EnvelopeRow | null> {
  const params = new URLSearchParams();
  const tenant = effectiveTenantId(scope);
  if (tenant) params.set("tenant_id", tenant);
  try {
    const data = await call<{ row: EnvelopeRow }>(`/v1/bug-occurrences/${encodeURIComponent(signal)}?${params}`, {
      headers: authHeaders(scope),
    });
    return excludeSelf(scope) && data.row.tenant_id === SELF_TENANT ? null : data.row;
  } catch (error) {
    if (error instanceof QueryResponseError && error.status === 404) return null;
    throw error;
  }
}

/**
 * Sentry-style issue list: bug envelopes grouped server-side by fingerprint
 * (ingest auto-fingerprints bugs that arrive without one). Aggregates + ids
 * only — drill into the sample envelope for stacks/bodies.
 */
export async function fetchIssues(
  opts: { fromMs?: number; toMs?: number; limit?: number },
  scope?: Scope,
): Promise<IssueRecord[]> {
  const params = new URLSearchParams();
  if (opts.fromMs != null) params.set("from_ms", String(opts.fromMs));
  if (opts.toMs != null) params.set("to_ms", String(opts.toMs));
  if (opts.limit) params.set("limit", String(opts.limit));
  const tenant = effectiveTenantId(scope);
  if (tenant) params.set("tenant_id", tenant);
  const data = await call<{ data: { issues: IssueRecord[] } }>(`/v1/issues?${params}`, {
    method: "GET",
    headers: authHeaders(scope),
  });
  return data.data.issues ?? [];
}

/** Set the verdict on one issue group (open | resolved | ignored). */
export async function setIssueState(
  opts: { fingerprint: string; status: "open" | "resolved" | "ignored" },
  scope?: Scope,
): Promise<void> {
  const tenant = effectiveTenantId(scope);
  await call<{ ok: boolean }>(`/v1/issues/state`, {
    method: "POST",
    headers: { ...authHeaders(scope), "content-type": "application/json" },
    body: JSON.stringify({
      tenant_id: tenant ?? undefined,
      fingerprint: opts.fingerprint,
      status: opts.status,
    }),
  });
}

// ── /v1/metrics/aggregate — numeric percentiles within one tenant ────────────

export type MetricsRow = {
  key: string;
  count: number;
  error_count: number;
  avg: number;
  sum: number;
  p50: number;
  p95: number;
  p99: number;
};

/**
 * Numeric aggregation (count / error count / avg / sum / p50 / p95 / p99) over
 * one tenant's envelopes — the APM read path. `value` is `span_duration_ms`
 * (default) or `measurements.<key>`; `groupBy` is `attributes.<key>` or
 * `bucket:minute|hour|day` (bucket keys are epoch-ms strings). Aggregates
 * only; no envelope text transits here.
 */
export async function fetchMetricsAggregate(
  opts: {
    name: string;
    kind?: string;
    value?: string;
    groupBy?: string;
    fromMs?: number;
    toMs?: number;
    limit?: number;
  },
  scope?: Scope,
): Promise<MetricsRow[]> {
  const params = new URLSearchParams({ name: opts.name });
  if (opts.kind) params.set("kind", opts.kind);
  if (opts.value) params.set("value", opts.value);
  if (opts.groupBy) params.set("group_by", opts.groupBy);
  if (opts.fromMs != null) params.set("from_ms", String(opts.fromMs));
  if (opts.toMs != null) params.set("to_ms", String(opts.toMs));
  if (opts.limit) params.set("limit", String(opts.limit));
  const tenant = effectiveTenantId(scope);
  if (tenant) params.set("tenant_id", tenant);
  const data = await call<{ data: { rows: MetricsRow[] } }>(`/v1/metrics/aggregate?${params}`, {
    method: "GET",
    headers: authHeaders(scope),
  });
  return data.data.rows ?? [];
}

// ── /v1/retention — cohort × period matrix within one tenant ─────────────────

export type RetentionMatrix = {
  granularity: string;
  period_labels: number[];
  cohorts: { cohort: string; sizes: number[] }[];
};

/**
 * Cohort retention for one tenant: identities bucketed by the period of their
 * first `cohortEvent`; `sizes[i]` counts how many were active in period `i`
 * (index 0 = cohort size). Counts only; no envelope rows transit here.
 *
 * Like funnel/breakdown, the store runs within a single tenant — operators pin
 * it via `tenant_id`, scoped roles are forced to their own.
 */
export async function fetchRetention(
  opts: {
    cohortEvent: string;
    /** Return event name; omit (or "any") to count any activity as a return. */
    returnEvent?: string;
    granularity?: "day" | "week";
    periods?: number;
    fromMs?: number;
  },
  scope?: Scope,
): Promise<RetentionMatrix> {
  const params = new URLSearchParams({ cohort_event: opts.cohortEvent });
  if (opts.returnEvent && opts.returnEvent !== "any") params.set("return_event", opts.returnEvent);
  if (opts.granularity) params.set("granularity", opts.granularity);
  if (opts.periods) params.set("periods", String(opts.periods));
  if (opts.fromMs != null) params.set("from_ms", String(opts.fromMs));
  const tenant = effectiveTenantId(scope);
  if (tenant) params.set("tenant_id", tenant);
  const data = await call<{ data: RetentionMatrix }>(`/v1/retention?${params}`, {
    method: "GET",
    headers: authHeaders(scope),
  });
  return data.data;
}

// ── /v1/breakdown — dimensional counts within one tenant ─────────────────────

/**
 * A breakdown dimension: a static column or a dynamic nested key under
 * `attributes.<key>` or `context.<key>` (the browser SDK puts `pathname` /
 * `referrer` under `context`). `identity.*` is intentionally not groupable.
 */
export type BreakdownDim =
  | "page_path"
  | "name"
  | "category"
  | "source"
  | "kind"
  | "received_via"
  | `attributes.${string}`
  | `context.${string}`;

/**
 * Dimensional breakdown of signal counts for one tenant — e.g. top pages by
 * `attributes.pathname` or top referrers by `attributes.referrer` over
 * `kind=page`. Counts only; no raw envelope rows transit here.
 *
 * The endpoint runs within a single tenant (the store has no cross-tenant
 * path), so a tenant must be in scope — operators pin it via `tenant_id`,
 * scoped roles are forced to their own. Callers should not invoke this for the
 * cross-tenant "all" scope.
 */
export async function breakdown(
  opts: {
    kind: string;
    dim: BreakdownDim;
    fromMs: number;
    toMs: number;
    limit?: number;
    /**
     * What each row counts. "events" (default) is `count(*)`; "uniques" is an
     * exact distinct-count of identities per key (`distinct_id`, or `anonymous_id` when that is missing) — computed in
     * Postgres with `count(distinct …)`, no ClickHouse `uniqExact` required.
     */
    measure?: "events" | "uniques";
  },
  scope?: Scope,
): Promise<GroupCount[]> {
  const params = new URLSearchParams({
    kind: opts.kind,
    dim: opts.dim,
    from_ms: String(opts.fromMs),
    to_ms: String(opts.toMs),
    limit: String(opts.limit ?? 25),
  });
  if (opts.measure) params.set("measure", opts.measure);
  const tenant = effectiveTenantId(scope);
  if (tenant) params.set("tenant_id", tenant);
  const data = await call<{ data: { dimension: string; rows: GroupCount[] } }>(
    `/v1/breakdown?${params}`,
    { method: "GET", headers: authHeaders(scope) },
  );
  return data.data.rows ?? [];
}

// ── /v1/funnel — step conversion within one tenant ───────────────────────────

/** One funnel step: distinct identities reaching it, and conversion ratios. */
export type FunnelStep = {
  name: string;
  count: number;
  /** Fraction of the previous step's identities that reached this one (0–1). */
  pct_of_prev: number;
  /** Fraction of the first step's identities that reached this one (0–1). */
  pct_of_start: number;
};

export type FunnelResult = {
  windowHours: number;
  steps: FunnelStep[];
};

/**
 * Step-conversion funnel for one tenant: the count of distinct identities that
 * reach each ordered event, where each step must follow the previous within
 * `windowHours` of the first step. 2–8 steps. Counts only; no envelope rows
 * transit here.
 *
 * Like breakdown, the store runs within a single tenant, so a tenant must be in
 * scope — operators pin it via `tenant_id`, scoped roles are forced to their
 * own. Not meaningful for the cross-tenant "all" scope.
 */
export async function funnel(
  opts: { steps: string[]; windowHours?: number; fromMs: number; toMs: number },
  scope?: Scope,
): Promise<FunnelResult> {
  const params = new URLSearchParams({
    steps: opts.steps.join(","),
    window_hours: String(opts.windowHours ?? 24),
    from_ms: String(opts.fromMs),
    to_ms: String(opts.toMs),
  });
  const tenant = effectiveTenantId(scope);
  if (tenant) params.set("tenant_id", tenant);
  const data = await call<{
    data: { window_hours: number; steps: FunnelStep[] };
  }>(`/v1/funnel?${params}`, { method: "GET", headers: authHeaders(scope) });
  return { windowHours: data.data.window_hours, steps: data.data.steps ?? [] };
}

// ── /v1/trace/:trace_id — span tree for one trace ────────────────────────────

export type TraceNode = {
  service?: string | null;
  signal_id?: string;
  tenant_id?: string;
  kind: string;
  name?: string;
  span_id?: string | null;
  parent_span_id?: string | null;
  start_time?: number | null;
  end_time?: number | null;
  status?: string | null;
  span_kind?: string | null;
  ingested_at_ms: number;
  attributes?: Record<string, unknown>;
};

/**
 * Fetch all signals in one trace. The trace_id is path-encoded; the constant
 * `/v1/trace/` prefix is asserted by the adversarial tests so a hostile id can
 * never redirect to another endpoint. For non-operator scopes we also drop any
 * foreign-tenant node defensively, in case the backend ever joins a shared
 * trace_id across tenants.
 */
export async function fetchTrace(traceId: string, scope?: Scope): Promise<TraceNode[]> {
  return (await fetchTraceResult(traceId, scope)).nodes;
}

export async function fetchTraceResult(traceId: string, scope?: Scope) {
  const data = await call<{ meta?: { truncated?: boolean }; data: { nodes: TraceNode[] } }>(
    `/v1/trace/${encodeURIComponent(traceId)}`,
    { method: "GET", headers: authHeaders(scope) },
  );
  const nodes = data.data.nodes;
  if (!Array.isArray(nodes)) throw new Error("Missing trace nodes");
  const ownTenant = effectiveTenantId(scope);
  return {
    nodes: ownTenant ? nodes.filter(n => n.tenant_id === ownTenant) : nodes,
    truncated: data.meta?.truncated === true,
  };
}

// ── /v1/correlate — cross-signal pivot for a trace_id / distinct_id ──────────

export type CorrelationResult = {
  anchor: { type: "trace_id" | "distinct_id"; value: string };
  by_kind: Record<string, EnvelopeRow[]>;
  summary: { kind_breakdown: Record<string, number>; total: number };
};

/**
 * Pivot every signal sharing a trace_id or distinct_id by kind. The anchor id
 * travels as a URL-encoded query param (never the path), and tenant scope is
 * pinned via `tenant_id` + act-as headers. distinct_id pivots are rejected
 * server-side for viewers (attribute_filters_forbidden).
 */
export async function fetchCorrelation(
  opts: { pivot: "trace_id" | "distinct_id"; id: string; fromMs?: number; toMs?: number },
  scope?: Scope,
): Promise<CorrelationResult> {
  const params = new URLSearchParams({ [opts.pivot]: opts.id });
  if (opts.fromMs != null) params.set("from_ms", String(opts.fromMs));
  if (opts.toMs != null) params.set("to_ms", String(opts.toMs));
  const tenant = effectiveTenantId(scope);
  if (tenant) params.set("tenant_id", tenant);
  const res = await call<{ meta: { anchor: CorrelationResult["anchor"] }; data: Omit<CorrelationResult, "anchor"> }>(
    `/v1/correlate?${params}`,
    { method: "GET", headers: authHeaders(scope) },
  );
  return { anchor: res.meta.anchor, ...res.data };
}

export async function fetchTenantSparks(tenants: { tenant_id: string }[]): Promise<number[][]> {
  if (!tenants.length) return [];
  try {
    const data = await call<{ series: Record<string, number[]> }>("/v1/tenant-daily-volume", {
      headers: authHeaders({ role: "operator", tenant: "all" }),
    }, { timeoutMs: 18_000 });
    return tenants.map(({ tenant_id }) => Object.hasOwn(data.series, tenant_id)
      ? data.series[tenant_id] : Array<number>(15).fill(0));
  } catch {
    return tenants.map(() => []);
  }
}

type EvalCounts = { passed: number; failed: number; unscored: number; errors: number };

export async function evalTile(range: { fromMs: number; toMs: number }, scope: Scope) {
  const params = new URLSearchParams({ from_ms: String(range.fromMs), to_ms: String(range.toMs) });
  const tenant = effectiveTenantId(scope);
  if (tenant) params.set("tenant", tenant);
  const unavailable = { value: "Unavailable", detail: "Evaluation query failed" };
  const counts = await call<EvalCounts>(`/v1/llm/evals?${params}`, {
    method: "GET", headers: authHeaders(scope),
  }).catch(() => null);
  if (!counts) return unavailable;
  const { passed, failed, unscored, errors } = counts;
  if (![passed, failed, unscored, errors].every(n => Number.isSafeInteger(n) && n >= 0)) return unavailable;
  const scored = passed + failed;
  const total = scored + unscored + errors;
  if (!total) return { value: "—", detail: "No evaluations in this window" };
  return {
    value: scored ? `${(100 * passed / scored).toFixed(1)}%` : "Unscored",
    detail: `${passed}/${scored} passed · ${(100 * scored / total).toFixed(1)}% coverage · ${unscored} unscored · ${errors} errors`,
  };
}

/** Technical signal volume only. Never query event names or visitor identities. */
export async function signalCoverage(scope: Scope, kind: string, to_ms: number) {
  const tenant = effectiveTenantId(scope);
  if (!tenant || tenant === "all") throw Error("Select one tenant");
  const window = { tenant, from_ms: to_ms - DAY, to_ms };
  const params = new URLSearchParams({
    tenant_id: tenant, dim: "kind", kind, limit: "100",
    from_ms: String(window.from_ms), to_ms: String(to_ms),
  });
  const sample = await call<Sample>(`/v1/breakdown?${params}`,
    { method: "GET", headers: authHeaders(scope) }, { timeoutMs: 5000 });
  const rows = coverage(sample, window);
  if ([...rows.keys()].some(key => key !== kind)) throw Error("Unexpected kind");
  return rows.get(kind) ?? 0;
}

// Return null only for a pre-site-report Query deployment. Authorization,
// timeout and database errors must remain visible to the report.
export async function fetchSiteReport(scope: Scope, fromMs: number, toMs: number, goal: string) {
  const params = new URLSearchParams({tenant_id: scope.tenant, from_ms:String(fromMs), to_ms:String(toMs), goal});
  try {
    const {data} = await call<{data: import("./sites").Report}>("/v1/site-report?"+params, {headers:authHeaders(scope)});
    if (!data || !Number.isFinite(data.pages)) throw new Error("Invalid site report");
    // SQL reports encode the trend bucket index as a number.
    return {...data, trend:data.trend?.map(row=>({...row,key:String(row.key)})),goals:goal?data.goals:undefined};
  } catch (e) {
    if (e instanceof QueryResponseError && e.status === 404) return null;
    throw e;
  }
}

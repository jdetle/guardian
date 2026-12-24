/* ============================================================================
   Mock s10-query — a faithful in-memory stand-in for services/s10/s10-query.

   The console fetches all data server-side (Next server components → fetch →
   S10_QUERY_URL), so Playwright's page.route cannot intercept it. Instead we run
   this tiny HTTP server and point S10_QUERY_URL at it. It implements the exact
   subset the console calls, mirroring the real handlers:
     POST /v1/admin/query        — filtered rows, role-redacted
     POST /v1/admin/aggregate    — grouped counts (tenant|kind|name|category|hour|day)
     GET  /v1/admin/tenants      — per-tenant summaries
     GET  /v1/admin/rejections   — recent rejected envelopes
     GET  /v1/admin/scrub-events — recent PII-scrub events
     GET  /health                — DB reachability
   Act-as headers (x-s10-act-as / x-s10-act-as-tenant) drive tenant scoping and
   viewer redaction, so the console's RBAC paths are exercised end-to-end.

   Run: PORT=4555 bun e2e/mock/server.ts
   ============================================================================ */
import { buildCorpus, FLAGSHIP_TRACE_ID, flagshipTrace, type Envelope } from "../fixtures/corpus";

const PORT = Number(process.env.MOCK_S10_PORT ?? process.env.PORT ?? 4555);
const bootMs = Date.now();
const corpus = buildCorpus(bootMs);

// In-memory issue verdicts for the /v1/issues mock (tenant|fingerprint key).
const issueStates = new Map<string, { status: string; updated_ms: number }>();

type Role = "operator" | "tenant_admin" | "viewer";

type Principal = { role: Role; tenant?: string };

function principalOf(req: Request): Principal {
  const role = (req.headers.get("x-s10-act-as") as Role) || "operator";
  const tenant = req.headers.get("x-s10-act-as-tenant") || undefined;
  return { role, tenant };
}

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", "access-control-allow-origin": "*" },
  });
}

function requireAdmin(req: Request): Response | null {
  const auth = req.headers.get("authorization") || "";
  if (!auth.startsWith("Bearer ") || auth.length < 8) return json({ error: "unauthorized" }, 401);
  return null;
}

/* ── fuzz_route: mirror of s10-core rbac::fuzz_route for viewer redaction ──── */
function looksLikeId(seg: string): boolean {
  if (/^\d+$/.test(seg)) return true; // all digits
  if (seg.length === 36 && seg.split("-").length === 5) return true; // uuid
  if (seg.length >= 16 && /^[0-9a-fA-F]+$/.test(seg)) return true; // long hex
  if (seg.length === 26 && /^[0-9a-zA-Z]+$/.test(seg) && /\d/.test(seg)) return true; // ulid
  if (seg.length >= 12 && /\d/.test(seg) && /^[0-9a-zA-Z_-]+$/.test(seg)) return true; // long mixed
  return false;
}
function fuzzRoute(nameRaw: string): string {
  const name = nameRaw.split("?")[0].split("#")[0];
  if (!name.startsWith("/")) return name;
  return name
    .split("/")
    .map((seg) => (seg && looksLikeId(seg) ? ":id" : seg))
    .join("/");
}

/* ── filtering ────────────────────────────────────────────────────────────── */
type QueryBody = {
  tenant_id?: string;
  kind?: string;
  name?: string;
  from_ms?: number;
  to_ms?: number;
  limit?: number;
  order?: "newest" | "oldest";
  group_by?: string;
};

function effectiveTenant(p: Principal, body: QueryBody): string | undefined {
  // Tenant-scoped principals are pinned to their act-as tenant regardless of body.
  if (p.role !== "operator" && p.tenant) return p.tenant;
  return body.tenant_id || undefined;
}

function filtered(p: Principal, body: QueryBody): Envelope[] {
  const tenant = effectiveTenant(p, body);
  return corpus.envelopes.filter((e) => {
    if (tenant && e.tenant_id !== tenant) return false;
    if (body.kind && e.kind !== body.kind) return false;
    if (body.name && e.name !== body.name) return false;
    if (typeof body.from_ms === "number" && e.ingested_at_ms < body.from_ms) return false;
    if (typeof body.to_ms === "number" && e.ingested_at_ms > body.to_ms) return false;
    return true;
  });
}

/* ── redaction (mirror of rbac::redact_rows) ─────────────────────────────── */
function fullRow(e: Envelope) {
  return {
    tenant_id: e.tenant_id,
    signal_id: e.signal_id,
    kind: e.kind,
    ingested_at_ms: e.ingested_at_ms,
    envelope: e.envelope,
  };
}
function anonymizedRow(e: Envelope) {
  const env = e.envelope as Record<string, unknown>;
  const span = (env.span as { status?: string } | undefined) ?? undefined;
  const nameOrRoute = (env.route as string) ?? (env.name as string) ?? "";
  return {
    tenant_id: e.tenant_id,
    kind: e.kind,
    ingested_at_ms: e.ingested_at_ms,
    anonymized: true,
    route: nameOrRoute ? fuzzRoute(nameOrRoute) : undefined,
    measurements: typeof env.measurements === "object" ? env.measurements : undefined,
    severity: e.severity,
    span_status: span?.status,
  };
}

/* ── aggregation ─────────────────────────────────────────────────────────── */
const HOUR = 3_600_000;
const DAY = 86_400_000;

function bucketKey(ms: number, by: "hour" | "day"): string {
  if (by === "day") {
    const d = new Date(Math.floor(ms / DAY) * DAY);
    return d.toISOString().slice(0, 10); // YYYY-MM-DD
  }
  return new Date(Math.floor(ms / HOUR) * HOUR).toISOString(); // aligned ISO hour
}

function aggregate(p: Principal, body: QueryBody): { key: string; count: number }[] {
  const rows = filtered(p, body);
  const by = body.group_by ?? "kind";
  const counts = new Map<string, number>();
  const keyOf = (e: Envelope): string => {
    switch (by) {
      case "tenant": return e.tenant_id;
      case "kind": return e.kind;
      case "category": return e.category;
      case "name": return p.role === "viewer" ? fuzzRoute(e.name) : e.name;
      case "hour": return bucketKey(e.ingested_at_ms, "hour");
      case "day": return bucketKey(e.ingested_at_ms, "day");
      default: return e.kind;
    }
  };
  for (const e of rows) counts.set(keyOf(e), (counts.get(keyOf(e)) ?? 0) + 1);
  // Real server orders by count DESC and skips empty buckets.
  return [...counts.entries()]
    .map(([key, count]) => ({ key, count }))
    .sort((a, b) => b.count - a.count);
}

/* ── handlers ────────────────────────────────────────────────────────────── */
async function handle(req: Request): Promise<Response> {
  const url = new URL(req.url);
  const path = url.pathname;

  if (path === "/health") return json({ status: "ok", db: "ok" });

  const unauth = requireAdmin(req);
  if (unauth) return unauth;
  const p = principalOf(req);

  if (path === "/v1/correlate" && url.searchParams.get("trace_id") === "trace-a" &&
      url.searchParams.get("tenant_id") === "rust-blog" && p.role !== "viewer") {
    return json({ meta: { anchor: { type: "trace_id", value: "trace-a" } },
      data: { by_kind: { log: [{ kind: "log", tenant_id: "rust-blog", ingested_at_ms: Date.now(),
        envelope: { name: "Provider throttled. Retrying once.", body: "private mock payload" } }] },
        summary: { total: 1, kind_breakdown: { log: 1 } } } });
  }

  if (path.startsWith("/v1/trace/")) {
    if (path.endsWith("/offline")) return json({ error: "unavailable" }, 503);
    if (path.endsWith("/" + FLAGSHIP_TRACE_ID)) {
      return json({ meta: { truncated: false }, data: { nodes: flagshipTrace(bootMs) } });
    }
    const partial = path.endsWith("/trace-a");
    const span = { kind: "span", tenant_id: "rust-blog", ingested_at_ms: 1000 };
    return json({ meta: { truncated: partial }, data: { nodes: partial ? [
      { ...span, name: "Provider retry", span_id: "child", parent_span_id: "parent", start_time: 1025, end_time: 1075 },
      { ...span, name: "API request", span_id: "parent", start_time: 1000, end_time: 1100 },
      { ...span, name: "Foreign span", tenant_id: "other", span_id: "parent" },
    ] : [] } });
  }

  if (path === "/v1/llm/operations" && req.method === "GET") {
    const tenant = p.role === "operator" ? url.searchParams.get("tenant") : p.tenant;
    if (tenant !== "rust-blog" || url.searchParams.get("provider_request_id") !== "req-first/429") {
      return json({ error: "not_found" }, 404);
    }
    const attempt = {
      service: "generator", operation: "summarize", release: "v2",
      name: "ai.generation",
      provider_latency_ms: 40,
      queue_wait_ms: null,
      first_output_ms: null,
      tool_ms: null,
      trace_id: "trace-a",
    };
    return json({
      matched_signal_id: "first",
      operation_trace: {
        operation_id: "operation-a",
        outcome: "success",
        truncated: false,
        steps: [
          { name: "ai.queue", signal_id: "queue", duration_ms: 100, http_status: null },
          { ...attempt, signal_id: "first", span_id: "first", attempt: 1, outcome: "retry", provider_request_id: "req-first/429", http_status: 429 },
          { ...attempt, http_status: null, signal_id: "second", span_id: "second", attempt: 2, outcome: "success", first_output_ms: 30 },
          { name: "ai.tool", http_status: null, signal_id: "tool", trace_id: "trace-a", parent_span_id: "second", duration_ms: 50 },
        ],
      },
    });
  }

  if (path === "/v1/llm/operation-metrics") {
    const metrics = {
      operations: 3, completed: 2, failed: 1, retry_operations: 1, recovered: 1,
      attempts: 4, operations_with_unknown_cost: 1, attempts_missing_usage: 1,
      measured_attempts: 2, estimated_attempts: 1, unknown_cost_attempts: 1,
      measured_cost_usd: 0.03, estimated_cost_usd: 0.002, completion_rate: 2 / 3,
      retry_recovery_rate: 1, known_cost_per_completed_usd: 0.016,
      first_output_avg_ms: 145, first_output_samples: 2,
      end_to_end_avg_ms: 233, end_to_end_samples: 3,
    };
    const keys: Record<string, string> = {
      service: "generator", operation: "summarize", release: "v2", model: "claude-haiku-4-5",
    };
    const groupBy = url.searchParams.get("group_by") ?? "service";
    if (groupBy === "release" && url.searchParams.get("service") === "generator" &&
        url.searchParams.get("operation") === "summarize") {
      return json({ totals: metrics, groups: [
        { key: "v1", metrics: { ...metrics, retry_operations: 0, recovered: 0 }, sample_traces: [] },
        { key: "v2", metrics, sample_traces: [] },
      ] });
    }
    return json({
      totals: metrics,
      groups: [{
        key: keys[groupBy], metrics,
        sample_traces: [{ tenant_id: "rust-blog", trace_id: "generation-retry" }],
      }],
    });
  }

  if (path === "/v1/admin/query" && req.method === "POST") {
    const body = (await req.json().catch(() => ({}))) as QueryBody;
    let rows = filtered(p, body);
    rows.sort((a, b) =>
      body.order === "oldest" ? a.ingested_at_ms - b.ingested_at_ms : b.ingested_at_ms - a.ingested_at_ms,
    );
    rows = rows.slice(0, body.limit ?? 100);
    const redacted = p.role === "viewer";
    return json({ rows: rows.map((e) => (redacted ? anonymizedRow(e) : fullRow(e))) });
  }

  if (path === "/v1/admin/aggregate" && req.method === "POST") {
    const body = (await req.json().catch(() => ({}))) as QueryBody;
    return json({ groups: aggregate(p, body), group_by: body.group_by });
  }

  if (path === "/v1/site-report" && req.method === "GET") {
    // A small copy of the real report: it counts pages by path, referrer and
    // section, and buckets them into a trend. It classifies nothing as a bot.
    const tenant = p.role === "operator" ? url.searchParams.get("tenant_id") : p.tenant;
    if (!tenant) return json({ error: "tenant_required" }, 400);
    const from = Number(url.searchParams.get("from_ms"));
    const to = Number(url.searchParams.get("to_ms"));
    const goal = url.searchParams.get("goal") ?? "";
    const inWindow = corpus.envelopes.filter((e) =>
      e.tenant_id === tenant && e.ingested_at_ms >= from && e.ingested_at_ms < to);
    const pages = inWindow.filter((e) => e.kind === "page");
    const who = (e: (typeof pages)[number]) => {
      const id = e.envelope as { anonymous_id?: string; distinct_id?: string };
      return id.anonymous_id ?? id.distinct_id;
    };
    const context = (e: (typeof pages)[number], key: string) =>
      String((e.envelope.context as Record<string, unknown> | undefined)?.[key] ?? "");
    const tally = (keys: string[]) => {
      const counts = new Map<string, number>();
      for (const key of keys) counts.set(key, (counts.get(key) ?? 0) + 1);
      return [...counts].map(([key, count]) => ({ key, count })).sort((a, b) => b.count - a.count);
    };
    const ids = new Set(pages.map(who).filter(Boolean)).size;
    const bugs = inWindow.filter((e) => e.kind === "bug");
    const paths = tally(pages.map((e) => context(e, "pathname") || "/"));
    const events = inWindow.filter((e) => e.kind === "event");
    return json({ data: {
      pages: pages.length, ids, identified: pages.filter(who).length, navigation: 0,
      vitals: inWindow.filter((e) => e.kind === "metric").length,
      issues: bugs.length, affected: new Set(bugs.map(who).filter(Boolean)).size,
      goals: goal ? events.filter((e) => e.name === goal).length : 0,
      last: Math.max(0, ...pages.map((e) => e.ingested_at_ms)),
      sessions: ids, converted: 0, sessionGoals: 0,
      currentPages: pages.length, currentIdentified: pages.filter(who).length,
      paths, landing: paths,
      refs: tally(pages.map((e) => context(e, "referrer") || "Direct")),
      segments: [{ key: "Content", count: pages.length }],
      trend: tally(pages.map((e) => String(Math.min(13, Math.floor(((e.ingested_at_ms - from) / (to - from)) * 14))))),
      traffic: { likely: { pages: pages.length, ids, sessions: ids } },
    } });
  }

  if (path === "/v1/breakdown" && req.method === "GET") {
    // Mirror the real handler: operators pin tenant_id; scoped roles are forced
    // to their own tenant. Group within that tenant by a static column or a
    // dynamic attributes.<key> / context.<key>.
    const requested = url.searchParams.get("tenant_id") || undefined;
    const tenant = p.role === "operator" ? requested : p.tenant;
    if (!tenant) return json({ error: "tenant_required" }, 400);

    const kind = url.searchParams.get("kind") ?? "event";
    const dim = url.searchParams.get("dim") ?? "name";
    const measure = url.searchParams.get("measure") === "uniques" ? "uniques" : "events";
    const fromMs = url.searchParams.has("from_ms") ? Number(url.searchParams.get("from_ms")) : undefined;
    const toMs = url.searchParams.has("to_ms") ? Number(url.searchParams.get("to_ms")) : undefined;
    const limit = Math.min(100, Math.max(1, Number(url.searchParams.get("limit") ?? 25)));

    // Dynamic dims resolve to a nested key under a static `attributes`/`context`
    // root; static dims hit a column. Identity is never a dim.
    const nested = dim.startsWith("attributes.")
      ? (["attributes", dim.slice("attributes.".length)] as const)
      : dim.startsWith("context.")
        ? (["context", dim.slice("context.".length)] as const)
        : null;
    // events → a running count; uniques → a set of distinct identities per key
    // (anonymous_id when present, else distinct_id — matching the server).
    const events = new Map<string, number>();
    const uniques = new Map<string, Set<string>>();
    for (const e of corpus.envelopes) {
      if (e.tenant_id !== tenant) continue;
      if (e.kind !== kind) continue;
      if (typeof fromMs === "number" && e.ingested_at_ms < fromMs) continue;
      if (typeof toMs === "number" && e.ingested_at_ms >= toMs) continue;
      let key: string;
      if (nested) {
        const [root, field] = nested;
        const obj = (e.envelope as Record<string, Record<string, unknown> | undefined>)[root] ?? {};
        key = obj[field] != null ? String(obj[field]) : "";
      } else {
        key = dim === "kind" ? e.kind : dim === "source" ? e.source : e.name;
      }
      events.set(key, (events.get(key) ?? 0) + 1);
      const ident = (e.envelope as { identity?: Record<string, unknown> }).identity ?? {};
      const visitor = (ident.distinct_id as string) || (ident.anonymous_id as string) || "";
      if (visitor) {
        const set = uniques.get(key) ?? new Set<string>();
        set.add(visitor);
        uniques.set(key, set);
      }
    }
    const counts =
      measure === "uniques"
        ? new Map([...events.keys()].map((k) => [k, uniques.get(k)?.size ?? 0]))
        : events;
    const rows = [...counts.entries()]
      .map(([key, count]) => ({ key, count }))
      .sort((a, b) => b.count - a.count || a.key.localeCompare(b.key))
      .slice(0, limit);
    return json({
      shape: "categorical",
      meta: { tenant, from_ms: fromMs, to_ms: toMs, truncated: rows.length === limit, notes: [] },
      data: { dimension: dim, rows },
    });
  }

  if (path === "/v1/funnel" && req.method === "GET") {
    // Mirror the real handler: operators pin tenant_id; scoped roles forced to
    // their own. Each step is the first occurrence of an event after the prior
    // step and within `window_hours` of the first step, per distinct identity.
    const requested = url.searchParams.get("tenant_id") || undefined;
    const tenant = p.role === "operator" ? requested : p.tenant;
    if (!tenant) return json({ error: "tenant_required" }, 400);

    const steps = (url.searchParams.get("steps") ?? "")
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    if (steps.length < 2 || steps.length > 8) {
      return json({ error: "invalid_steps" }, 400);
    }
    const windowHours = Math.min(720, Math.max(1, Number(url.searchParams.get("window_hours") ?? 24)));
    const windowMs = windowHours * 60 * 60 * 1000;
    const fromMs = url.searchParams.has("from_ms") ? Number(url.searchParams.get("from_ms")) : undefined;
    const toMs = url.searchParams.has("to_ms") ? Number(url.searchParams.get("to_ms")) : undefined;

    // Per identity, the sorted timestamps on which each step name occurred.
    const byVisitor = new Map<string, Map<string, number[]>>();
    for (const e of corpus.envelopes) {
      if (e.tenant_id !== tenant || e.kind !== "event") continue;
      if (!steps.includes(e.name)) continue;
      if (typeof fromMs === "number" && e.ingested_at_ms < fromMs) continue;
      if (typeof toMs === "number" && e.ingested_at_ms >= toMs) continue;
      const ident = (e.envelope as { identity?: Record<string, unknown> }).identity ?? {};
      const visitor = (ident.distinct_id as string) || e.distinct_id || "";
      if (!visitor) continue;
      const perStep = byVisitor.get(visitor) ?? new Map<string, number[]>();
      const ts = perStep.get(e.name) ?? [];
      ts.push(e.ingested_at_ms);
      perStep.set(e.name, ts);
      byVisitor.set(visitor, perStep);
    }

    const counts = new Array(steps.length).fill(0);
    for (const perStep of byVisitor.values()) {
      const firsts = steps.map((name) => {
        const ts = perStep.get(name);
        return ts && ts.length ? Math.min(...ts) : undefined;
      });
      const t0 = firsts[0];
      if (t0 === undefined) continue;
      counts[0] += 1;
      let prevTs = t0;
      for (let i = 1; i < steps.length; i++) {
        const ts = (perStep.get(steps[i]) ?? []).filter((t) => t >= prevTs && t <= t0 + windowMs);
        if (!ts.length) break;
        counts[i] += 1;
        prevTs = Math.min(...ts);
      }
    }

    const start = counts[0] || 0;
    const stepRows = steps.map((name, i) => {
      const count = counts[i];
      const prev = i === 0 ? count : counts[i - 1];
      return {
        name,
        count,
        pct_of_prev: prev > 0 ? count / prev : 0,
        pct_of_start: start > 0 ? count / start : 0,
      };
    });
    return json({
      shape: "funnel",
      meta: { tenant, from_ms: fromMs, to_ms: toMs, truncated: false, notes: [] },
      data: { window_hours: windowHours, steps: stepRows },
    });
  }

  if (path === "/v1/alerts" && req.method === "GET") {
    // Mirror the real handler: operators see every rule; scoped roles only
    // rules pinned to their tenant. Two deterministic states exercise both
    // chips on the /alerts page.
    const now = Date.now();
    const all = [
      {
        rule_id: "rust-blog-bug-spike",
        tenant_id: "rust-blog",
        status: "firing",
        since_ms: now - 22 * 60_000,
        last_value: 9,
        last_eval_ms: now - 60_000,
        last_notified_ms: now - 22 * 60_000,
        title: "rust-blog bug spike",
        severity: "warning",
        runbook_url: "https://example.com/runbooks/bug-spike",
        threshold: 5,
        comparison: "gt",
      },
      {
        rule_id: "rust-blog-pipeline-silent",
        tenant_id: "rust-blog",
        status: "ok",
        since_ms: now - 3 * 86_400_000,
        last_value: 4.2,
        last_eval_ms: now - 60_000,
        last_notified_ms: null,
        title: "rust-blog signal pipeline silent",
        severity: "critical",
        runbook_url: "https://example.com/runbooks/pipeline",
        threshold: 360,
        comparison: "gt",
      },
    ];
    const visible = p.role === "operator" ? all : all.filter((a) => a.tenant_id === p.tenant);
    return json({
      shape: "alerts",
      meta: { count: visible.length, firing: visible.filter((a) => a.status === "firing").length },
      data: { alerts: visible },
    });
  }

  if (path === "/v1/issues/production" && req.method === "POST") {
    if (p.role !== "operator") return json({ error: "operator_required" }, 403);
    const body = await req.json() as { tenants: string[]; from_ms: number; to_ms: number };
    const issues = corpus.envelopes.filter((e) =>
      body.tenants.includes(e.tenant_id) && e.kind === "bug" &&
      (e.envelope.resource as { environment?: string } | undefined)?.environment === "production" &&
      e.ingested_at_ms >= body.from_ms && e.ingested_at_ms < body.to_ms
    ).map((e) => ({
      tenant: e.tenant_id, occurrence_kind: "bug", fingerprint: e.name,
      title: e.name, count: 1, affected_users: 1, status: "open", regressed: false,
      first_seen_ms: e.ingested_at_ms, last_seen_ms: e.ingested_at_ms,
      latest_signal_id: e.signal_id, severity: e.severity,
    }));
    return json({ issues, has_more: false });
  }

  if (path.startsWith("/v1/bug-occurrences/")) {
    const signal = decodeURIComponent(path.split("/").at(-1) ?? "");
    const tenant = p.role === "operator" ? url.searchParams.get("tenant_id") : p.tenant;
    const bug = corpus.envelopes.find((e) =>
      e.kind === "bug" && e.signal_id === signal && (!tenant || tenant === e.tenant_id));
    if (!bug) return json({ error: "not_found" }, 404);
    return json({ row: p.role === "viewer" ? anonymizedRow(bug) : fullRow(bug) });
  }

  if (path === "/v1/tenant-daily-volume") {
    if (p.role !== "operator") return json({ error: "operator_required" }, 403);
    const day = 86_400_000;
    const start = Date.now() - 14 * day;
    const series = new Map<string, number[]>();
    for (const e of corpus.envelopes) {
      if (e.ingested_at_ms < start || e.ingested_at_ms > Date.now()) continue;
      const counts = series.get(e.tenant_id) ?? Array<number>(15).fill(0);
      counts[Math.floor(e.ingested_at_ms / day) - Math.floor(start / day)]++;
      series.set(e.tenant_id, counts);
    }
    return json({ series: Object.fromEntries(series) });
  }

  if (path === "/v1/issues" && req.method === "GET") {
    // Mirror the real handler: RBAC single-tenant; bug envelopes grouped by
    // bug.fingerprint → attributes.fingerprint → name, joined to verdicts.
    const requested = url.searchParams.get("tenant_id") || undefined;
    const tenant = p.role === "operator" ? requested : p.tenant;
    if (!tenant) return json({ error: "tenant_required" }, 400);
    const fromMs = url.searchParams.has("from_ms") ? Number(url.searchParams.get("from_ms")) : undefined;
    const toMs = url.searchParams.has("to_ms") ? Number(url.searchParams.get("to_ms")) : undefined;

    type Group = {
      count: number;
      first: number;
      last: number;
      users: Set<string>;
      latest: { signal_id: string; name: string; severity: string; at: number };
    };
    const groups = new Map<string, Group>();
    for (const e of corpus.envelopes) {
      if (e.tenant_id !== tenant || e.kind !== "bug") continue;
      if (typeof fromMs === "number" && e.ingested_at_ms < fromMs) continue;
      if (typeof toMs === "number" && e.ingested_at_ms >= toMs) continue;
      const env = e.envelope as {
        bug?: { fingerprint?: string };
        attributes?: Record<string, unknown>;
      };
      const fp =
        env.bug?.fingerprint ||
        (env.attributes?.fingerprint as string | undefined) ||
        e.name ||
        "";
      const g = groups.get(fp) ?? {
        count: 0,
        first: e.ingested_at_ms,
        last: e.ingested_at_ms,
        users: new Set<string>(),
        latest: { signal_id: e.signal_id, name: e.name, severity: e.severity, at: e.ingested_at_ms },
      };
      g.count += 1;
      g.first = Math.min(g.first, e.ingested_at_ms);
      g.last = Math.max(g.last, e.ingested_at_ms);
      if (e.distinct_id) g.users.add(e.distinct_id);
      if (e.ingested_at_ms >= g.latest.at) {
        g.latest = { signal_id: e.signal_id, name: e.name, severity: e.severity, at: e.ingested_at_ms };
      }
      groups.set(fp, g);
    }

    const issues = [...groups.entries()]
      .map(([fingerprint, g]) => {
        const st = issueStates.get(`${tenant}|${fingerprint}`);
        const status = st?.status ?? "open";
        const status_updated_ms = st?.updated_ms ?? 0;
        return {
          fingerprint,
          title: g.latest.name,
          count: g.count,
          first_seen_ms: g.first,
          last_seen_ms: g.last,
          affected_users: g.users.size,
          latest_signal_id: g.latest.signal_id,
          severity: g.latest.severity,
          status,
          status_updated_ms,
          regressed: status === "resolved" && g.last > status_updated_ms,
        };
      })
      .sort((a, b) => b.last_seen_ms - a.last_seen_ms);
    return json({
      shape: "issues",
      meta: { tenant, from_ms: fromMs, to_ms: toMs, truncated: false, notes: [] },
      data: { issues },
    });
  }

  if (path === "/v1/issues/state" && req.method === "POST") {
    // query_key principals resolve to viewer earlier in the mock.
    if (p.role === "viewer") {
      return json({ error: "role" }, 403);
    }
    const body = (await req.json().catch(() => ({}))) as {
      tenant_id?: string;
      fingerprint?: string;
      status?: string;
    };
    const tenant = p.role === "operator" ? body.tenant_id : p.tenant;
    if (!tenant) return json({ error: "tenant_required" }, 400);
    if (!body.fingerprint?.trim()) return json({ error: "invalid_fingerprint" }, 400);
    if (!["open", "resolved", "ignored"].includes(body.status ?? "")) {
      return json({ error: "invalid_status" }, 400);
    }
    issueStates.set(`${tenant}|${body.fingerprint.trim()}`, {
      status: body.status as string,
      updated_ms: Date.now(),
    });
    return json({ ok: true, tenant, fingerprint: body.fingerprint.trim(), status: body.status });
  }

  if (path === "/v1/metrics/aggregate" && req.method === "GET") {
    // Mirror the real handler: RBAC single-tenant; count/error/avg/sum +
    // p50/p95/p99 of span duration (or a measurement), grouped by attribute
    // or time bucket (epoch-ms string keys).
    const requested = url.searchParams.get("tenant_id") || undefined;
    const tenant = p.role === "operator" ? requested : p.tenant;
    if (!tenant) return json({ error: "tenant_required" }, 400);

    const name = url.searchParams.get("name") ?? "";
    if (!name) return json({ error: "invalid_name" }, 400);
    const kind = url.searchParams.get("kind") ?? "span";
    const value = url.searchParams.get("value") ?? "span_duration_ms";
    const groupBy = url.searchParams.get("group_by") ?? "bucket:hour";
    const fromMs = url.searchParams.has("from_ms") ? Number(url.searchParams.get("from_ms")) : undefined;
    const toMs = url.searchParams.has("to_ms") ? Number(url.searchParams.get("to_ms")) : undefined;

    const bucketMs = groupBy === "bucket:minute" ? 60_000 : groupBy === "bucket:day" ? 86_400_000 : 3_600_000;
    const attrKey = groupBy.startsWith("attributes.") ? groupBy.slice("attributes.".length) : null;
    const ctxKey = groupBy.startsWith("context.") ? groupBy.slice("context.".length) : null;
    const measKey = value.startsWith("measurements.") ? value.slice("measurements.".length) : null;

    const groups = new Map<string, { vals: number[]; errs: number }>();
    for (const e of corpus.envelopes) {
      if (e.tenant_id !== tenant || e.kind !== kind || e.name !== name) continue;
      if (typeof fromMs === "number" && e.ingested_at_ms < fromMs) continue;
      if (typeof toMs === "number" && e.ingested_at_ms >= toMs) continue;
      const env = e.envelope as {
        span?: { start_time?: number; end_time?: number; status?: string };
        attributes?: Record<string, unknown>;
        context?: Record<string, unknown>;
        measurements?: Record<string, unknown>;
      };
      let v: number | null = null;
      if (measKey) {
        const m = env.measurements?.[measKey];
        // Mirror the real handler's `measurements ? 'key'` existence filter:
        // only rows that actually carry this key count. Substituting 0 for a
        // missing key (each web_vitals event carries one metric) would drag
        // percentiles to zero — the bug fixed in the backend.
        if (typeof m !== "number") continue;
        v = m;
      } else {
        const st = env.span?.start_time;
        const en = env.span?.end_time;
        if (typeof st !== "number" || typeof en !== "number") continue;
        v = en - st;
      }
      const key = attrKey
        ? String(env.attributes?.[attrKey] ?? "")
        : ctxKey
          ? String(env.context?.[ctxKey] ?? "")
          : String(Math.floor(e.ingested_at_ms / bucketMs) * bucketMs);
      const g = groups.get(key) ?? { vals: [], errs: 0 };
      g.vals.push(v);
      if (env.span?.status === "error") g.errs += 1;
      groups.set(key, g);
    }

    const pct = (sorted: number[], q: number) => {
      if (!sorted.length) return 0;
      const idx = (sorted.length - 1) * q;
      const lo = Math.floor(idx);
      const hi = Math.ceil(idx);
      return lo === hi ? sorted[lo] : sorted[lo] + (sorted[hi] - sorted[lo]) * (idx - lo);
    };
    let rows = [...groups.entries()].map(([key, g]) => {
      const sorted = [...g.vals].sort((a, b) => a - b);
      const sum = g.vals.reduce((a, b) => a + b, 0);
      return {
        key,
        count: g.vals.length,
        error_count: g.errs,
        avg: g.vals.length ? sum / g.vals.length : 0,
        sum,
        p50: pct(sorted, 0.5),
        p95: pct(sorted, 0.95),
        p99: pct(sorted, 0.99),
      };
    });
    rows = attrKey
      ? rows.sort((a, b) => b.count - a.count || a.key.localeCompare(b.key))
      : rows.sort((a, b) => a.key.localeCompare(b.key));
    return json({
      shape: "metrics",
      meta: { tenant, from_ms: fromMs, to_ms: toMs, truncated: false, notes: [] },
      data: { rows },
    });
  }

  if (path === "/v1/retention" && req.method === "GET") {
    // Mirror the real handler: RBAC path — operators pin tenant_id; scoped
    // roles forced to their own. Cohorts bucket identities by the period of
    // their first cohort_event; sizes[i] counts who returned in period i.
    const requested = url.searchParams.get("tenant_id") || undefined;
    const tenant = p.role === "operator" ? requested : p.tenant;
    if (!tenant) return json({ error: "tenant_required" }, 400);

    const cohortEvent = url.searchParams.get("cohort_event") ?? "";
    if (!cohortEvent) return json({ error: "invalid_params" }, 400);
    const returnEventRaw = url.searchParams.get("return_event");
    const returnEvent = returnEventRaw && returnEventRaw !== "any" ? returnEventRaw : undefined;
    const granularity = url.searchParams.get("granularity") === "day" ? "day" : "week";
    const periods = Math.min(52, Math.max(1, Number(url.searchParams.get("periods") ?? 8)));
    const periodMs = (granularity === "day" ? 1 : 7) * 86_400_000;

    const bucket = (ms: number) => Math.floor(ms / periodMs);
    const label = (b: number) => new Date(b * periodMs).toISOString().slice(0, 10);

    // First cohort_event per identity → cohort bucket.
    const firstSeen = new Map<string, number>();
    const activity = new Map<string, number[]>();
    for (const e of corpus.envelopes) {
      if (e.tenant_id !== tenant || e.kind !== "event") continue;
      const ident = (e.envelope as { identity?: Record<string, unknown> }).identity ?? {};
      const visitor = (ident.distinct_id as string) || e.distinct_id || "";
      if (!visitor) continue;
      if (e.name === cohortEvent) {
        const cur = firstSeen.get(visitor);
        if (cur === undefined || e.ingested_at_ms < cur) firstSeen.set(visitor, e.ingested_at_ms);
      }
      if (!returnEvent || e.name === returnEvent) {
        const ts = activity.get(visitor) ?? [];
        ts.push(e.ingested_at_ms);
        activity.set(visitor, ts);
      }
    }

    const cohortMap = new Map<number, { sizes: number[] }>();
    for (const [visitor, t0] of firstSeen) {
      const b0 = bucket(t0);
      const row = cohortMap.get(b0) ?? { sizes: new Array(periods).fill(0) };
      row.sizes[0] += 1;
      const seen = new Set<number>();
      for (const t of activity.get(visitor) ?? []) {
        const idx = bucket(t) - b0;
        if (idx >= 1 && idx < periods) seen.add(idx);
      }
      for (const idx of seen) row.sizes[idx] += 1;
      cohortMap.set(b0, row);
    }

    const cohorts = [...cohortMap.entries()]
      .sort((a, b) => a[0] - b[0])
      .map(([b, row]) => ({ cohort: label(b), sizes: row.sizes }));
    return json({
      shape: "matrix",
      meta: { tenant, from_ms: 0, to_ms: Date.now(), truncated: false, notes: [] },
      data: {
        granularity,
        period_labels: Array.from({ length: periods }, (_, i) => i),
        cohorts,
      },
    });
  }

  if (path === "/v1/admin/tenants" && req.method === "GET") {
    const tenant = p.role !== "operator" ? p.tenant : undefined;
    const byTenant = new Map<string, { count: number; first: number; last: number }>();
    for (const e of corpus.envelopes) {
      if (tenant && e.tenant_id !== tenant) continue;
      const cur = byTenant.get(e.tenant_id) ?? { count: 0, first: e.ingested_at_ms, last: e.ingested_at_ms };
      cur.count += 1;
      cur.first = Math.min(cur.first, e.ingested_at_ms);
      cur.last = Math.max(cur.last, e.ingested_at_ms);
      byTenant.set(e.tenant_id, cur);
    }
    const tenants = [...byTenant.entries()].map(([tenant_id, v]) => ({
      tenant_id,
      count: v.count,
      first_seen_ms: v.first,
      last_seen_ms: v.last,
    }));
    return json({ role: p.role, tenants });
  }

  if (path === "/v1/admin/rejections" && req.method === "GET") {
    const limit = Number(url.searchParams.get("limit") ?? 50);
    const rejections = [...corpus.rejections]
      .sort((a, b) => b.rejected_at_ms - a.rejected_at_ms)
      .slice(0, limit);
    return json({ count: rejections.length, rejections });
  }

  if (path === "/v1/admin/scrub-events" && req.method === "GET") {
    const limit = Number(url.searchParams.get("limit") ?? 50);
    const scrub_events = [...corpus.scrubEvents]
      .sort((a, b) => b.occurred_at_ms - a.occurred_at_ms)
      .slice(0, limit);
    return json({ count: scrub_events.length, scrub_events });
  }

  if (path === "/v1/log-signals" && req.method === "GET") {
    const tenant =
      p.role !== "operator"
        ? p.tenant
        : url.searchParams.get("tenant") || undefined;
    const fromMs = url.searchParams.has("from_ms")
      ? Number(url.searchParams.get("from_ms"))
      : undefined;
    const toMs = url.searchParams.has("to_ms")
      ? Number(url.searchParams.get("to_ms"))
      : undefined;
    const limit = Math.min(500, Math.max(1, Number(url.searchParams.get("limit") ?? 200)));
    const order = url.searchParams.get("order") === "oldest" ? "oldest" : "newest";

    let rows = corpus.envelopes.filter((e) => e.kind === "log");
    if (tenant) rows = rows.filter((e) => e.tenant_id === tenant);
    if (typeof fromMs === "number" && !Number.isNaN(fromMs)) {
      rows = rows.filter((e) => e.ingested_at_ms >= fromMs);
    }
    if (typeof toMs === "number" && !Number.isNaN(toMs)) {
      rows = rows.filter((e) => e.ingested_at_ms <= toMs);
    }
    rows.sort((a, b) =>
      order === "oldest" ? a.ingested_at_ms - b.ingested_at_ms : b.ingested_at_ms - a.ingested_at_ms,
    );
    rows = rows.slice(0, limit);

    const logs = rows.map((e) => {
      const env = e.envelope as Record<string, unknown>;
      const occurred =
        typeof env.occurred_at === "number"
          ? env.occurred_at
          : typeof env.occurred_at === "string"
            ? Date.parse(env.occurred_at)
            : e.ingested_at_ms;
      return {
        signal_id: e.signal_id,
        tenant_id: e.tenant_id,
        occurred_at_ms: occurred,
        ingested_at_ms: e.ingested_at_ms,
        severity: e.severity,
        category: e.category,
        source: e.source,
        message: (env.name as string) ?? e.name,
        body: env.body,
        stack: (env.log as { stack?: string } | undefined)?.stack ?? null,
        structured_body: (env.log as { structured_body?: unknown } | undefined)?.structured_body,
        attributes: (env.attributes as Record<string, unknown>) ?? null,
      };
    });

    return json({
      role: p.role,
      tenant: tenant ?? null,
      count: logs.length,
      logs,
    });
  }

  if (path === "/v1/admin/logs" && req.method === "POST") {
    type LogsReq = { query_id?: string; hours?: number; service?: string; limit?: number };
    const body = (await req.json().catch(() => ({}))) as LogsReq;
    const queryId = body.query_id ?? "container_app_stdout";
    const hours = Math.max(1, Math.min(168, body.hours ?? 24));
    const limit = Math.max(1, Math.min(1000, body.limit ?? 200));
    const now = Date.now();

    const services = ["ca-s10-query", "ca-s10-ingest", "ca-s10-console", "ca-s10-mcp"];
    const tracebacks = [
      "error: store.insert_raw failed: connection closed",
      "panic at handlers.rs:412 — index out of bounds",
      "Traceback (most recent call last): ValueError: invalid literal",
      "fatal: exhausted retries; giving up",
    ];
    const stdout = [
      "GET /health 200 in 2ms",
      "scheduled job s10-pull-meta cycled",
      "consumed 1 envelope (rust-blog)",
      "trace: aggregate query plan = scan + filter",
    ];
    const activity = [
      { caller: "operator@example.com", op: "Microsoft.App/containerApps/restart/action", status: "Failed" },
      { caller: "id-aca-runner", op: "Microsoft.KeyVault/vaults/secrets/read", status: "PartialFailure" },
    ];

    const rows: Record<string, unknown>[] = [];
    const lines =
      queryId === "container_app_errors"
        ? tracebacks
        : queryId === "container_app_stdout"
          ? stdout
          : queryId === "app_traces"
            ? stdout
            : [];

    if (queryId === "activity_log_errors") {
      for (let i = 0; i < Math.min(limit, hours * 2, 20); i += 1) {
        const a = activity[i % activity.length];
        rows.push({
          time: new Date(now - i * 60_000 * 13).toISOString(),
          caller: a.caller,
          operation: a.op,
          status: a.status,
          resource_id: "/subscriptions/353120d8/.../containerApps/ca-s10-query",
          properties: { statusMessage: "transient" },
        });
      }
    } else {
      const filterSvc = body.service && services.includes(body.service) ? body.service : null;
      const N = Math.min(limit, hours * 4, 80);
      for (let i = 0; i < N; i += 1) {
        const svc = filterSvc ?? services[i % services.length];
        const row: Record<string, unknown> = {
          time: new Date(now - i * 60_000 * 3).toISOString(),
          service: svc,
          message: lines[i % lines.length],
        };
        if (queryId === "app_traces") row.severity = i % 5 === 0 ? "Warning" : "Information";
        rows.push(row);
      }
    }

    return json({
      query_id: queryId,
      workspace_id: "mock-workspace-217d74ea",
      row_count: rows.length,
      rows,
    });
  }

  return json({ error: "not_found", path }, 404);
}

Bun.serve({ port: PORT, fetch: handle });
// eslint-disable-next-line no-console
console.log(`[mock-s10-query] listening on http://localhost:${PORT} (${corpus.envelopes.length} envelopes)`);

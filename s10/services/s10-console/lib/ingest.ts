// Fire-and-forget client for s10-ingest.
//
// Only called server-side (middleware, instrumentation, server actions).
// All calls are best-effort — a failing ingest endpoint MUST NOT affect the
// console's availability.

import { randomUUID } from "node:crypto";

// ── ULID helpers ──────────────────────────────────────────────────────────────

const CROCKFORD = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/** Generate a Crockford base32 ULID from a UUID (good enough; not time-sortable). */
function ulidFromUuid(uuid: string): string {
  // uuid → 128 bits as BigInt
  const hex = uuid.replace(/-/g, "");
  let n = BigInt("0x" + hex);
  let chars = "";
  for (let i = 0; i < 26; i++) {
    chars = CROCKFORD[Number(n & 31n)] + chars;
    n >>= 5n;
  }
  return chars;
}

export function newSignalId(): string {
  return ulidFromUuid(randomUUID());
}

// ── Envelope shape (subset of SignalEnvelope) ─────────────────────────────────

type SignalKind = "log" | "event" | "page" | "bug" | "metric" | "span";

export interface Envelope {
  schema: "s10/2";
  kind: SignalKind;
  signal_id: string;
  occurred_at: string;
  source: "own";
  name?: string;
  resource?: {
    service_name?: string;
    service_version?: string;
    environment?: string;
  };
  context?: {
    pathname?: string;
    user_agent?: string;
    ip?: string;
    route?: string;
  };
  identity?: {
    distinct_id?: string;
    session_id?: string;
  };
  attributes?: Record<string, string | number | boolean>;
  measurements?: Record<string, number>;
  severity?: "trace" | "debug" | "info" | "warn" | "error" | "fatal";
  message?: string;
  error?: {
    type?: string;
    message?: string;
    stacktrace?: string;
  };
  trace_context?: {
    trace_id?: string;
    span_id?: string;
    parent_span_id?: string;
  };
  /** Span timing in epoch milliseconds (SignalEnvelope `SpanInfo`). */
  span?: {
    start_time: number;
    end_time: number;
    status?: "unset" | "ok" | "error";
  };
  body?: Record<string, unknown> | string;
}

// ── Lazy config (read per-call so it's usable in instrumentation.ts) ─────────

function ingestUrl(): string | null {
  return process.env.S10_INGEST_URL?.replace(/\/$/, "") ?? null;
}

function ingestKey(): string | null {
  return process.env.S10_INGEST_KEY ?? null;
}

function serviceVersion(): string {
  return process.env.NEXT_PUBLIC_GIT_SHA ?? process.env.npm_package_version ?? "unknown";
}

function environment(): string {
  return process.env.NODE_ENV === "production" ? "prod" : "dev";
}

// ── Sender ────────────────────────────────────────────────────────────────────

const SERVICE_NAME = "s10-console";

function stamp(partial: Omit<Envelope, "schema" | "signal_id" | "occurred_at" | "source" | "resource">): Envelope {
  return {
    schema: "s10/2",
    signal_id: newSignalId(),
    occurred_at: new Date().toISOString(),
    source: "own",
    resource: {
      service_name: SERVICE_NAME,
      service_version: serviceVersion(),
      environment: environment(),
    },
    ...partial,
  };
}

/**
 * Send one or more envelopes to s10-ingest. Non-throwing — all errors are
 * swallowed and logged to stderr only. Returns `true` if the request was sent
 * (not necessarily accepted by ingest).
 */
export async function send(...partials: Parameters<typeof stamp>): Promise<boolean> {
  const url = ingestUrl();
  const key = ingestKey();
  if (!url || !key) return false;

  const lines = partials.map((p) => JSON.stringify(stamp(p))).join("\n");

  try {
    const res = await fetch(`${url}/v2/envelopes`, {
      method: "POST",
      headers: {
        "content-type": "application/x-ndjson",
        authorization: `Bearer ${key}`,
      },
      body: lines,
      // Don't block the request/response cycle
      signal: AbortSignal.timeout(3000),
    });
    if (!res.ok) {
      const body = await res.text().catch(() => "");
      process.stderr.write(`[s10-ingest] ${res.status} ${body.slice(0, 120)}\n`);
      return false;
    }
    return true;
  } catch (err) {
    process.stderr.write(`[s10-ingest] send failed: ${err}\n`);
    return false;
  }
}

// ── Convenience wrappers ──────────────────────────────────────────────────────

export function log(
  severity: Envelope["severity"],
  name: string,
  message: string,
  attrs?: Envelope["attributes"],
) {
  return send({ kind: "log", severity, name, message, attributes: attrs });
}

export function logError(name: string, err: unknown, attrs?: Envelope["attributes"]) {
  const e = err instanceof Error ? err : new Error(String(err));
  return send({
    kind: "bug",
    name,
    severity: "error",
    message: e.message,
    error: {
      type: e.constructor.name,
      message: e.message,
      stacktrace: e.stack,
    },
    attributes: attrs,
  });
}

/**
 * Emit one `ai.usage` event for a single LLM round-trip (metadata-only legacy
 * shape; prefer `aiGeneration` for new call sites).
 *
 * PRODUCER CONTRACT (load-bearing for PII): only model/provider identifiers and
 * numeric token/cost measurements are emitted. NEVER pass prompt or completion
 * text here — `ai.usage` envelopes are not PII-scrubbed at ingest, and the
 * trace/correlate endpoints surface attributes. `ai.generation` spans (via
 * `aiGeneration`) are the sanctioned text-carrying surface: their bodies ARE
 * scrubbed at ingest and role-gated on read.
 */
export function aiUsage(opts: {
  provider: string;
  model: string;
  inputTokens: number;
  outputTokens: number;
  costUsd: number;
  traceId?: string;
}) {
  return send({
    kind: "event",
    name: "ai.usage",
    attributes: { "ai.provider": opts.provider, "ai.model": opts.model },
    measurements: {
      input_tokens: opts.inputTokens,
      output_tokens: opts.outputTokens,
      total_tokens: opts.inputTokens + opts.outputTokens,
      cost_usd: opts.costUsd,
    },
  });
}

/**
 * Emit one `ai.generation` span for a single LLM round-trip — the
 * Langfuse-style generation record. Prompt/completion text IS accepted here:
 * ingest PII-scrubs `ai.generation` span bodies, and `/v1/llm/generations`
 * withholds text from viewer-role reads. `cost_usd` may be omitted — the
 * query side estimates it from `pricing.yaml`. Emit EITHER this or `aiUsage`
 * per round-trip, never both (the cost rollup counts both shapes).
 */
export function aiGeneration(opts: {
  provider: string;
  model: string;
  /** Stable dotted operation name, e.g. `ask.sonnet`. */
  operation: string;
  inputTokens: number;
  outputTokens: number;
  costUsd?: number;
  startedAtMs: number;
  endedAtMs: number;
  status?: "ok" | "error";
  traceId?: string;
  spanId?: string;
  parentSpanId?: string;
  prompt?: string;
  completion?: string;
}) {
  const measurements: Record<string, number> = {
    input_tokens: opts.inputTokens,
    output_tokens: opts.outputTokens,
    total_tokens: opts.inputTokens + opts.outputTokens,
  };
  if (opts.costUsd != null) measurements.cost_usd = opts.costUsd;
  const body: Record<string, unknown> = {};
  if (opts.prompt != null) body.prompt = opts.prompt;
  if (opts.completion != null) body.completion = opts.completion;
  return send({
    kind: "span",
    name: "ai.generation",
    attributes: {
      "ai.provider": opts.provider,
      "ai.model": opts.model,
      "ai.operation": opts.operation,
    },
    measurements,
    span: {
      start_time: opts.startedAtMs,
      end_time: opts.endedAtMs,
      status: opts.status ?? "ok",
    },
    trace_context: opts.traceId
      ? {
          trace_id: opts.traceId,
          span_id: opts.spanId,
          parent_span_id: opts.parentSpanId,
        }
      : undefined,
    body: Object.keys(body).length ? body : undefined,
  });
}

export function pageView(
  pathname: string,
  opts?: {
    userAgent?: string;
    ip?: string;
    distinctId?: string;
    sessionId?: string;
    durationMs?: number;
  },
) {
  return send({
    kind: "page",
    name: "page_view",
    context: {
      pathname,
      route: pathname,
      user_agent: opts?.userAgent,
      ip: opts?.ip,
    },
    identity:
      opts?.distinctId || opts?.sessionId
        ? { distinct_id: opts.distinctId, session_id: opts.sessionId }
        : undefined,
    measurements: opts?.durationMs != null ? { duration_ms: opts.durationMs } : undefined,
  });
}

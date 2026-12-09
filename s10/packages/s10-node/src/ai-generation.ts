import type { SignalEnvelope, AttrValue } from "@jdetle/s10-schema";

const stages = ["queue", "request", "stream", "tool", "unknown"] as const;
const dispositions = ["retry", "park", "fail", "unknown"] as const;
const providerTypes = [
  "invalid_request_error",
  "billing_error",
  "insufficient_quota",
  "context_length_exceeded",
  "rate_limit_error",
  "authentication_error",
  "permission_error",
  "overloaded_error",
  "api_error",
] as const;

export interface AiGeneration {
  /** Application-defined identifiers only. Never use user input as a label. */
  provider: string;
  model: string;
  operation: string;
  operationId?: string;
  providerRequestId?: string;
  attempt?: number;
  outcome: "success" | "failure" | "retry";
  startTime: number;
  endTime: number;
  trace?: { trace_id?: string; span_id?: string; parent_span_id?: string };
  measurements?: Partial<
    Record<
      | "input_tokens"
      | "output_tokens"
      | "cost_usd"
      | "queue_wait_ms"
      | "first_output_ms"
      | "provider_latency_ms"
      | "tool_ms",
      number
    >
  >;
  failure?: {
    stage?: (typeof stages)[number];
    disposition?: (typeof dispositions)[number];
    /** Inspected locally. Never serialized, including its message and headers. */
    error?: unknown;
  };
}

function field(value: unknown, key: string): unknown {
  try {
    return value && typeof value === "object" && Object.hasOwn(value, key)
      ? Reflect.get(value, key)
      : undefined;
  } catch {
    return undefined;
  }
}

function known<T extends string>(
  value: unknown,
  values: readonly T[],
): T | "unknown" {
  return values.includes(value as T) ? (value as T) : "unknown";
}

function token(value: unknown): string | undefined {
  return typeof value === "string" && /^[a-zA-Z0-9_.:/-]{1,128}$/.test(value)
    ? value
    : undefined;
}

function classify(error: unknown, stage: string) {
  const body = field(error, "error");
  const inner = field(body, "error") ?? body;
  const status = field(error, "status");
  const type = known(
    field(inner, "code") ?? field(inner, "type") ?? field(error, "type"),
    providerTypes,
  );
  const message = field(inner, "message");
  const text = typeof message === "string" ? message.slice(0, 512) : "";
  let reason = "unknown";
  if (
    type === "billing_error" ||
    type === "insufficient_quota" ||
    text.startsWith("You have reached your specified API usage limits.")
  )
    reason = "usage_limit";
  else if (
    type === "context_length_exceeded" ||
    status === 413 ||
    /^prompt is too long:/i.test(text)
  )
    reason = "context_overflow";
  else if (
    status === 400 &&
    /^(tools(?:\.|:|\[)|invalid (?:tool |input_?)schema)/i.test(text)
  )
    reason = "invalid_tool_schema";
  else if (
    status === 400 &&
    /^(?:unsupported (?:parameter|request option)|(?:thinking|betas|fallbacks|max_tokens):)/i.test(
      text,
    )
  )
    reason = "unsupported_option";
  else if (
    stage === "stream" &&
    known(field(error, "code"), ["ECONNRESET", "EPIPE", "UND_ERR_SOCKET"]) !==
      "unknown"
  )
    reason = "stream_disconnect";
  else if (status === 429 || type === "rate_limit_error")
    reason = "rate_limited";
  else if (status === 401 || status === 403) reason = "access_denied";
  return {
    reason,
    type,
    status:
      typeof status === "number" &&
      Number.isInteger(status) &&
      status >= 100 &&
      status <= 599
        ? status
        : undefined,
  };
}

export function generationEnvelope(
  input: AiGeneration,
): Partial<SignalEnvelope> {
  const outcome = known(input.outcome, [
    "success",
    "failure",
    "retry",
  ] as const);
  const attributes: Record<string, AttrValue> = { "ai.outcome": outcome };
  for (const [key, value] of Object.entries({
    "ai.provider": input.provider,
    "ai.model": input.model,
    "ai.operation": input.operation,
    "ai.operation_id": input.operationId,
    "ai.provider_request_id": input.providerRequestId,
  })) {
    const safe = token(value);
    if (safe) attributes[key] = safe;
  }
  if (Number.isSafeInteger(input.attempt) && input.attempt! > 0)
    attributes["ai.attempt"] = input.attempt!;
  if (outcome === "failure" || outcome === "retry") {
    const stage = known(input.failure?.stage, stages);
    const error = classify(input.failure?.error, stage);
    attributes["ai.failure.reason"] = error.reason;
    attributes["ai.failure.stage"] = stage;
    attributes["ai.failure.provider_type"] = error.type;
    attributes["ai.failure.disposition"] = known(
      input.failure?.disposition,
      dispositions,
    );
    if (error.status !== undefined)
      attributes["ai.failure.http_status"] = error.status;
  }
  const measurements: Record<string, number> = {};
  for (const key of [
    "input_tokens",
    "output_tokens",
    "cost_usd",
    "queue_wait_ms",
    "first_output_ms",
    "provider_latency_ms",
    "tool_ms",
  ] as const) {
    const n = input.measurements?.[key];
    if (typeof n === "number" && Number.isFinite(n) && n >= 0)
      measurements[key] = n;
  }
  const trace = Object.fromEntries(
    ["trace_id", "span_id", "parent_span_id"].flatMap((key) => {
      const id = token(field(input.trace, key));
      return id ? [[key, id]] : [];
    }),
  );
  return {
    name: "ai.generation",
    attributes,
    measurements,
    ...(Object.keys(trace).length ? { trace_context: trace } : {}),
    span: {
      kind: "client",
      status: outcome === "success" ? "ok" : "error",
      start_time: input.startTime,
      end_time: input.endTime,
    },
  };
}

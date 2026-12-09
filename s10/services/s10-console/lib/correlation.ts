/** URL-backed correlation context shared across console screens. */

export type Correlation = {
  traceId?: string;
  distinctId?: string;
};

export function readCorrelation(
  raw: Record<string, string | string[] | undefined>,
): Correlation {
  const trace = one(raw.trace);
  const did = one(raw.did);
  return {
    traceId: trace?.trim() || undefined,
    distinctId: did?.trim() || undefined,
  };
}

function one(v: string | string[] | undefined): string | undefined {
  return Array.isArray(v) ? v[0] : v;
}

/** Merge correlation into query string, preserving scope keys. */
export function withCorrelation(
  params: URLSearchParams,
  corr: Correlation,
  opts?: { clear?: boolean },
): URLSearchParams {
  const next = new URLSearchParams(params.toString());
  if (opts?.clear) {
    next.delete("trace");
    next.delete("did");
    return next;
  }
  if (corr.traceId) next.set("trace", corr.traceId);
  else next.delete("trace");
  if (corr.distinctId) next.set("did", corr.distinctId);
  else next.delete("did");
  return next;
}

export function correlationHref(path: string, base: URLSearchParams, corr: Correlation): string {
  const q = withCorrelation(base, corr);
  const s = q.toString();
  return s ? `${path}?${s}` : path;
}

export function traceFromEnvelope(env: Record<string, unknown>): string | undefined {
  const tc = env.trace_context;
  if (tc && typeof tc === "object" && !Array.isArray(tc)) {
    const id = (tc as Record<string, unknown>).trace_id;
    if (typeof id === "string" && id) return id;
  }
  const attrs = env.attributes;
  if (attrs && typeof attrs === "object" && !Array.isArray(attrs)) {
    const a = (attrs as Record<string, unknown>)["trace_context.trace_id"];
    if (typeof a === "string" && a) return a;
  }
  return undefined;
}

export function distinctIdFromEnvelope(env: Record<string, unknown>): string | undefined {
  const id = env.identity;
  if (id && typeof id === "object" && !Array.isArray(id)) {
    const d = (id as Record<string, unknown>).distinct_id;
    if (typeof d === "string" && d) return d;
  }
  return undefined;
}

/** Maps URL correlation to s10-query `attribute_filters` keys. */
export function attributeFiltersForCorrelation(
  corr: Correlation,
): Record<string, string> | undefined {
  const f: Record<string, string> = {};
  if (corr.traceId) f["trace_context.trace_id"] = corr.traceId;
  if (corr.distinctId) f["identity.distinct_id"] = corr.distinctId;
  return Object.keys(f).length ? f : undefined;
}

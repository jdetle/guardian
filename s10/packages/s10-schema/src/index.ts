/**
 * @s10/schema — S10 v2 canonical types and helpers.
 *
 * The source of truth for the SignalEnvelope wire contract. Every SDK
 * and consumer imports from here. Rust types are generated from the same
 * logical schema (see services/s10/s10-schema).
 */

// ── ULID ──────────────────────────────────────────────────────────────────────

/** Crockford base32 alphabet (uppercase) */
const CROCKFORD_RE = /^[0-9A-HJKMNP-TV-Z]{26}$/;

function isValidUlid(s: string): boolean {
  return CROCKFORD_RE.test(s.toUpperCase());
}

/**
 * Generate a ULID-compatible string using timestamp + Math.random.
 * Not cryptographically secure — used as idempotency keys only.
 */
export function generateUlid(): string {
  const CHARS = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
  const now = Date.now();
  let result = "";

  // 10 chars of timestamp (48 bits encoded in Crockford base32)
  let t = now;
  const tChars: string[] = new Array(10);
  for (let i = 9; i >= 0; i--) {
    tChars[i] = CHARS[t & 31];
    t = Math.floor(t / 32);
  }
  result += tChars.join("");

  // 16 chars of randomness
  for (let i = 0; i < 16; i++) {
    result += CHARS[Math.floor(Math.random() * 32)];
  }

  return result;
}

// ── Types ─────────────────────────────────────────────────────────────────────

export const SIGNAL_CATEGORIES = [
  "performance",
  "navigation",
  "lifecycle",
  "error",
  "product",
  "auth",
  "system",
] as const;

export type SignalCategory = (typeof SIGNAL_CATEGORIES)[number];

export const SIGNAL_KINDS = [
  "event",
  "identify",
  "alias",
  "group",
  "page",
  "log",
  "metric",
  "span",
  "bug",
  "raw",
] as const;

export type SignalKind = (typeof SIGNAL_KINDS)[number];

export interface Resource {
  service_name?: string;
  service_version?: string;
  environment?: string;
  sdk_name?: string;
  sdk_version?: string;
  sdk_language?: string;
  host?: string;
  os?: string;
  runtime?: string;
}

export interface SignalIdentity {
  distinct_id?: string;
  anonymous_id?: string;
  session_id?: string;
  project_id?: string;
}

export interface SignalContext {
  ip?: string;
  user_agent?: string;
  current_url?: string;
  pathname?: string;
  referrer?: string;
  route?: string;
  utm_source?: string;
  utm_medium?: string;
  utm_campaign?: string;
  utm_content?: string;
  utm_term?: string;
  country?: string;
  region?: string;
  city?: string;
  device_type?: string;
  os?: string;
  browser?: string;
  screen_width?: number;
  screen_height?: number;
  locale?: string;
  timezone?: string;
}

export interface TraceContext {
  trace_id?: string;
  span_id?: string;
  parent_span_id?: string;
  trace_flags?: number;
}

export interface Breadcrumb {
  signal_id: string;
  kind: SignalKind;
  name?: string;
  category?: string;
  occurred_at: string;
  attributes?: Record<string, AttrValue>;
}

export interface DomNode {
  tag: string;
  id?: string;
  classes?: string[];
  attrs?: Record<string, string>;
  children?: DomNode[];
}

export interface DomSnapshot {
  url: string;
  occurred_at: string;
  root: DomNode;
  node_count: number;
  truncated: boolean;
}

/** One step of a stack. Leave out what the runtime did not give you. */
export interface StackFrame {
  path?: string;
  function?: string;
  line?: number;
  column?: number;
  /** `false` for library code. */
  in_app?: boolean;
}

export interface BugInfo {
  fingerprint?: string;
  stack?: string;
  /** The same stack, one entry per step, crash site first. */
  frames?: StackFrame[];
  breadcrumbs?: Breadcrumb[];
  release?: string;
  dom_snapshot?: DomSnapshot;
}

export interface SpanInfo {
  start_time: number;
  end_time: number;
  status?: "unset" | "ok" | "error";
  kind?: "internal" | "server" | "client" | "producer" | "consumer";
  events?: unknown[];
  links?: unknown[];
}

export interface MetricInfo {
  type: "gauge" | "counter" | "histogram";
  unit?: string;
  data_points?: unknown[];
}

export interface LogInfo {
  stack?: string;
  structured_body?: unknown;
}

export type AttrValue = boolean | number | string | null | unknown[];

/** Origin transport of a signal. */
export type ReceivedVia =
  | "sdk"
  | "webhook"
  | "blob_export"
  | "pull"
  | "tee_client"
  | "tee_server";

/** Per-purpose consent, gated at the adapter boundary before WAL. */
export interface Consent {
  analytics: boolean;
  marketing: boolean;
  performance: boolean;
  functional: boolean;
}

/** The canonical s10 v2 wire envelope. */
export interface SignalEnvelope {
  schema_version: string;
  signal_id: string;
  occurred_at: string;
  kind: SignalKind;
  ingested_at?: string;
  /** Server-injected. Any client value is overwritten. */
  tenant_id?: string;
  /** Origin: "own" for first-party SDK traffic, or a vendor name. Defaults to "own". */
  source?: string;
  /** Vendor-native event id; with `source`, the cross-source dedup key. */
  source_event_id?: string;
  /** Transport that delivered this signal. Defaults to "sdk". */
  received_via?: ReceivedVia;
  /** Per-purpose consent state. */
  consent?: Consent;
  /** Taxonomy category for this signal. */
  category?: SignalCategory;
  resource?: Resource;
  identity?: SignalIdentity;
  context?: SignalContext;
  trace_context?: TraceContext;
  name?: string;
  severity?: string;
  body?: unknown;
  attributes?: Record<string, AttrValue>;
  measurements?: Record<string, number>;
  metric?: MetricInfo;
  span?: SpanInfo;
  log?: LogInfo;
  bug?: BugInfo;
}

// ── Validation ────────────────────────────────────────────────────────────────

export class EnvelopeValidationError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "EnvelopeValidationError";
  }
}

function assertPresent(obj: Record<string, unknown>, field: string): void {
  if (obj[field] === undefined || obj[field] === null) {
    throw new EnvelopeValidationError(
      `SignalEnvelope is missing required field: "${field}"`
    );
  }
}

/**
 * Parse and validate a raw object as a SignalEnvelope.
 * Throws EnvelopeValidationError (message contains the offending field name)
 * if required fields are missing or invalid.
 */
export function parseEnvelope(input: unknown): SignalEnvelope {
  if (typeof input !== "object" || input === null || Array.isArray(input)) {
    throw new EnvelopeValidationError(
      "SignalEnvelope must be a non-null object"
    );
  }

  const obj = input as Record<string, unknown>;

  // Required fields
  assertPresent(obj, "kind");
  assertPresent(obj, "signal_id");
  assertPresent(obj, "occurred_at");

  // Validate kind
  const kind = obj["kind"] as string;
  if (!SIGNAL_KINDS.includes(kind as SignalKind)) {
    throw new EnvelopeValidationError(
      `Invalid kind "${kind}". Must be one of: ${SIGNAL_KINDS.join(", ")}`
    );
  }

  // Validate signal_id as ULID
  const signalId = String(obj["signal_id"]);
  if (!isValidUlid(signalId)) {
    throw new EnvelopeValidationError(
      `signal_id "${signalId}" is not a valid ULID (26 Crockford base32 chars)`
    );
  }

  // Validate occurred_at is parseable as ISO8601
  const ts = String(obj["occurred_at"]);
  if (isNaN(Date.parse(ts))) {
    throw new EnvelopeValidationError(
      `occurred_at "${ts}" is not a valid ISO8601 date`
    );
  }

  return {
    schema_version: (obj["schema_version"] as string) ?? "s10/2",
    signal_id: signalId.toUpperCase(),
    occurred_at: ts,
    kind: kind as SignalKind,
    ...(obj as Omit<SignalEnvelope, "schema_version" | "signal_id" | "occurred_at" | "kind">),
  };
}

// Snapshot complex attributes before they reach either the queue or the
// breadcrumb buffer. A cyclic value must not break this batch and later bugs.
function snapshotAttributes(attrs: Record<string, AttrValue>): Record<string, AttrValue> {
  const safe: Record<string, AttrValue> = Object.create(null);
  for (const [key, value] of Object.entries(attrs)) {
    if (value === null || typeof value === "string" || typeof value === "boolean" ||
        (typeof value === "number" && Number.isFinite(value))) {
      safe[key] = value;
    } else if (typeof value === "object") {
      try {
        safe[key] = JSON.parse(JSON.stringify(value));
      } catch {
        // Omit only this attribute, including nested BigInts or throwing toJSON.
      }
    }
  }
  return safe;
}

/**
 * Build a SignalEnvelope from a partial, auto-filling schema_version,
 * signal_id, and occurred_at.
 */
export function buildEnvelope(
  partial: Partial<SignalEnvelope> & { kind: SignalKind }
): SignalEnvelope {
  return {
    schema_version: "s10/2",
    signal_id: generateUlid(),
    occurred_at: new Date().toISOString(),
    ...partial,
    ...(partial.attributes ? { attributes: snapshotAttributes(partial.attributes) } : {}),
  };
}

export * from "./growth.js";

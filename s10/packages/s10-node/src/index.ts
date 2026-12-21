/**
 * @s10/node — S10 v2 Node/Bun server SDK.
 *
 * Sends SignalEnvelopes to s10-ingest via POST /v2/envelopes (NDJSON, optional gzip).
 */

import { taskEnvelope, type TaskSignal } from "./task.js";
export { taskEnvelope, type TaskSignal } from "./task.js";
import { generationEnvelope, type AiGeneration } from "./ai-generation.js";
export type { AiGeneration } from "./ai-generation.js";

import { gzipSync } from "node:zlib";

import {
  assignVariant,
  buildAdSpend,
  buildEnvelope,
  buildVital,
  EXPERIMENT_EXPOSURE_EVENT,
  generateUlid,
  VITALS,
  type AdSpend,
  type Attribution,
  type AttrValue,
  type Breadcrumb,
  type Resource,
  type SignalCategory,
  type SignalEnvelope,
  type SignalKind,
  type Variants,
  type VitalName,
  type VitalProps,
} from "@jdetle/s10-schema";

export { VITALS } from "@jdetle/s10-schema";
export type { AdSpend, Attribution, Variants, VitalName, VitalProps } from "@jdetle/s10-schema";

/**
 * Who an event is about. A server handles many people at once, so pass this
 * on every call made on someone's behalf instead of relying on `identify()`,
 * which sets one identity for the whole client.
 */
export interface Subject {
  distinctId?: string;
  /** The browser SDK's anonymous id, so server and browser events line up. */
  anonymousId?: string;
  sessionId?: string;
  /** The attribution stored at signup (`s10.attribution()` in the browser). */
  attribution?: Attribution;
  /** Experiment variants this person is in, `{ key: variant }`. */
  experiments?: Record<string, string>;
}

// ── Config ────────────────────────────────────────────────────────────────────

export interface S10NodeConfig {
  /** Base URL of s10-ingest (origin only or trailing-slash OK). */
  ingestUrl: string;
  /** Ingest bearer key for this tenant. */
  key: string;
  /** Max envelopes per batch before auto-flush. Default: 32. */
  batchSize?: number;
  /** Auto-flush interval in ms; `0` disables the timer. Default: 2000. */
  flushIntervalMs?: number;
  debug?: boolean;
  distinctId?: string;
  anonymousId?: string;
  /** Stable session id for this process/worker (e.g. one ULID at startup). */
  sessionId?: string;
  /** Attached to every envelope. */
  resource?: Resource;
  /** Number of recent non-bug events to keep in the breadcrumb ring buffer. Default: 20, max: 50. */
  breadcrumbLimit?: number;
  /** Times a batch is re-sent after a network error, 429 or 5xx. Default: 3. */
  maxRetries?: number;
  /** @internal — scope mode skips the auto-flush timer. */
  _scopeMode?: boolean;
}

export interface S10NodeClient {
  generation(attempt: AiGeneration): void;
  task(signal: TaskSignal): void;
  event(name: string, attrs?: Record<string, unknown>, subject?: Subject): void;
  /**
   * Record a business vital for one person, e.g. from a payment webhook:
   * `vital("payment.succeeded", { value: 19, currency: "USD", plan: "pro" }, { distinctId })`.
   * Money events belong on the server: a browser can be closed, blocked or
   * lied to, a webhook cannot.
   */
  vital(name: VitalName, props?: VitalProps, subject?: Subject): void;
  /**
   * Assign `unitId` (a user id, or the browser's anonymous id from a cookie)
   * to a variant and record the exposure. Same answer as the browser SDK for
   * the same id, so server-rendered HTML can show the variant directly.
   * Returns `null` when the key or variants are unusable.
   */
  experiment(key: string, variants: Variants, unitId: string, subject?: Subject): string | null;
  /** Record a day of ad spend so cost per lead and CAC sit next to conversions. */
  adSpend(spend: AdSpend): void;
  identify(userId: string, traits?: Record<string, unknown>): void;
  page(name: string, attrs?: Record<string, unknown>): void;
  bug(err: Error, ctx?: Record<string, unknown>): void;
  /**
   * Record a named measurement set as a `kind=metric` envelope —
   * `metric("runtime.heartbeat", { rss_mb: 142 }, { host: "ca-blog" })`.
   * Non-finite values are dropped (JSON has no NaN/Infinity); an empty
   * measurement set emits nothing.
   */
  metric(name: string, measurements: Record<string, number>, attrs?: Record<string, unknown>): void;
  flush(): Promise<void>;
  destroy(): void;
  queueSize(): number;
  peekQueue(): SignalEnvelope[];
  /** Create an isolated child client inheriting identity but with its own breadcrumb buffer and queue. */
  createRequestScope(traceId?: string): S10NodeClient;
}

function normalizeAttrs(
  attrs: Record<string, unknown> | undefined,
): Record<string, AttrValue> | undefined {
  if (!attrs) return undefined;
  return Object.fromEntries(
    Object.entries(attrs).map(([k, v]) => [k, v as AttrValue]),
  );
}

function resolveEnvelopesUrl(ingestUrl: string): string {
  const base = ingestUrl.endsWith("/") ? ingestUrl : `${ingestUrl}/`;
  return new URL("v2/envelopes", base).href;
}

function gzipNdjson(ndjson: string): Buffer | null {
  try {
    const compressed = gzipSync(Buffer.from(ndjson, "utf8"));
    if (compressed.length >= Buffer.byteLength(ndjson, "utf8")) {
      return null;
    }
    return compressed;
  } catch {
    return null;
  }
}

// ── Client ────────────────────────────────────────────────────────────────────

type ResolvedConfig = Required<
  Pick<S10NodeConfig, "ingestUrl" | "key" | "batchSize" | "flushIntervalMs">
> &
  Omit<S10NodeConfig, "ingestUrl" | "key" | "batchSize" | "flushIntervalMs">;

class S10NodeClientImpl implements S10NodeClient {
  private readonly config: ResolvedConfig;
  private readonly envelopesUrl: string;
  private anonymousId: string;
  private sessionId: string;
  private distinctId: string | undefined;
  private queue: SignalEnvelope[] = [];
  private attempts = new WeakMap<SignalEnvelope, number>();
  private inFlight?: Promise<void>;
  private pendingCount = 0;
  private readonly queueLimit: number;
  private failures = 0;
  private backoffUntil = 0;
  private flushTimer: ReturnType<typeof setInterval> | undefined;
  private destroyed = false;
  private _breadcrumbs: Breadcrumb[] = [];
  private _breadcrumbLimit: number;
  _traceId: string | undefined;

  constructor(config: S10NodeConfig) {
    this.config = {
      batchSize: 32,
      flushIntervalMs: 2000,
      debug: false,
      ...config,
    };
    if (!Number.isSafeInteger(this.config.batchSize) || this.config.batchSize < 1) {
      this.config.batchSize = 32;
    }
    this.queueLimit = Math.max(5000, this.config.batchSize);
    this._breadcrumbLimit = Math.min(this.config.breadcrumbLimit ?? 20, 50);
    this.envelopesUrl = resolveEnvelopesUrl(this.config.ingestUrl);
    this.anonymousId = this.config.anonymousId ?? generateUlid();
    this.sessionId = this.config.sessionId ?? generateUlid();
    this.distinctId = this.config.distinctId;

    if (!this.config._scopeMode && this.config.flushIntervalMs > 0) {
      this.flushTimer = setInterval(() => {
        if (!this.destroyed) this.autoFlush();
      }, this.config.flushIntervalMs);
    }
  }

  private _recordBreadcrumb(envelope: SignalEnvelope): void {
    if (envelope.kind === "bug") return;
    const crumb: Breadcrumb = {
      signal_id: envelope.signal_id,
      kind: envelope.kind,
      name: envelope.name,
      category: envelope.category,
      occurred_at: envelope.occurred_at,
      attributes: envelope.attributes,
    };
    this._breadcrumbs.push(crumb);
    if (this._breadcrumbs.length > this._breadcrumbLimit) {
      this._breadcrumbs.shift();
    }
  }

  private identity(subject?: Subject): SignalEnvelope["identity"] {
    // A subject replaces the client's identity outright: mixing one person's
    // user id with another's anonymous id would join two people.
    if (subject && (subject.distinctId || subject.anonymousId)) {
      return {
        distinct_id: subject.distinctId,
        anonymous_id: subject.anonymousId,
        session_id: subject.sessionId,
      };
    }
    return {
      distinct_id: this.distinctId,
      anonymous_id: this.anonymousId,
      session_id: this.sessionId,
    };
  }

  private enqueue(kind: SignalKind, partial: Partial<SignalEnvelope>): void {
    if (this.destroyed) return;

    const env = buildEnvelope({
      kind,
      identity: this.identity(),
      ...(this.config.resource !== undefined
        ? { resource: this.config.resource }
        : {}),
      ...partial,
    });

    if (this._traceId !== undefined) {
      (env as unknown as Record<string, unknown>).trace_context = {
        ...env.trace_context, trace_id: this._traceId,
      };
    }

    // A shared client serves many people: keep events about one of them out
    // of the breadcrumbs that another's bug report would carry.
    if (!partial.identity) this._recordBreadcrumb(env);
    this.queue.push(env);
    if (this.queue.length > this.queueLimit) this.queue.splice(0, this.queue.length - this.queueLimit);

    if (this.config.debug) {
      console.log("[s10-node]", kind, partial.name ?? "", env.signal_id);
    }

    if (this.queue.length >= this.config.batchSize) {
      this.autoFlush();
    }
  }

  /**
   * The timer's and the batch-size trigger's flush. After a failed send it
   * waits (1s, 2s, 4s ... 30s) so an outage does not use up every retry
   * within a few events. An explicit `flush()` always sends.
   */
  private autoFlush(): void {
    if (!this.inFlight && Date.now() >= this.backoffUntil) void this.flush();
  }

  event(name: string, attrs?: Record<string, unknown>, subject?: Subject): void {
    this.enqueue("event", {
      name,
      attributes: normalizeAttrs(attrs),
      ...(subject ? { identity: this.identity(subject) } : {}),
    });
  }

  vital(name: VitalName, props: VitalProps = {}, subject?: Subject): void {
    if (!(name in VITALS)) return;
    const built = buildVital(name, props, {
      attribution: subject?.attribution,
      experiments: subject?.experiments,
    });
    this.enqueue("event", {
      name: built.name,
      category: built.category as SignalCategory,
      attributes: built.attributes,
      measurements: built.measurements,
      ...(subject ? { identity: this.identity(subject) } : {}),
    });
  }

  experiment(key: string, variants: Variants, unitId: string, subject?: Subject): string | null {
    const variant = assignVariant(key, unitId, variants);
    if (variant === null) return null;
    this.enqueue("event", {
      name: EXPERIMENT_EXPOSURE_EVENT,
      category: "product" as SignalCategory,
      attributes: { experiment: key, variant, forced: false },
      identity: this.identity(subject ?? { anonymousId: unitId }),
    });
    return variant;
  }

  adSpend(spend: AdSpend): void {
    const built = buildAdSpend(spend);
    if (Object.keys(built.measurements).length === 0) return;
    // Keyed on the row, so reporting the same (source, campaign, content, day)
    // twice cannot double the spend. Ingest keeps the first report, so send a
    // day once the ad platform has finished restating it.
    this.enqueue("metric", {
      name: built.name,
      attributes: built.attributes,
      measurements: built.measurements,
      source_event_id: JSON.stringify(Object.values(built.attributes)),
    });
  }

  task(signal: TaskSignal): void {
    this.enqueue("event", taskEnvelope(signal));
  }

  generation(attempt: AiGeneration): void {
    this.enqueue("span", generationEnvelope(attempt));
  }

  metric(
    name: string,
    measurements: Record<string, number>,
    attrs?: Record<string, unknown>,
  ): void {
    const finite = Object.fromEntries(
      Object.entries(measurements).filter(([, v]) => Number.isFinite(v)),
    );
    if (Object.keys(finite).length === 0) return;
    this.enqueue("metric", {
      name,
      measurements: finite,
      attributes: normalizeAttrs(attrs),
    });
  }

  identify(userId: string, traits?: Record<string, unknown>): void {
    // One person's trail must not travel with the next person's bug report.
    if (this.distinctId && this.distinctId !== userId) this._breadcrumbs.length = 0;
    this.distinctId = userId;
    this.enqueue("identify", {
      identity: {
        distinct_id: userId,
        anonymous_id: this.anonymousId,
        session_id: this.sessionId,
      },
      attributes: normalizeAttrs(traits),
    });
  }

  page(name: string, attrs?: Record<string, unknown>): void {
    this.enqueue("page", {
      name,
      attributes: normalizeAttrs(attrs),
    });
  }

  bug(err: Error, ctx?: Record<string, unknown>): void {
    this.enqueue("bug", {
      name: err.message,
      category: "error" as SignalCategory,
      bug: {
        fingerprint: undefined,
        stack: err.stack,
        breadcrumbs: [...this._breadcrumbs],
        release: undefined,
      },
      attributes: normalizeAttrs(ctx),
    });
  }

  flush(): Promise<void> {
    // Concurrent callers share the send, extending its target to include
    // everything queued at call time. Later producers cannot keep it alive.
    this.pendingCount = this.queue.length;
    if (this.inFlight) return this.inFlight;
    if (!this.pendingCount) return Promise.resolve();
    this.inFlight = this.drain();
    return this.inFlight;
  }

  private async drain(): Promise<void> {
    try {
      while (this.pendingCount > 0) {
        const batch = this.queue.splice(0, Math.min(this.pendingCount, this.config.batchSize));
        if (!batch.length) return;
        this.pendingCount -= batch.length;
        await this.send(batch);
        if (this.backoffUntil) return;
      }
    } finally {
      this.inFlight = undefined;
      // A burst may have filled another batch while the timer was disabled.
      if (!this.destroyed && this.queue.length >= this.config.batchSize) this.autoFlush();
    }
  }

  private async send(envelopes: SignalEnvelope[]): Promise<void> {
    if (envelopes.length === 0) return;

    const ndjson = envelopes.map((e) => JSON.stringify(e)).join("\n") + "\n";

    const headers: Record<string, string> = {
      Authorization: `Bearer ${this.config.key}`,
      "Content-Type": "application/x-ndjson",
    };

    let body: BodyInit = ndjson;
    const gz = gzipNdjson(ndjson);
    if (gz !== null) {
      headers["Content-Encoding"] = "gzip";
      body = gz as BodyInit;
    }

    try {
      const res = await fetch(this.envelopesUrl, {
        // A stalled connection must eventually release the shared flush.
        signal: globalThis.AbortSignal?.timeout?.(15_000),
        method: "POST",
        headers,
        body,
      });
      // A 4xx means the batch itself was refused; sending it again cannot help.
      if (res && (res.status === 408 || res.status === 429 || res.status >= 500)) {
        this.requeue(envelopes, `HTTP ${res.status}`);
        return;
      }
      this.failures = 0;
      this.backoffUntil = 0;
      if (res && !res.ok && this.config.debug) {
        console.warn("[s10-node] batch refused", res.status);
      }
    } catch (e) {
      this.requeue(envelopes, e);
    }
  }

  /**
   * Put a failed batch back at the front of the queue for the next flush.
   * Safe to repeat: ingest ignores a `signal_id` it has already stored.
   */
  private requeue(envelopes: SignalEnvelope[], why: unknown): void {
    if (this.config.debug) console.warn("[s10-node] send failed", why);
    if (this.destroyed) return;
    const max = this.config.maxRetries ?? 3;
    const retry = envelopes.filter((e) => {
      const n = (this.attempts.get(e) ?? 0) + 1;
      this.attempts.set(e, n);
      return n <= max;
    });
    this.failures++;
    this.backoffUntil = Date.now() + Math.min(30_000, 1000 * 2 ** (this.failures - 1));
    if (retry.length === 0) return;
    this.queue = retry.concat(this.queue);
    if (this.queue.length > this.queueLimit) this.queue.length = this.queueLimit;
  }

  destroy(): void {
    this.destroyed = true;
    void this.flush();
    if (this.flushTimer !== undefined) {
      clearInterval(this.flushTimer);
      this.flushTimer = undefined;
    }
  }

  queueSize(): number {
    return this.queue.length;
  }

  peekQueue(): SignalEnvelope[] {
    return [...this.queue];
  }

  createRequestScope(traceId?: string): S10NodeClient {
    const scope = new S10NodeClientImpl({
      ...this.config,
      _scopeMode: true,
    });
    // Inherit identity from parent at creation time
    scope.anonymousId = this.anonymousId;
    scope.sessionId = this.sessionId;
    scope.distinctId = this.distinctId;
    // Stamp trace_id if provided
    scope._traceId = traceId;
    return scope;
  }
}

export function createS10Node(config: S10NodeConfig): S10NodeClient {
  return new S10NodeClientImpl(config);
}
export * from "./answer-cache.js";

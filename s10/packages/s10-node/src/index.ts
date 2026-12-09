/**
 * @s10/node — S10 v2 Node/Bun server SDK.
 *
 * Sends SignalEnvelopes to s10-ingest via POST /v2/envelopes (NDJSON, optional gzip).
 */

import { generationEnvelope, type AiGeneration } from "./ai-generation.js";
export type { AiGeneration } from "./ai-generation.js";

import { gzipSync } from "node:zlib";

import {
  buildEnvelope,
  generateUlid,
  type AttrValue,
  type Breadcrumb,
  type Resource,
  type SignalCategory,
  type SignalEnvelope,
  type SignalKind,
} from "@jdetle/s10-schema";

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
  /** @internal — scope mode skips the auto-flush timer. */
  _scopeMode?: boolean;
}

export interface S10NodeClient {
  generation(attempt: AiGeneration): void;
  event(name: string, attrs?: Record<string, unknown>): void;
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
    this._breadcrumbLimit = Math.min(this.config.breadcrumbLimit ?? 20, 50);
    this.envelopesUrl = resolveEnvelopesUrl(this.config.ingestUrl);
    this.anonymousId = this.config.anonymousId ?? generateUlid();
    this.sessionId = this.config.sessionId ?? generateUlid();
    this.distinctId = this.config.distinctId;

    if (!this.config._scopeMode && this.config.flushIntervalMs > 0) {
      this.flushTimer = setInterval(() => {
        if (!this.destroyed) void this.flush();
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

  private identity(): SignalEnvelope["identity"] {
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

    this._recordBreadcrumb(env);
    this.queue.push(env);

    if (this.config.debug) {
      console.log("[s10-node]", kind, partial.name ?? "", env.signal_id);
    }

    if (this.queue.length >= this.config.batchSize) {
      void this.flush();
    }
  }

  event(name: string, attrs?: Record<string, unknown>): void {
    this.enqueue("event", {
      name,
      attributes: normalizeAttrs(attrs),
    });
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

  async flush(): Promise<void> {
    if (this.queue.length === 0) return;
    const batch = this.queue.splice(0, this.config.batchSize);
    await this.send(batch);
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
      await fetch(this.envelopesUrl, {
        method: "POST",
        headers,
        body,
      });
    } catch (e) {
      if (this.config.debug) {
        console.warn("[s10-node] send failed", e);
      }
    }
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

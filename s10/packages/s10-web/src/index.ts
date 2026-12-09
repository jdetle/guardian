/**
 * @s10/web — S10 v2 browser + Edge SDK.
 *
 * Sends SignalEnvelopes to s10-ingest via /v2/envelopes (NDJSON + gzip).
 * Drop-in replacement for @agentdds/vortex-sdk-js with a richer contract.
 */

import {
  buildEnvelope,
  generateUlid,
  type Breadcrumb,
  type DomNode,
  type DomSnapshot,
  type SignalCategory,
  type SignalEnvelope,
  type SignalKind,
} from "@jdetle/s10-schema";

import { onCLS, onFCP, onINP, onLCP, onTTFB, type Metric } from "web-vitals";

import {
  mirrorEvent,
  mirrorIdentify,
  type ConsentState,
  type MirrorConfig,
} from "./mirror.js";

// ── Config ────────────────────────────────────────────────────────────────────

export interface S10Config {
  /** Base URL of the s10-ingest service. */
  ingestUrl: string;
  /** Ingest bearer key for this tenant (s10_ingest_{tenant}_{random}). */
  key: string;
  /** Max envelopes per batch before auto-flush. Default: 10. */
  batchSize?: number;
  /** Auto-flush interval in ms. Default: 2000. */
  flushIntervalMs?: number;
  /** Auto-track page views on init and route changes. Default: true. */
  autoPageViews?: boolean;
  /** Auto-track Core Web Vitals (LCP, CLS, INP, FCP, TTFB). Default: true. */
  autoWebVitals?: boolean;
  /** Debug logging. Default: false. */
  debug?: boolean;
  /** Vendor SDKs to mirror events to alongside s10. */
  mirror?: MirrorConfig;
  /** Consent state — controls which mirror calls are made. */
  consent?: ConsentState;
  /** Number of recent non-bug events to keep in the breadcrumb ring buffer. Default: 20, max: 50. */
  breadcrumbLimit?: number;
  /** Capture a DOM snapshot on bug() calls. Default: true. */
  capturedomSnapshot?: boolean;
  /** Auto-attach click/focus/input breadcrumbs from DOM events. Default: true. */
  autoDomBreadcrumbs?: boolean;
  /** Capture leaf text content in DOM snapshots. Default: false. */
  captureText?: boolean;
  /** Max nodes to serialize in a DOM snapshot. Default: 500, capped at 2000. */
  domSnapshotMaxNodes?: number;
  /** Max depth to recurse in a DOM snapshot. Default: 20, capped at 40. */
  domSnapshotMaxDepth?: number;
}

export type { MirrorConfig, ConsentState };

// ── Session / identity storage ─────────────────────────────────────────────────

const ANON_ID_KEY = "s10_anon_id";
const SESSION_KEY = "s10_session";
const SESSION_TIMEOUT_MS = 30 * 60 * 1000;

function getAnonymousId(): string {
  try {
    let id = localStorage.getItem(ANON_ID_KEY);
    if (!id) {
      id = generateUlid();
      localStorage.setItem(ANON_ID_KEY, id);
    }
    return id;
  } catch {
    return generateUlid();
  }
}

function getSessionId(): string {
  try {
    const raw = sessionStorage.getItem(SESSION_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as { id: string; lastActivity: number };
      if (Date.now() - parsed.lastActivity < SESSION_TIMEOUT_MS) {
        parsed.lastActivity = Date.now();
        sessionStorage.setItem(SESSION_KEY, JSON.stringify(parsed));
        return parsed.id;
      }
    }
    const newSession = { id: generateUlid(), lastActivity: Date.now() };
    sessionStorage.setItem(SESSION_KEY, JSON.stringify(newSession));
    return newSession.id;
  } catch {
    return generateUlid();
  }
}

// ── Device / UTM detection ────────────────────────────────────────────────────

function detectDevice(): {
  device_type: string;
  os: string;
  browser: string;
} {
  if (typeof navigator === "undefined") {
    return { device_type: "unknown", os: "unknown", browser: "unknown" };
  }
  const ua = navigator.userAgent;
  const device_type = /Mobi|Android/i.test(ua)
    ? "mobile"
    : /Tablet|iPad/i.test(ua)
      ? "tablet"
      : "desktop";

  let os = "unknown";
  if (/Windows/i.test(ua)) os = "Windows";
  else if (/Mac OS/i.test(ua)) os = "macOS";
  else if (/Linux/i.test(ua)) os = "Linux";
  else if (/Android/i.test(ua)) os = "Android";
  else if (/iPhone|iPad/i.test(ua)) os = "iOS";

  let browser = "unknown";
  if (/Chrome/i.test(ua) && !/Edg/i.test(ua)) browser = "Chrome";
  else if (/Safari/i.test(ua) && !/Chrome/i.test(ua)) browser = "Safari";
  else if (/Firefox/i.test(ua)) browser = "Firefox";
  else if (/Edg/i.test(ua)) browser = "Edge";

  return { device_type, os, browser };
}

function getUtm(): Record<string, string> {
  if (typeof window === "undefined") return {};
  const params = new URLSearchParams(window.location.search);
  const utm: Record<string, string> = {};
  for (const key of [
    "utm_source",
    "utm_medium",
    "utm_campaign",
    "utm_content",
    "utm_term",
  ]) {
    const val = params.get(key);
    if (val) utm[key] = val;
  }
  return utm;
}

// ── Compression ───────────────────────────────────────────────────────────────

async function gzipString(text: string): Promise<Uint8Array | null> {
  if (
    typeof CompressionStream === "undefined" ||
    typeof Response === "undefined"
  ) {
    return null;
  }
  try {
    const stream = new CompressionStream("gzip");
    const writer = stream.writable.getWriter();
    const encoder = new TextEncoder();
    writer.write(encoder.encode(text));
    writer.close();
    const buf = await new Response(stream.readable).arrayBuffer();
    return new Uint8Array(buf);
  } catch {
    return null;
  }
}

// ── DOM utilities ─────────────────────────────────────────────────────────────

/**
 * Return a short CSS-like selector for an element, used in DOM breadcrumbs.
 * Priority: #id > [data-testid] > [data-s10] > tag.class1.class2
 * Result is capped at 80 chars.
 */
export function getElementSelector(el: Element): string {
  let selector: string;
  if (el.id) {
    selector = `#${el.id}`;
  } else {
    const testId = el.getAttribute("data-testid");
    if (testId) {
      selector = `[data-testid="${testId}"]`;
    } else {
      const s10Attr = el.getAttribute("data-s10");
      if (s10Attr) {
        selector = `[data-s10="${s10Attr}"]`;
      } else {
        const tag = el.tagName.toLowerCase();
        const classes = Array.from(el.classList).slice(0, 2);
        selector = classes.length > 0 ? `${tag}.${classes.join(".")}` : tag;
      }
    }
  }
  return selector.slice(0, 80);
}

/** Tags to skip entirely during DOM serialization. */
const DOM_SKIP_TAGS = new Set(["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "SVG"]);

/** Attributes to include in DOM snapshot nodes. */
const DOM_INCLUDE_ATTRS = new Set(["role", "aria-label", "aria-describedby", "type", "href", "name"]);

/** Input types that are sensitive — strip the type attribute from snapshots. */
const SENSITIVE_INPUT_TYPES = new Set(["password", "hidden", "email", "tel"]);

interface DomSerializeCounter {
  count: number;
  truncated: boolean;
}

function serializeDomNode(
  el: Element,
  depth: number,
  counter: DomSerializeCounter,
  config: { maxNodes: number; maxDepth: number; captureText: boolean },
): DomNode | null {
  if (counter.count >= config.maxNodes) {
    counter.truncated = true;
    return null;
  }

  const tagUpper = el.tagName.toUpperCase();
  if (DOM_SKIP_TAGS.has(tagUpper)) return null;
  if (el.hasAttribute("hidden")) return null;
  if (el.getAttribute("aria-hidden") === "true") return null;

  counter.count++;

  const node: DomNode = { tag: el.tagName.toLowerCase() };

  if (el.id) node.id = el.id;

  const classes = Array.from(el.classList);
  if (classes.length > 0) node.classes = classes;

  // Build attrs
  const attrs: Record<string, string> = {};
  const isSensitiveInput =
    tagUpper === "INPUT" && SENSITIVE_INPUT_TYPES.has((el.getAttribute("type") ?? "").toLowerCase());

  for (const attrName of DOM_INCLUDE_ATTRS) {
    if (attrName === "type" && isSensitiveInput) continue;
    const val = el.getAttribute(attrName);
    if (val !== null) {
      // Cross-origin href: replace with [external]
      if (attrName === "href" && val.startsWith("http")) {
        if (typeof window !== "undefined" && !val.startsWith(window.location.origin)) {
          attrs[attrName] = "[external]";
        } else {
          // Strip query params
          try {
            const url = new URL(val, typeof window !== "undefined" ? window.location.origin : undefined);
            attrs[attrName] = url.pathname;
          } catch {
            attrs[attrName] = val;
          }
        }
      } else {
        attrs[attrName] = val;
      }
    }
  }

  // data-* attributes (keys only, values truncated at 100 chars)
  for (const attr of el.attributes) {
    if (attr.name.startsWith("data-")) {
      attrs[attr.name] = attr.value.length > 100 ? "[truncated]" : attr.value;
    }
  }

  if (Object.keys(attrs).length > 0) node.attrs = attrs;

  // Text content for leaf nodes
  if (
    config.captureText &&
    tagUpper !== "INPUT" &&
    tagUpper !== "TEXTAREA" &&
    el.children.length === 0
  ) {
    const text = (el.textContent ?? "").trim();
    if (text.length > 0 && text.length <= 50) {
      node.attrs = { ...(node.attrs ?? {}), _text: text };
    }
  }

  // Recurse into children
  if (depth < config.maxDepth) {
    const children: DomNode[] = [];
    for (const child of el.children) {
      if (counter.count >= config.maxNodes) {
        counter.truncated = true;
        break;
      }
      const childNode = serializeDomNode(child, depth + 1, counter, config);
      if (childNode !== null) children.push(childNode);
    }
    if (children.length > 0) node.children = children;
  } else if (el.children.length > 0) {
    counter.truncated = true;
  }

  return node;
}

/**
 * Serialize a DOM element tree into a DomNode structure.
 * Synchronous, safe to call on the main thread.
 */
export function serializeDom(
  root: Element,
  config: { maxNodes: number; maxDepth: number; captureText: boolean },
): { node: DomNode; count: number; truncated: boolean } {
  const counter: DomSerializeCounter = { count: 0, truncated: false };
  const node = serializeDomNode(root, 0, counter, config) ?? {
    tag: root.tagName.toLowerCase(),
  };
  return { node, count: counter.count, truncated: counter.truncated };
}

// ── SDK client ────────────────────────────────────────────────────────────────

export interface S10Client {
  event(name: string, attrs?: Record<string, unknown>): void;
  identify(userId: string, traits?: Record<string, unknown>): void;
  page(name?: string, attrs?: Record<string, unknown>): void;
  bug(err: Error, ctx?: Record<string, unknown>): void;
  /**
   * Record a named measurement set as a `kind=metric` envelope —
   * `metric("http.api.request", { duration_ms: 12 }, { route: "/api/x" })`.
   * Non-finite values are dropped (JSON has no NaN/Infinity); an empty
   * measurement set emits nothing.
   */
  metric(name: string, measurements: Record<string, number>, attrs?: Record<string, unknown>): void;
  flush(): Promise<void>;
  destroy(): void;
  /** Test helper: current queue length */
  queueSize(): number;
  /** Test helper: peek at queued envelopes */
  peekQueue(): SignalEnvelope[];
}

type ResolvedS10Config = S10Config & {
  batchSize: number;
  flushIntervalMs: number;
  autoPageViews: boolean;
  autoWebVitals: boolean;
  debug: boolean;
  breadcrumbLimit: number;
  capturedomSnapshot: boolean;
  autoDomBreadcrumbs: boolean;
  captureText: boolean;
  domSnapshotMaxNodes: number;
  domSnapshotMaxDepth: number;
};

class S10ClientImpl implements S10Client {
  private config: ResolvedS10Config;
  private queue: SignalEnvelope[] = [];
  private anonymousId: string;
  private distinctId: string | undefined;
  private flushTimer: ReturnType<typeof setInterval> | undefined;
  private destroyed = false;
  private _breadcrumbs: Breadcrumb[] = [];
  private _breadcrumbLimit: number;

  constructor(config: S10Config) {
    this.config = {
      batchSize: 10,
      flushIntervalMs: 2000,
      autoPageViews: true,
      autoWebVitals: true,
      debug: false,
      breadcrumbLimit: 20,
      capturedomSnapshot: true,
      autoDomBreadcrumbs: true,
      captureText: false,
      domSnapshotMaxNodes: 500,
      domSnapshotMaxDepth: 20,
      ...config,
    };
    this._breadcrumbLimit = Math.min(this.config.breadcrumbLimit, 50);
    this.anonymousId = getAnonymousId();
    this.start();
    if (this.config.autoDomBreadcrumbs !== false && typeof document !== "undefined") {
      this.observeDomInteractions();
    }
  }

  private start(): void {
    if (this.config.flushIntervalMs > 0) {
      this.flushTimer = setInterval(() => {
        if (!this.destroyed) this.flush();
      }, this.config.flushIntervalMs);
    }

    if (typeof document !== "undefined") {
      document.addEventListener("visibilitychange", () => {
        // Synchronous so the queue actually reaches the network as the page
        // freezes — an awaited gzip flush() drops the batch on hard hide.
        if (document.visibilityState === "hidden") this.flushSync();
      });
    }

    if (this.config.autoPageViews) {
      this.page();
      this.observeNavigation();
    }

    if (this.config.autoWebVitals) {
      this.observeWebVitals();
    }
  }

  private buildContext(): SignalEnvelope["context"] {
    if (typeof window === "undefined") return undefined;
    const device = detectDevice();
    const utm = getUtm();
    return {
      current_url: window.location.href,
      pathname: window.location.pathname,
      referrer: (typeof document !== "undefined" && document.referrer) || undefined,
      screen_width: window.screen?.width,
      screen_height: window.screen?.height,
      device_type: device.device_type,
      os: device.os,
      browser: device.browser,
      ...utm,
    };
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

  private _recordRawBreadcrumb(b: Breadcrumb): void {
    if (this._breadcrumbs.length >= this._breadcrumbLimit) {
      this._breadcrumbs.shift();
    }
    this._breadcrumbs.push(b);
  }

  private enqueue(kind: SignalKind, partial: Partial<SignalEnvelope>): SignalEnvelope {
    if (this.destroyed) return null as unknown as SignalEnvelope;

    const env = buildEnvelope({
      kind,
      identity: {
        distinct_id: this.distinctId,
        anonymous_id: this.anonymousId,
        session_id: getSessionId(),
      },
      context: this.buildContext(),
      ...partial,
    });

    this._recordBreadcrumb(env);
    this.queue.push(env);

    if (this.config.debug) {
      console.log("[s10]", kind, partial.name ?? "", env);
    }

    if (this.queue.length >= this.config.batchSize) {
      this.flush();
    }

    return env;
  }

  event(name: string, attrs?: Record<string, unknown>): void {
    const env = this.enqueue("event", {
      name,
      attributes: attrs
        ? Object.fromEntries(
            Object.entries(attrs).map(([k, v]) => [k, v as string | number | boolean | null])
          )
        : undefined,
    });
    if (this.config.mirror && env) {
      mirrorEvent(
        name,
        attrs ?? {},
        this.config.mirror,
        this.config.consent ?? {},
        { signalId: env.signal_id },
      );
    }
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
      attributes: attrs
        ? Object.fromEntries(
            Object.entries(attrs).map(([k, v]) => [k, v as string | number | boolean | null])
          )
        : undefined,
    });
  }

  identify(userId: string, traits?: Record<string, unknown>): void {
    this.distinctId = userId;
    this.enqueue("identify", {
      identity: {
        distinct_id: userId,
        anonymous_id: this.anonymousId,
        session_id: getSessionId(),
      },
      attributes: traits
        ? Object.fromEntries(
            Object.entries(traits).map(([k, v]) => [k, v as string | number | boolean | null])
          )
        : undefined,
    });
    if (this.config.mirror) {
      mirrorIdentify(userId, traits ?? {}, this.config.mirror, this.config.consent ?? {});
    }
  }

  page(name?: string, attrs?: Record<string, unknown>): void {
    this.enqueue("page", {
      name: name ?? (typeof document !== "undefined" ? document.title : undefined),
      category: "navigation" as SignalCategory,
      attributes: attrs
        ? Object.fromEntries(
            Object.entries(attrs).map(([k, v]) => [k, v as string | number | boolean | null])
          )
        : undefined,
    });
  }

  bug(err: Error, ctx?: Record<string, unknown>): void {
    const domSnapshot: DomSnapshot | undefined =
      this.config.capturedomSnapshot !== false && typeof document !== "undefined"
        ? (() => {
            const maxNodes = Math.min(this.config.domSnapshotMaxNodes ?? 500, 2000);
            const maxDepth = Math.min(this.config.domSnapshotMaxDepth ?? 20, 40);
            const body = document.body ?? document.documentElement;
            if (!body) return undefined;
            const { node, count, truncated } = serializeDom(body, {
              maxNodes,
              maxDepth,
              captureText: this.config.captureText === true,
            });
            return {
              url: typeof window !== "undefined" ? window.location.href : "",
              occurred_at: new Date().toISOString(),
              root: node,
              node_count: count,
              truncated,
            } satisfies DomSnapshot;
          })()
        : undefined;

    this.enqueue("bug", {
      name: err.message,
      category: "error" as SignalCategory,
      bug: {
        fingerprint: undefined,
        stack: err.stack,
        breadcrumbs: [...this._breadcrumbs],
        release: undefined,
        dom_snapshot: domSnapshot,
      },
      attributes: ctx
        ? Object.fromEntries(
            Object.entries(ctx).map(([k, v]) => [k, v as string | number | boolean | null])
          )
        : undefined,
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
    const url = `${this.config.ingestUrl}/v2/envelopes`;

    try {
      const compressed = await gzipString(ndjson);
      const headers: Record<string, string> = {
        Authorization: `Bearer ${this.config.key}`,
        "Content-Type": "application/x-ndjson",
      };

      let body: string | Uint8Array = ndjson;
      if (compressed) {
        headers["Content-Encoding"] = "gzip";
        body = compressed;
      }

      await fetch(url, {
        method: "POST",
        headers,
        body: body as BodyInit,
        keepalive: true,
      });
    } catch (e) {
      if (this.config.debug) {
        console.warn("[s10] send failed", e);
      }
    }
  }

  /**
   * Terminal flush for page-hide. Unlike `flush()`, this never awaits gzip:
   * on `visibilitychange`/`pagehide` the page can freeze before an awaited
   * promise resolves, so an awaited-compression send drops the batch. We
   * splice the whole queue and dispatch one uncompressed keepalive `fetch`
   * synchronously, getting the request onto the network before teardown.
   * Hide batches are tiny (a handful of envelopes), so skipping compression
   * costs nothing and stays well under the keepalive payload cap.
   */
  private flushSync(): void {
    if (this.queue.length === 0) return;
    const batch = this.queue.splice(0, this.queue.length);
    const ndjson = batch.map((e) => JSON.stringify(e)).join("\n") + "\n";
    const url = `${this.config.ingestUrl}/v2/envelopes`;
    try {
      // Dispatch synchronously; swallow the async rejection so an unload-time
      // network failure never surfaces as an unhandled rejection.
      void fetch(url, {
        method: "POST",
        headers: {
          Authorization: `Bearer ${this.config.key}`,
          "Content-Type": "application/x-ndjson",
        },
        body: ndjson,
        keepalive: true,
      }).catch((e) => {
        if (this.config.debug) console.warn("[s10] sync send failed", e);
      });
    } catch (e) {
      if (this.config.debug) console.warn("[s10] sync send threw", e);
    }
  }

  destroy(): void {
    this.destroyed = true;
    this.flush();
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

  private observeDomInteractions(): void {
    if (typeof document === "undefined") return;

    document.addEventListener(
      "click",
      (e) => {
        const el = e.target as Element | null;
        if (!el?.tagName) return;
        this._recordRawBreadcrumb({
          signal_id: generateUlid(),
          kind: "event" as SignalKind,
          name: "dom:click",
          occurred_at: new Date().toISOString(),
          attributes: {
            selector: getElementSelector(el),
            tag: el.tagName.toLowerCase(),
            ...(el.getAttribute("aria-label")
              ? { "aria-label": el.getAttribute("aria-label")! }
              : {}),
          },
        });
      },
      { capture: true, passive: true },
    );

    document.addEventListener(
      "focusin",
      (e) => {
        const el = e.target as Element | null;
        const tag = el?.tagName?.toLowerCase();
        if (!tag || !["input", "select", "textarea", "button"].includes(tag)) return;
        this._recordRawBreadcrumb({
          signal_id: generateUlid(),
          kind: "event" as SignalKind,
          name: "dom:focus",
          occurred_at: new Date().toISOString(),
          attributes: {
            selector: getElementSelector(el!),
            input_type: el!.getAttribute("type") ?? tag,
          },
        });
      },
      { capture: true, passive: true },
    );

    let inputTimer: ReturnType<typeof setTimeout> | undefined;
    document.addEventListener(
      "input",
      (e) => {
        const el = e.target as Element | null;
        if (!el?.tagName) return;
        clearTimeout(inputTimer);
        inputTimer = setTimeout(() => {
          this._recordRawBreadcrumb({
            signal_id: generateUlid(),
            kind: "event" as SignalKind,
            name: "dom:input",
            occurred_at: new Date().toISOString(),
            attributes: {
              selector: getElementSelector(el),
              input_type: el.getAttribute("type") ?? el.tagName.toLowerCase(),
            },
          });
        }, 500);
      },
      { capture: true, passive: true },
    );
  }

  private observeNavigation(): void {
    if (typeof window === "undefined") return;
    if (typeof MutationObserver === "undefined") return;
    let lastPathname = window.location.pathname;
    const observer = new MutationObserver(() => {
      if (window.location.pathname !== lastPathname) {
        lastPathname = window.location.pathname;
        this.page();
      }
    });
    if (typeof document !== "undefined" && (document.body ?? document.documentElement)) {
      observer.observe(document.body ?? document.documentElement, {
        childList: true,
        subtree: true,
      });
    }
  }

  /**
   * Report the five Core Web Vitals via Google's `web-vitals` library, which
   * handles bfcache restores, attribution, and the metric-finalization timing
   * the raw PerformanceObserver API leaves to the caller.
   *
   * Vitals finalize at different times, so instead of one event per metric we
   * coalesce them into batched `web_vitals` events and partition the five keys
   * across two delivery phases so each key ships EXACTLY ONCE per pageview
   * (no double-counting in percentile aggregates, and stable attribute
   * key-sets for the ingest cardinality guard):
   *
   *   - Load batch  — `ttfb_ms`, `fcp_ms` finalize during load and ship on a
   *     short debounce, so they survive a hard tab-kill before page-hide.
   *   - Hide batch  — `lcp_ms`, `cls`, `inp_ms` aren't authoritative until the
   *     page is hidden (LCP can update on interaction, CLS accumulates, INP
   *     needs interaction), so they ship only on the terminal drain.
   *
   * Each measurement key carries its own `web_vitals.<key>.rating` /
   * `web_vitals.<key>.id` attributes. CLS is unitless (and 0 is the perfect
   * score, not a missing value); the rest are milliseconds.
   */
  private observeWebVitals(): void {
    if (typeof window === "undefined") return;

    // ttfb/fcp finalize during load → ship on the debounce. lcp/cls/inp wait
    // for the hide drain. The debounce (1s) is < flushIntervalMs (2s) so the
    // load batch rides the very next queue tick rather than waiting a cycle.
    const LOAD_KEYS = ["ttfb_ms", "fcp_ms"];
    const DEBOUNCE_MS = 1000;

    const buffer = new Map<string, { value: number; rating: string; id: string }>();
    const shipped = new Set<string>();
    let debounce: ReturnType<typeof setTimeout> | undefined;

    // Vitals describe the page that was loaded, not wherever the user has
    // navigated by the time CLS/INP finalize — pin the load-time URL so a late
    // hide batch is attributed to the measured page. (rust-blog uses hard
    // navigations, so there is no SPA soft-nav to reset here; a future SPA
    // consumer would also reset pin + shipped on route change.)
    let pageUrl = window.location.href;
    let pagePath = window.location.pathname;

    // Drain the given keys (those buffered and not yet shipped this pageview)
    // into ONE batched event, removing + marking them so they never re-ship.
    // No-op when nothing is drainable, so it is safe to call repeatedly.
    const drain = (keys: Iterable<string>): void => {
      const measurements: Record<string, number> = {};
      const attributes: Record<string, string> = {};
      let n = 0;
      for (const key of [...keys]) {
        const m = buffer.get(key);
        if (m === undefined || shipped.has(key)) continue;
        measurements[key] = m.value;
        attributes[`web_vitals.${key}.rating`] = m.rating;
        attributes[`web_vitals.${key}.id`] = m.id;
        shipped.add(key);
        buffer.delete(key);
        n++;
      }
      if (n === 0) return;
      this.enqueue("event", {
        name: "web_vitals",
        category: "performance" as SignalCategory,
        measurements,
        attributes,
        context: {
          ...this.buildContext(),
          current_url: pageUrl,
          pathname: pagePath,
        },
      });
    };

    const scheduleLoadFlush = () => {
      if (debounce !== undefined) clearTimeout(debounce);
      debounce = setTimeout(() => {
        debounce = undefined;
        drain(LOAD_KEYS);
      }, DEBOUNCE_MS);
    };

    // Terminal drain: ship every remaining metric (hide-finalized lcp/cls/inp
    // plus any load metric the debounce hasn't shipped yet) and push it to the
    // network synchronously — an awaited gzip flush would resolve after the
    // page froze. Idempotent: drained keys are removed, so a second fire (e.g.
    // visibilitychange then pagehide) no-ops.
    const drainAndShip = () => {
      if (debounce !== undefined) {
        clearTimeout(debounce);
        debounce = undefined;
      }
      // Drain any already-queued envelopes first so the vitals enqueue below
      // lands in a near-empty queue and can't trip enqueue()'s batchSize
      // auto-flush (which would ship it via the async gzip path and lose it).
      this.flushSync();
      drain(buffer.keys());
      this.flushSync();
    };

    const report = (measurementKey: string, isMilliseconds: boolean) => {
      return (metric: Metric) => {
        // Already delivered this pageview — ignore late re-reports.
        if (shipped.has(measurementKey)) return;
        // Latest value wins until shipped (CLS grows, LCP can update), so the
        // hide drain always ships the authoritative final value.
        buffer.set(measurementKey, {
          value: isMilliseconds ? Math.round(metric.value) : metric.value,
          rating: metric.rating,
          id: metric.id,
        });
        if (LOAD_KEYS.includes(measurementKey)) scheduleLoadFlush();
      };
    };

    onLCP(report("lcp_ms", true));
    onINP(report("inp_ms", true));
    onFCP(report("fcp_ms", true));
    onTTFB(report("ttfb_ms", true));
    onCLS(report("cls", false));

    // Registered AFTER the on*() calls so web-vitals' synchronous hide-reports
    // (LCP/CLS/INP) populate the buffer before this drain runs in the same
    // visibilitychange dispatch. pagehide is wired too: redundant under
    // web-vitals v4 (which finalizes on visibilitychange) but guards future
    // upgrades and browsers that fire pagehide without a prior visibilitychange.
    if (typeof document !== "undefined") {
      document.addEventListener("visibilitychange", () => {
        if (document.visibilityState === "hidden") drainAndShip();
      });
    }
    if (typeof window.addEventListener === "function") {
      window.addEventListener("pagehide", drainAndShip);

      // A bfcache restore starts a fresh measurement cycle (web-vitals re-emits
      // with new ids) — re-pin attribution and allow the new cycle to ship.
      window.addEventListener("pageshow", (e: PageTransitionEvent) => {
        if (e.persisted) {
          pageUrl = window.location.href;
          pagePath = window.location.pathname;
          shipped.clear();
          buffer.clear();
        }
      });
    }
  }
}

export function createS10(config: S10Config): S10Client {
  return new S10ClientImpl(config);
}

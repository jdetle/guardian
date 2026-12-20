/**
 * @s10/web — S10 v2 browser + Edge SDK.
 *
 * Sends SignalEnvelopes to s10-ingest via /v2/envelopes (NDJSON + gzip).
 * Drop-in replacement for @agentdds/vortex-sdk-js with a richer contract.
 */

import {
  assignVariant,
  buildEnvelope,
  buildVital,
  CLICK_ID_PARAMS,
  EXPERIMENT_EXPOSURE_EVENT,
  generateUlid,
  parseForcedVariants,
  parseTouch,
  recordTouch,
  VITALS,
  type Attribution,
  type AttrValue,
  type Breadcrumb,
  type DomNode,
  type DomSnapshot,
  type SignalCategory,
  type SignalEnvelope,
  type SignalKind,
  type Variants,
  type VitalDefinition,
  type VitalName,
  type VitalProps,
} from "@jdetle/s10-schema";

import { onCLS, onFCP, onINP, onLCP, onTTFB, type Metric } from "web-vitals";

import {
  mirrorEvent,
  mirrorIdentify,
  mirrorVital,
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
  /**
   * Deployment environment, stamped on every envelope as `resource.environment`.
   * Use "production" in production: S10's prod-error feed only lists errors
   * tagged `prod` or `production`, so untagged browser errors never reach it.
   */
  environment?: string;
  /** Release identifier, stamped as `resource.service_version` and on bugs. */
  release?: string;
  /** Stamped as `resource.service_name`. */
  serviceName?: string;
  /**
   * Use this anonymous id instead of the one in localStorage. Pass the id your
   * server put in a first-party cookie so the server and the browser assign
   * the same experiment variant (and server-rendered HTML matches the client).
   */
  anonymousId?: string;
  /**
   * Send the anonymous id as `distinct_id` until `identify()` is called.
   * S10's funnel, retention and stickiness queries skip events with no
   * `distinct_id`, so without this, visitors who never sign in are invisible
   * to them. With it, a visitor's events before and after sign-in sit under
   * two ids until the query side stitches them. Default: false.
   */
  anonymousDistinctId?: boolean;
  /** Days a campaign touch keeps being credited on later visits. Default: 30. */
  attributionWindowDays?: number;
  /**
   * Emit `page.engaged` (visible time and scroll depth) when a page is left.
   * Useful for judging landing-page variants before conversions add up.
   * Default: false.
   */
  autoEngagement?: boolean;
  /**
   * Turn clicks on elements marked `data-s10-event="cta.clicked"` into events,
   * with `data-s10-label` as the label. Default: true.
   */
  autoClickEvents?: boolean;
  /** Times a batch is re-sent after a network error, 429 or 5xx. Default: 3. */
  maxRetries?: number;
  /**
   * Record how people use the page, never what they see or type:
   * `ui.click` (which control), `ui.rage_click` (three fast clicks in one
   * spot), `form.submitted` and `form.abandoned` (which form, which field
   * they stopped at). Only selectors and field names are sent; no text, no
   * values. Default: false.
   */
  autoCapture?: boolean;
}

export type { MirrorConfig, ConsentState };
export { VITALS } from "@jdetle/s10-schema";
export type { Attribution, Touch, Variants, VitalName, VitalProps } from "@jdetle/s10-schema";

// ── Session / identity storage ─────────────────────────────────────────────────

const ANON_ID_KEY = "s10_anon_id";
const ATTRIBUTION_KEY = "s10_attribution";
const EXPERIMENTS_KEY = "s10_experiments";
const FORCED_KEY = "s10_exp_forced";
const EXPOSED_KEY = "s10_exp_exposed";
/** `?s10_exp=hero:benefit` pins a variant, so an ad can link to its matching page. */
const FORCE_PARAM = "s10_exp";
const EXPERIMENT_TTL_MS = 30 * 86_400_000;
const MAX_TRACKED_EXPERIMENTS = 10;
const MAX_QUEUE = 1000;

function readJson<T>(store: "localStorage" | "sessionStorage", key: string): T | undefined {
  try {
    const raw = globalThis[store]?.getItem(key);
    return raw ? (JSON.parse(raw) as T) : undefined;
  } catch {
    return undefined;
  }
}

function writeJson(store: "localStorage" | "sessionStorage", key: string, value: unknown): void {
  try {
    globalThis[store]?.setItem(key, JSON.stringify(value));
  } catch {
    // Storage blocked or full: the value lives for this page load only.
  }
}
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

/**
 * A selector for pattern events. Long digit runs are replaced so an element
 * id that embeds a record or user id does not travel with every click.
 */
function patternSelector(el: Element): string {
  return redactName(getElementSelector(el));
}

/** Strip what looks like data from a developer-given name: emails, tokens, ids. */
function redactName(name: string): string {
  return name
    .replace(/[^\s"'\[\]#=]*(?:@|%40)[^"'\]]*/g, "redacted")
    .replace(/[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}/gi, "N")
    .replace(/[A-Za-z0-9]{16,}/g, (run) => (/\d/.test(run) ? "N" : run))
    .replace(/\d{3,}/g, "N");
}

/** A form's label for pattern events: what the developer called it, never its contents. */
function formName(form: Element): string {
  const raw =
    form.getAttribute("data-s10-form") ||
    form.getAttribute("id") ||
    form.getAttribute("name") ||
    "form";
  return redactName(raw).slice(0, 80);
}

/** A field's name for pattern events. Never its value. */
function fieldName(field: Element): string {
  const raw = field.getAttribute("name") || field.getAttribute("id") || field.getAttribute("type") || field.tagName.toLowerCase();
  return redactName(raw).slice(0, 80);
}

function stripClickIds(href: string): string {
  try {
    const url = new URL(href);
    const found = CLICK_ID_PARAMS.filter((p) => url.searchParams.has(p));
    if (found.length === 0) return href;
    for (const p of found) url.searchParams.delete(p);
    return url.toString();
  } catch {
    return href;
  }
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
  /** `withoutPageAddress`: send no URL, path or referrer, and do not mirror it. */
  event(name: string, attrs?: Record<string, unknown>, opts?: { withoutPageAddress?: boolean }): void;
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
  /**
   * Record a business vital (`lead.captured`, `signup.completed`,
   * `payment.succeeded`, ...). The event carries this visitor's first and
   * last campaign touch and their experiment variants, and is mirrored to
   * the ad platforms as the standard event they optimize on.
   */
  vital(name: VitalName, props?: VitalProps): void;
  /**
   * Put this visitor in an experiment and return their variant, or `null`
   * when the key or variants are unusable (show your default). The same
   * visitor always gets the same variant. Records one `experiment.exposure`
   * per session, so call it where the variant is actually shown.
   *
   * In server-rendered apps do not branch the first render on the result:
   * render the server's variant (see `anonymousId`) or switch after mount.
   */
  experiment(key: string, variants: Variants): string | null;
  /** This visitor's first and last campaign touch, to store with a signup. */
  attribution(): Attribution;
  /** The id experiments bucket on. */
  anonymousId(): string;
  /** Update consent at runtime, e.g. from a cookie banner. */
  setConsent(consent: ConsentState): void;
  /**
   * Send one `kind=raw` envelope straight away, outside the event queue, with
   * this visitor's identity. For payloads too large to batch, such as session
   * replay chunks. Resolves to whether ingest accepted it. Ingest does not
   * scrub raw bodies: clean the payload before calling this.
   */
  sendRaw(
    name: string,
    body: unknown,
    attributes?: Record<string, AttrValue>,
    measurements?: Record<string, number>,
    opts?: { unloading?: boolean },
  ): Promise<boolean>;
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
  anonymousDistinctId: boolean;
  attributionWindowDays: number;
  autoEngagement: boolean;
  autoClickEvents: boolean;
  maxRetries: number;
  autoCapture: boolean;
};

class S10ClientImpl implements S10Client {
  private config: ResolvedS10Config;
  private queue: SignalEnvelope[] = [];
  private attempts = new WeakMap<SignalEnvelope, number>();
  private inFlight?: Promise<void>;
  private pendingCount = 0;
  private failures = 0;
  private backoffUntil = 0;
  private touches: Attribution = {};
  private assignments: Record<string, { v: string; at: number }> = {};
  private forced: Record<string, string> = {};
  private exposed = new Set<string>();
  private engagedMs = 0;
  private visibleSince: number | undefined;
  private maxScroll = 0;
  private anonId: string;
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
      anonymousDistinctId: false,
      attributionWindowDays: 30,
      autoEngagement: false,
      autoClickEvents: true,
      maxRetries: 3,
      autoCapture: false,
      ...config,
    };
    if (!Number.isSafeInteger(this.config.batchSize) || this.config.batchSize < 1) {
      this.config.batchSize = 10;
    }
    this._breadcrumbLimit = Math.min(this.config.breadcrumbLimit, 50);
    this.anonId = this.config.anonymousId || getAnonymousId();
    this.loadGrowthState();
    this.start();
    if (this.config.autoDomBreadcrumbs !== false && typeof document !== "undefined") {
      this.observeDomInteractions();
    }
    if (this.config.autoClickEvents && typeof document !== "undefined") {
      this.observeMarkedClicks();
    }
    if (this.config.autoCapture && typeof document !== "undefined") {
      this.observePatterns();
    }
  }

  private start(): void {
    if (this.config.flushIntervalMs > 0) {
      this.flushTimer = setInterval(() => {
        if (!this.destroyed) this.autoFlush();
      }, this.config.flushIntervalMs);
    }

    if (typeof document !== "undefined") {
      if (this.config.autoEngagement) this.observeEngagement();
      document.addEventListener("visibilitychange", () => {
        // Synchronous so the queue actually reaches the network as the page
        // freezes — an awaited gzip flush() drops the batch on hard hide.
        if (document.visibilityState === "hidden") {
          this.reportEngagement();
          this.flushSync();
        } else if (this.config.autoEngagement) {
          this.visibleSince = Date.now();
        }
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
    // The URL's own utm_* win; otherwise credit the stored campaign touch, so
    // events after the landing page still say which campaign brought the visit.
    const urlUtm = getUtm();
    const utm = Object.keys(urlUtm).length > 0 ? urlUtm : this.touchUtm();
    return {
      current_url: this.consentedUrl(window.location.href),
      pathname: window.location.pathname,
      referrer: (typeof document !== "undefined" && this.consentedUrl(document.referrer)) || undefined,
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

  /** The device only: campaign values come from the address too. */
  private addresslessContext(): SignalEnvelope["context"] {
    return Object.fromEntries(
      Object.entries(this.buildContext() ?? {}).filter(
        ([k]) => !["current_url", "pathname", "referrer"].includes(k) && !k.startsWith("utm_"),
      ),
    );
  }

  private enqueue(kind: SignalKind, partial: Partial<SignalEnvelope>): SignalEnvelope {
    if (this.destroyed) return null as unknown as SignalEnvelope;

    const resource = this.resource();
    const env = buildEnvelope({
      kind,
      identity: {
        distinct_id: this.effectiveDistinctId(),
        anonymous_id: this.anonId,
        session_id: getSessionId(),
      },
      context: this.buildContext(),
      ...(resource ? { resource } : {}),
      ...partial,
    });

    this._recordBreadcrumb(env);
    this.queue.push(env);

    if (this.config.debug) {
      console.log("[s10]", kind, partial.name ?? "", env);
    }

    const cap = Math.max(MAX_QUEUE, this.config.batchSize);
    if (this.queue.length > cap) this.queue.splice(0, this.queue.length - cap);

    if (this.queue.length >= this.config.batchSize) {
      this.autoFlush();
    }

    return env;
  }

  /**
   * The timer's and the batch-size trigger's flush. After a failed send it
   * waits (1s, 2s, 4s ... 30s) so an outage does not use up every retry
   * within a few events. An explicit `flush()` always sends.
   */
  private autoFlush(): void {
    if (!this.inFlight && Date.now() >= this.backoffUntil) void this.flush();
  }

  event(name: string, attrs?: Record<string, unknown>, opts: { withoutPageAddress?: boolean } = {}): void {
    const env = this.enqueue("event", {
      name,
      // Ad platforms read the address themselves, so such an event is not mirrored below.
      ...(opts.withoutPageAddress ? { context: this.addresslessContext() } : {}),
      attributes: attrs
        ? Object.fromEntries(
            Object.entries(attrs).map(([k, v]) => [k, v as string | number | boolean | null])
          )
        : undefined,
    });
    if (this.config.mirror && env && !opts.withoutPageAddress) {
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

  vital(name: VitalName, props: VitalProps = {}): void {
    if (!(name in VITALS)) return;
    const consent = this.config.consent ?? {};
    const built = buildVital(name, props, {
      attribution: this.touches,
      experiments: this.activeExperiments(),
      includeClickId: consent.marketing !== false,
    });
    const env = this.enqueue("event", {
      name: built.name,
      category: built.category as SignalCategory,
      attributes: built.attributes,
      measurements: built.measurements,
    });
    if (this.config.mirror && env) {
      mirrorVital(
        name,
        VITALS[name] as VitalDefinition,
        { value: props.value, currency: built.attributes.currency as string, label: props.label, plan: props.plan },
        this.config.mirror,
        consent,
        { signalId: env.signal_id },
      );
    }
  }

  experiment(key: string, variants: Variants): string | null {
    const names = Array.isArray(variants) ? (variants as readonly string[]) : Object.keys(variants);
    const pinned = this.forced[key];
    const forced = pinned !== undefined && names.includes(pinned);
    const variant = forced ? pinned : assignVariant(key, this.anonId, variants);
    if (variant === null) return null;

    if (this.assignments[key]?.v !== variant) {
      this.assignments[key] = { v: variant, at: Date.now() };
      const newest = Object.entries(this.assignments)
        .sort((a, b) => b[1].at - a[1].at)
        .slice(0, MAX_TRACKED_EXPERIMENTS);
      this.assignments = Object.fromEntries(newest);
      writeJson("localStorage", EXPERIMENTS_KEY, this.assignments);
    }

    const seen = `${key}=${variant}`;
    if (!this.exposed.has(seen)) {
      this.exposed.add(seen);
      writeJson("sessionStorage", EXPOSED_KEY, [...this.exposed].slice(-50));
      this.enqueue("event", {
        name: EXPERIMENT_EXPOSURE_EVENT,
        category: "product" as SignalCategory,
        attributes: { experiment: key, variant, forced },
      });
    }
    return variant;
  }

  /** A page address as it may be sent: no ad click ids without marketing consent. */
  private consentedUrl(url: string): string {
    return this.config.consent?.marketing === false ? stripClickIds(url) : url;
  }

  attribution(): Attribution {
    return this.consented(this.touches);
  }

  /** Without marketing consent, ad click ids are not stored or handed out. */
  private consented(a: Attribution): Attribution {
    if (this.config.consent?.marketing !== false) return { ...a };
    const blank = (t: Attribution["first"]) => t && { ...t, click_id: "", click_id_type: "" };
    return {
      ...(a.first ? { first: blank(a.first) } : {}),
      ...(a.last ? { last: blank(a.last) } : {}),
    };
  }

  anonymousId(): string {
    return this.anonId;
  }

  setConsent(consent: ConsentState): void {
    this.config.consent = { ...this.config.consent, ...consent };
    if (this.touches.first || this.touches.last) {
      writeJson("localStorage", ATTRIBUTION_KEY, this.consented(this.touches));
    }
  }

  async sendRaw(
    name: string,
    body: unknown,
    attributes?: Record<string, AttrValue>,
    measurements?: Record<string, number>,
    opts: { unloading?: boolean } = {},
  ): Promise<boolean> {
    if (this.destroyed) return false;
    const resource = this.resource();
    // No page address: it would undo the caller's own URL scrubbing, and by
    // send time the visitor may be on a page the payload was never about.
    const context = this.addresslessContext();
    const env = buildEnvelope({
      kind: "raw",
      name,
      identity: {
        distinct_id: this.effectiveDistinctId(),
        anonymous_id: this.anonId,
        session_id: getSessionId(),
      },
      context,
      ...(resource ? { resource } : {}),
      body,
      attributes,
      measurements,
    });
    const line = JSON.stringify(env) + "\n";
    const url = `${this.config.ingestUrl}/v2/envelopes`;
    const headers: Record<string, string> = {
      Authorization: `Bearer ${this.config.key}`,
      "Content-Type": "application/x-ndjson",
    };
    try {
      if (opts.unloading) {
        // The page is going away: no time to compress. Browsers refuse
        // keepalive bodies over 64 KB, so only small payloads can outlive it.
        void fetch(url, { method: "POST", referrerPolicy: "no-referrer", headers, body: line, keepalive: line.length < 60_000 }).catch(() => {});
        return true;
      }
      const compressed = await gzipString(line);
      if (compressed) headers["Content-Encoding"] = "gzip";
      const res = await fetch(url, { method: "POST", referrerPolicy: "no-referrer", headers, body: (compressed ?? line) as BodyInit });
      return res.ok;
    } catch (e) {
      if (this.config.debug) console.warn("[s10] raw send failed", e);
      return false;
    }
  }

  /** Read stored attribution and experiments, and record this page load's touch. */
  private loadGrowthState(): void {
    this.touches = readJson<Attribution>("localStorage", ATTRIBUTION_KEY) ?? {};
    if (this.config.consent?.marketing === false && (this.touches.first || this.touches.last)) {
      writeJson("localStorage", ATTRIBUTION_KEY, this.consented(this.touches));
    }
    const cutoff = Date.now() - EXPERIMENT_TTL_MS;
    const stored = readJson<Record<string, { v: string; at: number }>>("localStorage", EXPERIMENTS_KEY) ?? {};
    this.assignments = Object.fromEntries(
      Object.entries(stored).filter(([, a]) => typeof a?.v === "string" && a.at > cutoff),
    );
    this.forced = readJson<Record<string, string>>("sessionStorage", FORCED_KEY) ?? {};
    this.exposed = new Set(readJson<string[]>("sessionStorage", EXPOSED_KEY) ?? []);

    if (typeof window === "undefined" || !window.location) return;
    const search = window.location.search ?? "";
    const pins = parseForcedVariants(new URLSearchParams(search).get(FORCE_PARAM));
    if (Object.keys(pins).length > 0) {
      this.forced = { ...this.forced, ...pins };
      writeJson("sessionStorage", FORCED_KEY, this.forced);
    }
    const touch = parseTouch({
      search,
      referrer: typeof document !== "undefined" ? document.referrer : "",
      host: window.location.hostname,
      pathname: window.location.pathname,
    });
    if (touch) {
      this.touches = recordTouch(this.touches, touch);
      writeJson("localStorage", ATTRIBUTION_KEY, this.consented(this.touches));
    }
  }

  private activeExperiments(): Record<string, string> {
    return Object.fromEntries(Object.entries(this.assignments).map(([k, a]) => [k, a.v]));
  }

  /** The stored last touch as utm_* context, while inside the attribution window. */
  private touchUtm(): Record<string, string> {
    const last = this.touches.last;
    if (!last || Date.now() - last.at > this.config.attributionWindowDays * 86_400_000) return {};
    const out: Record<string, string> = {};
    for (const [k, v] of [
      ["utm_source", last.source],
      ["utm_medium", last.medium],
      ["utm_campaign", last.campaign],
      ["utm_content", last.content],
      ["utm_term", last.term],
    ]) {
      if (v) out[k] = v;
    }
    return out;
  }

  private effectiveDistinctId(): string | undefined {
    return this.distinctId ?? (this.config.anonymousDistinctId ? this.anonId : undefined);
  }

  private resource(): SignalEnvelope["resource"] {
    const { environment, release, serviceName } = this.config;
    if (!environment && !release && !serviceName) return undefined;
    return {
      ...(serviceName ? { service_name: serviceName } : {}),
      ...(release ? { service_version: release } : {}),
      ...(environment ? { environment } : {}),
      sdk_name: "@jdetle/s10-web",
      sdk_language: "javascript",
    };
  }

  private observeEngagement(): void {
    if (document.visibilityState !== "hidden") this.visibleSince = Date.now();
    if (typeof window === "undefined" || typeof window.addEventListener !== "function") return;
    window.addEventListener(
      "scroll",
      () => {
        const doc = document.documentElement;
        const height = doc?.scrollHeight ?? 0;
        if (height <= 0) return;
        const seen = ((window.scrollY ?? 0) + (window.innerHeight ?? 0)) / height;
        this.maxScroll = Math.max(this.maxScroll, Math.min(1, seen));
      },
      { passive: true },
    );
  }

  /** Emit `page.engaged` for the page being left, then start counting afresh. */
  private reportEngagement(context?: SignalEnvelope["context"]): void {
    if (!this.config.autoEngagement) return;
    if (this.visibleSince !== undefined) {
      this.engagedMs += Date.now() - this.visibleSince;
      this.visibleSince = undefined;
    }
    const engaged = this.engagedMs;
    const scroll = this.maxScroll;
    this.engagedMs = 0;
    this.maxScroll = 0;
    if (engaged < 1000) return;
    this.enqueue("event", {
      name: "page.engaged",
      category: "product" as SignalCategory,
      measurements: { engaged_ms: Math.round(engaged), scroll_pct: Math.round(scroll * 100) },
      ...(context ? { context } : {}),
    });
  }

  identify(userId: string, traits?: Record<string, unknown>): void {
    this.distinctId = userId;
    this.enqueue("identify", {
      identity: {
        distinct_id: userId,
        anonymous_id: this.anonId,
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
              url: typeof window !== "undefined" ? this.consentedUrl(window.location.href) : "",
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
        release: this.config.release,
        dom_snapshot: domSnapshot,
      },
      attributes: ctx
        ? Object.fromEntries(
            Object.entries(ctx).map(([k, v]) => [k, v as string | number | boolean | null])
          )
        : undefined,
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

      const res = await fetch(url, {
        // A stalled connection must eventually release the shared flush.
        signal: globalThis.AbortSignal?.timeout?.(15_000),
        method: "POST",
        referrerPolicy: "no-referrer",
        headers,
        body: body as BodyInit,
        keepalive: true,
      });
      // A 4xx means the batch itself was refused; sending it again cannot help.
      if (res && (res.status === 408 || res.status === 429 || res.status >= 500)) {
        this.requeue(envelopes);
      } else {
        this.failures = 0;
        this.backoffUntil = 0;
      }
    } catch (e) {
      if (this.config.debug) {
        console.warn("[s10] send failed", e);
      }
      this.requeue(envelopes);
    }
  }

  /**
   * Put a failed batch back at the front of the queue for the next flush.
   * Safe to repeat: ingest ignores a `signal_id` it has already stored.
   */
  private requeue(envelopes: SignalEnvelope[]): void {
    if (this.destroyed) return;
    const retry = envelopes.filter((e) => {
      const n = (this.attempts.get(e) ?? 0) + 1;
      this.attempts.set(e, n);
      return n <= this.config.maxRetries;
    });
    this.failures++;
    this.backoffUntil = Date.now() + Math.min(30_000, 1000 * 2 ** (this.failures - 1));
    if (retry.length === 0) return;
    this.queue = retry.concat(this.queue);
    const cap = Math.max(MAX_QUEUE, this.config.batchSize);
    if (this.queue.length > cap) this.queue.length = cap;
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
    this.pendingCount = 0;
    const batch = this.queue.splice(0, this.queue.length);
    const ndjson = batch.map((e) => JSON.stringify(e)).join("\n") + "\n";
    const url = `${this.config.ingestUrl}/v2/envelopes`;
    try {
      // Dispatch synchronously; swallow the async rejection so an unload-time
      // network failure never surfaces as an unhandled rejection.
      void fetch(url, {
        method: "POST",
        referrerPolicy: "no-referrer",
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

  private observeMarkedClicks(): void {
    document.addEventListener(
      "click",
      (e) => {
        const el = e.target as Element | null;
        if (!el?.tagName || typeof el.closest !== "function") return;
        const marked = el.closest("[data-s10-event]");
        const name = marked?.getAttribute("data-s10-event");
        if (!marked || !name) return;
        const label = marked.getAttribute("data-s10-label") ?? "";
        if (name in VITALS) this.vital(name as VitalName, { label });
        else this.event(name, { label });
      },
      { capture: true, passive: true },
    );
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

  /** Forms someone typed into and has not submitted: form → where they got to. */
  private openForms = new Map<Element, { form: string; last_field: string; fields: Set<string> }>();

  /**
   * Usage patterns without content. Goes straight to the queue rather than
   * through `event()`, so these are never mirrored to ad platforms.
   */
  private observePatterns(): void {
    const INTERACTIVE = "a, button, [role=button], [role=tab], [role=menuitem], [role=link], input, select, textarea, summary, label";
    const record = (name: string, attributes: Record<string, string | number>) =>
      this.enqueue("event", { name, category: "product" as SignalCategory, attributes });

    let recent: { t: number; x: number; y: number }[] = [];
    let lastRage = 0;
    document.addEventListener(
      "click",
      (e) => {
        const target = e.target as Element | null;
        if (!target?.tagName) return;
        const now = Date.now();
        const x = (e as MouseEvent).clientX ?? 0;
        const y = (e as MouseEvent).clientY ?? 0;
        recent = recent.filter((c) => now - c.t < 1000 && Math.abs(c.x - x) < 30 && Math.abs(c.y - y) < 30);
        recent.push({ t: now, x, y });
        const control = typeof target.closest === "function" ? target.closest(INTERACTIVE) : null;
        if (recent.length >= 3 && now - lastRage > 2000) {
          lastRage = now;
          recent = [];
          record("ui.rage_click", { selector: patternSelector(control ?? target), tag: (control ?? target).tagName.toLowerCase() });
        }
        if (control) record("ui.click", { selector: patternSelector(control), tag: control.tagName.toLowerCase() });
      },
      { capture: true, passive: true },
    );

    document.addEventListener(
      "focusin",
      (e) => {
        const field = e.target as Element | null;
        const form = typeof field?.closest === "function" ? field.closest("form") : null;
        if (!field || !form || !["INPUT", "SELECT", "TEXTAREA"].includes(field.tagName)) return;
        const name = fieldName(field);
        const open = this.openForms.get(form) ?? { form: formName(form), last_field: name, fields: new Set<string>() };
        open.last_field = name;
        open.fields.add(name);
        this.openForms.set(form, open);
      },
      { capture: true, passive: true },
    );

    document.addEventListener(
      "submit",
      (e) => {
        const form = e.target as Element | null;
        if (!form?.tagName) return;
        const open = this.openForms.get(form);
        this.openForms.delete(form);
        record("form.submitted", { form: formName(form), fields_touched: open?.fields.size ?? 0 });
      },
      { capture: true, passive: true },
    );

    if (typeof window !== "undefined" && typeof window.addEventListener === "function") {
      window.addEventListener("pagehide", () => {
        this.reportAbandonedForms();
        this.flushSync();
      });
    }
  }

  /** Emit `form.abandoned` for every form typed into and left unsubmitted. */
  private reportAbandonedForms(): void {
    for (const open of this.openForms.values()) {
      this.enqueue("event", {
        name: "form.abandoned",
        category: "product" as SignalCategory,
        attributes: { form: open.form, last_field: open.last_field, fields_touched: open.fields.size },
      });
    }
    this.openForms.clear();
  }

  private observeNavigation(): void {
    if (typeof window === "undefined") return;
    if (typeof MutationObserver === "undefined") return;
    let lastPathname = window.location.pathname;
    const observer = new MutationObserver(() => {
      if (window.location.pathname !== lastPathname) {
        this.reportAbandonedForms();
        // Credit the engagement to the page being left, not the one arrived at.
        this.reportEngagement({ ...this.buildContext(), pathname: lastPathname, current_url: undefined });
        if (this.config.autoEngagement) this.visibleSince = Date.now();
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
          current_url: this.consentedUrl(pageUrl),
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

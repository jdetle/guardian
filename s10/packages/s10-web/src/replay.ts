/**
 * Session replay for @s10/web, recorded with rrweb.
 *
 * Privacy is the default, not an option to remember:
 *  - every text node is replaced character for character with `*`
 *  - every input, textarea and select value is masked
 *  - images, video, audio, canvas, iframes and embeds are replaced by blank
 *    boxes of the same size
 *  - text-bearing attributes (`title`, `alt`, `aria-label`, `placeholder`, ...)
 *    are masked, and link targets lose their query string and fragment
 *  - pages matched by `excludePaths` are never recorded
 *
 * Masking happens in the browser, before anything is queued. Ingest does not
 * scrub replay chunks, so nothing here may rely on the server to clean up.
 *
 * To show something as written, mark it: `<h1 data-s10-unmask>Pricing</h1>`.
 * To hide an element entirely, mark it `data-s10-block`.
 *
 * `excludePaths` goes by the address. A router can change the address before it
 * replaces the screen, so recording does not restart by itself: call `resume()`
 * after the next screen has rendered. It can also render a screen before it
 * changes the address, so mark sensitive content `data-s10-block` too.
 *
 * rrweb is loaded with a dynamic import, so it is only downloaded for sessions
 * that are actually recorded.
 */

import type { AttrValue } from "@jdetle/s10-schema";

/** The part of the s10 client replay needs. `createS10()` returns one. */
export interface ReplayTransport {
  sendRaw(
    name: string,
    body: unknown,
    attributes?: Record<string, AttrValue>,
    measurements?: Record<string, number>,
    opts?: { unloading?: boolean },
  ): Promise<boolean>;
  event(name: string, attrs?: Record<string, unknown>, opts?: { withoutPageAddress?: boolean }): void;
}

export interface ReplayOptions {
  /** Share of sessions to record, 0 to 1. Decided once per session. Default: 1. */
  sampleRate?: number;
  /**
   * Mask all text. Default: true. With `false`, only elements marked
   * `data-s10-mask` (and all inputs) are masked. Leave this on unless every
   * page recorded is free of personal data.
   */
  maskAllText?: boolean;
  /** Replace images, video and other media with blank boxes. Default: true. */
  blockMedia?: boolean;
  /** Extra CSS selector for elements to leave out entirely. */
  blockSelector?: string;
  /**
   * Paths never recorded: a string matches as a prefix, a RegExp is tested
   * against the pathname. Recording pauses on a match and stays paused until
   * `handle.resume()` or the next page load.
   */
  excludePaths?: (string | RegExp)[];
  /**
   * Rewrite a URL before it is stored. Runs after the query string and
   * fragment are removed. Use it to redact tokens in paths, e.g.
   * `(u) => u.replace(/\/invite\/[^/]+/, "/invite/[token]")`.
   */
  scrubUrl?: (url: string) => string;
  /** Stop recording a session after this long. Default: 30 minutes. */
  maxDurationMs?: number;
  /** Stop recording a session after this much event JSON. Default: 20 MB. */
  maxBytes?: number;
  /** Send buffered events at least this often. Default: 5000 ms. */
  flushIntervalMs?: number;
}

export interface ReplayHandle {
  /** The id the chunks of this recording share (`attributes.replay_id`). */
  replayId: string | null;
  /** False when this session was not sampled or recording could not start. */
  recording: boolean;
  /**
   * Record again after an excluded path, from a fresh snapshot. The address
   * alone does not show that the excluded screen is gone, so call this once
   * your router has rendered the next one. False if there is nothing to
   * resume or the address is still excluded.
   */
  resume(): boolean;
  stop(): void;
}

export const REPLAY_CHUNK = "replay.chunk";
const SAMPLE_KEY = "s10_replay";
const CHUNK_BYTES = 512 * 1024;
/** Ingest refuses bodies over 8 MB; one snapshot larger than this cannot be stored. */
const MAX_EVENT_BYTES = 6 * 1024 * 1024;

const MEDIA_SELECTOR = "img, picture, video, audio, canvas, iframe, object, embed";
const BLOCK_SELECTOR = "[data-s10-block]";
const UNMASK_ATTR = "data-s10-unmask";

/** Attributes whose value is prose a person wrote or that names a person. */
const TEXT_ATTRS = new Set([
  "title", "alt", "aria-label", "aria-description", "aria-valuetext", "aria-placeholder",
  "placeholder", "label", "value", "content",
  "aria-roledescription", "aria-braillelabel", "aria-brailleroledescription",
  "download", "summary", "abbr", "standby",
]);
/** Elements whose URL is where a person can go, as opposed to an asset the page loads. */
const NAV_TAGS = new Set(["a", "area", "form", "iframe", "base"]);
const URL_ATTRS = new Set(["href", "action", "formaction", "src", "xlink:href", "cite"]);

/** Replace every visible character, keeping length and whitespace so layout survives. */
export function maskText(text: string): string {
  return text.replace(/[^\s]/g, "*");
}

/** Drop the query string and fragment; they are where tokens and emails travel. */
export function stripUrl(url: string): string {
  const cut = url.search(/[?#]/);
  return cut === -1 ? url : url.slice(0, cut);
}

// rrweb's numeric enums, fixed by its recording format.
const FULL_SNAPSHOT = 2;
const INCREMENTAL = 3;
const META = 4;
const MUTATION = 0;
const INPUT = 5;
/** StyleSheetRule, StyleDeclaration and AdoptedStyleSheet: CSS set from script. */
const CSS_SOURCES = new Set([8, 13, 15]);
const ELEMENT = 2;

const CSS_DATA_URL = /url\(\s*(?:"data:[^"]*"|'data:[^']*'|data:[^)]*)\s*\)/gi;
const CSS_URL_QUERY = /(url\(\s*["']?(?!data:)[^)"'?#]*)\?[^)"']*/gi;
/** Schemes whose "address" is the content itself. */
const PAYLOAD_URL = /^\s*(data|blob|javascript):/i;
/** `<link>` kinds the player needs, cache-buster and all. */
const ASSET_LINK = /stylesheet|preload|icon/i;

interface SerializedNode {
  type: number;
  id: number;
  tagName?: string;
  attributes?: Record<string, unknown>;
  childNodes?: SerializedNode[];
}

interface ReplayEvent {
  type: number;
  timestamp: number;
  data: any;
}

/**
 * Cleans what rrweb's own masking does not reach: attribute text and link
 * targets. Stateful, because a later mutation only names its parent by id and
 * needs to know whether that parent sits inside an unmasked subtree.
 */
export class ReplaySanitizer {
  private unmasked = new Set<number>();

  constructor(
    private opts: { maskAllText: boolean; scrubUrl?: (url: string) => string; blockMedia?: boolean },
  ) {}

  url(raw: unknown): unknown {
    if (typeof raw !== "string") return raw;
    const payload = PAYLOAD_URL.exec(raw);
    if (payload) return `${payload[1].toLowerCase()}:`;
    const stripped = stripUrl(raw);
    try {
      return this.opts.scrubUrl ? String(this.opts.scrubUrl(stripped)) : stripped;
    } catch {
      // A throwing scrubber must not let the unscrubbed URL through.
      return "";
    }
  }

  /** Drop images inlined in CSS, which media blocking does not reach. */
  private css(value: unknown): unknown {
    if (typeof value === "string") {
      const unsigned = value.replace(CSS_URL_QUERY, "$1");
      return this.opts.blockMedia === false ? unsigned : unsigned.replace(CSS_DATA_URL, "url()");
    }
    if (Array.isArray(value)) return value.map((v) => this.css(v));
    // rrweb sends a changed style as { property: value | [value, priority] }.
    if (value && typeof value === "object") {
      return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, this.css(v)]));
    }
    return value;
  }

  private attributes(tag: string | undefined, attrs: Record<string, unknown>, unmasked: boolean): void {
    const nav = NAV_TAGS.has(tag ?? "");
    for (const key of Object.keys(attrs)) {
      if (key === "style" || key === "_cssText") attrs[key] = this.css(attrs[key]);
      const v = attrs[key];
      if (typeof v !== "string") continue;
      const page = tag === "link" && key === "href" && !ASSET_LINK.test(String(attrs.rel ?? ""));
      if ((nav && URL_ATTRS.has(key)) || page || key === "formaction" || key === "cite") attrs[key] = this.url(v);
      else if (key === "ping") attrs[key] = "";
      // rrweb keeps some input values (radio, checkbox, hidden, file). Only a
      // button's is interface copy.
      else if (key === "value" && tag === "input" && !/^(submit|button|reset)$/i.test(String(attrs.type ?? ""))) {
        attrs[key] = maskText(v);
      }
      else if (this.opts.maskAllText && !unmasked && TEXT_ATTRS.has(key)) {
        // `content` is only prose on <meta>; `value` on inputs is already masked by rrweb.
        if (key === "content" && tag !== "meta") continue;
        attrs[key] = maskText(v);
      }
    }
  }

  private node(n: SerializedNode & { textContent?: unknown; isStyle?: boolean } | undefined, parentUnmasked: boolean): void {
    if (!n || typeof n !== "object") return;
    if (n.isStyle) n.textContent = this.css(n.textContent);
    let unmasked = parentUnmasked;
    if (n.type === ELEMENT && n.attributes) {
      if (UNMASK_ATTR in n.attributes) unmasked = true;
      this.attributes(n.tagName, n.attributes, unmasked);
    }
    // A node can move out of an unmasked subtree and keep its id.
    if (typeof n.id === "number") {
      if (unmasked) this.unmasked.add(n.id);
      else this.unmasked.delete(n.id);
    }
    if (Array.isArray(n.childNodes)) for (const c of n.childNodes) this.node(c, unmasked);
  }

  /** Clean one event in place and return it. */
  event<T extends ReplayEvent>(e: T): T {
    const d = e.data;
    if (!d || typeof d !== "object") return e;
    if (e.type === META) {
      d.href = this.url(d.href);
    } else if (e.type === FULL_SNAPSHOT) {
      this.unmasked.clear();
      this.node(d.node, false);
    } else if (e.type === INCREMENTAL && d.source === MUTATION) {
      // A revoked marker must re-mask descendants. Which ids those are is not
      // known here, so forget them all: masking too much is the safe error.
      if ((d.attributes ?? []).some((c: any) => c?.attributes && c.attributes[UNMASK_ATTR] === null)) {
        this.unmasked.clear();
      }
      for (const add of d.adds ?? []) this.node(add?.node, this.unmasked.has(add?.parentId));
      for (const change of d.attributes ?? []) {
        if (change?.attributes) {
          // A mutation does not say which tag it is on, so treat every URL
          // attribute as navigational: losing an asset's cache-buster is
          // better than keeping a token.
          const unmasked = this.unmasked.has(change.id);
          for (const key of Object.keys(change.attributes)) {
            if (key === "style" || key === "_cssText") change.attributes[key] = this.css(change.attributes[key]);
            const v = change.attributes[key];
            if (typeof v !== "string") continue;
            if (key === "ping") change.attributes[key] = "";
            else if ((URL_ATTRS.has(key) && key !== "src") || PAYLOAD_URL.test(v)) change.attributes[key] = this.url(v);
            // The tag is unknown, so this may be a radio's or checkbox's answer.
            else if (key === "value") change.attributes[key] = maskText(v);
            else if (this.opts.maskAllText && !unmasked && TEXT_ATTRS.has(key)) {
              change.attributes[key] = maskText(v);
            }
          }
        }
      }
    } else if (e.type === INCREMENTAL && CSS_SOURCES.has(d.source)) {
      e.data = this.css(d);
    } else if (e.type === INCREMENTAL && d.source === INPUT) {
      // Radio and checkbox values skip rrweb's maskInputFn.
      if (typeof d.text === "string") d.text = maskText(d.text);
    }
    return e;
  }
}

function pathExcluded(pathname: string, rules: (string | RegExp)[]): boolean {
  return rules.some((r) => (typeof r === "string" ? pathname.startsWith(r) : r.test(pathname)));
}

/** Call `changed` whenever the address changes. Returns how to stop. */
function watchNavigation(changed: () => void): () => void {
  const history = window.history;
  const restore: (() => void)[] = [];
  for (const name of ["pushState", "replaceState"] as const) {
    const original = history?.[name];
    if (!original) continue;
    const wrapped = function (this: History, ...args: Parameters<History["pushState"]>) {
      original.apply(this, args);
      changed();
    };
    history[name] = wrapped;
    restore.push(() => {
      // Something else may have wrapped it since; leave that in place.
      if (history[name] === wrapped) history[name] = original;
    });
  }
  window.addEventListener?.("popstate", changed);
  window.addEventListener?.("hashchange", changed);
  restore.push(() => {
    window.removeEventListener?.("popstate", changed);
    window.removeEventListener?.("hashchange", changed);
  });
  return () => restore.forEach((undo) => undo());
}

/** One answer per session, so a session is recorded whole or not at all. */
function sampled(rate: number): { on: boolean; id: string } {
  const fresh = () => ({
    on: Math.random() < rate,
    id: `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 10)}`,
  });
  try {
    const raw = sessionStorage.getItem(SAMPLE_KEY);
    if (raw) return JSON.parse(raw) as { on: boolean; id: string };
    const decided = fresh();
    sessionStorage.setItem(SAMPLE_KEY, JSON.stringify(decided));
    return decided;
  } catch {
    return fresh();
  }
}

/**
 * Start recording this session. Call it after the visitor has agreed to
 * whatever your privacy policy requires; the SDK does not ask for consent.
 *
 * Resolves once recording has started (or it is known that it will not).
 * Never throws: a replay failure must not affect the page.
 */
export async function startReplay(client: ReplayTransport, options: ReplayOptions = {}): Promise<ReplayHandle> {
  const off: ReplayHandle = { replayId: null, recording: false, resume: () => false, stop() {} };
  if (typeof window === "undefined" || typeof document === "undefined") return off;

  const rate = Math.min(1, Math.max(0, options.sampleRate ?? 1));
  const decision = sampled(rate);
  if (!decision.on) return off;

  const maskAllText = options.maskAllText !== false;
  const exclude = options.excludePaths ?? [];
  const maxDuration = options.maxDurationMs ?? 30 * 60_000;
  const maxBytes = options.maxBytes ?? 20 * 1024 * 1024;
  const sanitizer = new ReplaySanitizer({ maskAllText, scrubUrl: options.scrubUrl, blockMedia: options.blockMedia });
  const replayId = decision.id;
  const startedAt = Date.now();

  // Latched the moment the address is excluded: a router can leave again before
  // rrweb reports what it rendered there.
  let paused = false;
  const check = () => {
    if (pathExcluded(window.location.pathname, exclude)) paused = true;
  };
  const unwatch = watchNavigation(check);
  check();

  let rrweb: typeof import("rrweb");
  try {
    rrweb = await import("rrweb");
  } catch {
    unwatch();
    return off;
  }

  let buffer: ReplayEvent[] = [];
  let bufferBytes = 0;
  let totalBytes = 0;
  let seq = 0;
  let stopped = false;
  let stopRecording: (() => void) | undefined;
  let generation = 0;
  let timer: ReturnType<typeof setInterval> | undefined;

  const flush = (unloading = false) => {
    if (buffer.length === 0) return;
    const events = buffer;
    const bytes = bufferBytes;
    buffer = [];
    bufferBytes = 0;
    void client.sendRaw(
      REPLAY_CHUNK,
      { events },
      {
        replay_id: replayId,
        seq: seq++,
        first_ts: events[0].timestamp,
        last_ts: events[events.length - 1].timestamp,
        has_snapshot: events.some((e) => e.type === FULL_SNAPSHOT),
      },
      { events: events.length, bytes },
      { unloading },
    );
  };

  const stop = (reason?: string) => {
    if (stopped) return;
    stopped = true;
    handle.recording = false;
    unwatch();
    teardown();
    if (timer !== undefined) clearInterval(timer);
    flush();
    if (reason) client.event("replay.stopped", { replay_id: replayId, reason }, { withoutPageAddress: true });
  };

  const teardown = () => {
    // Whatever the old recorder still has batched is dropped with it.
    generation++;
    try {
      stopRecording?.();
    } catch {
      // rrweb teardown failing leaves nothing for us to clean up.
    }
    stopRecording = undefined;
  };

  const resume = (): boolean => {
    if (stopped || !paused || pathExcluded(window.location.pathname, exclude)) return false;
    teardown();
    paused = false;
    return record() && !paused;
  };

  const handle: ReplayHandle = { replayId, recording: true, resume, stop: () => stop() };

  const emit = (raw: unknown) => {
    if (stopped) return;
    const event = raw as ReplayEvent;
    try {
      if (pathExcluded(window.location.pathname, exclude)) {
        // Nothing seen while the address is an excluded path is kept.
        paused = true;
        return;
      }
      // Left the excluded address, but its screen may still be up: resume() decides.
      if (paused) return;
      sanitizer.event(event);
      const size = JSON.stringify(event).length;
      if (size > MAX_EVENT_BYTES) return stop("event_too_large");
      totalBytes += size;
      if (totalBytes > maxBytes) return stop("max_bytes");
      if (Date.now() - startedAt > maxDuration) return stop("max_duration");
      buffer.push(event);
      bufferBytes += size;
      if (bufferBytes >= CHUNK_BYTES) flush();
    } catch {
      stop("error");
    }
  };

  /** Start a recorder, which opens with a full snapshot. False if none is running. */
  function record(): boolean {
    const mine = ++generation;
    try {
      stopRecording = rrweb.record({
        emit: (event) => {
          if (mine === generation) emit(event);
        },
        maskAllInputs: true,
        maskTextSelector: maskAllText ? "*" : "[data-s10-mask], [data-s10-mask] *",
        maskTextFn: (text, element) =>
          maskAllText && element?.closest?.(`[${UNMASK_ATTR}]`) ? text : maskText(text),
        maskInputFn: (text) => maskText(text),
        blockSelector: [BLOCK_SELECTOR, options.blockMedia === false ? "" : MEDIA_SELECTOR, options.blockSelector ?? ""]
          .filter(Boolean)
          .join(", "),
        slimDOMOptions: "all",
        recordCanvas: false,
        recordCrossOriginIframes: false,
        collectFonts: false,
        inlineImages: false,
        sampling: { mousemove: 100, scroll: 150, input: "last", media: 800 },
      });
    } catch {
      return false;
    }
    // The first snapshot can hit a limit inside record(), before there is a
    // teardown function for stop() to call.
    if (stopped) teardown();
    return !stopped && !!stopRecording;
  }

  if (!record()) {
    unwatch();
    return off;
  }

  timer = setInterval(() => flush(), options.flushIntervalMs ?? 5000);
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden") flush(true);
  });
  if (typeof window.addEventListener === "function") window.addEventListener("pagehide", () => flush(true));

  client.event("replay.started", { replay_id: replayId }, { withoutPageAddress: true });
  return handle;
}

/**
 * Mirror SDK: call vendor analytics alongside s10 from a single call site.
 * Requires vendor SDKs to be present in the global scope or passed as instances.
 *
 * Parity contract (R.Q.parity-100): every mirrored call carries the same
 * idempotency key as the s10 envelope so that ReplacingMergeTree on
 * (source, source_event_id) collapses duplicates. Specifically:
 *   - PostHog gets `$insert_id`
 *   - GA4 gets `event_id`
 *   - Meta has no native dedup field, so we pass `event_id` for the
 *     server-side CAPI sibling to consume.
 */

export interface PostHogMirror {
  capture: (event: string, props?: Record<string, unknown>) => void;
  identify: (id: string, props?: Record<string, unknown>) => void;
}

export interface GA4Mirror {
  measurementId: string;
  // gtag function expected in global scope
}

export interface MetaMirror {
  pixelId: string;
  // fbq function expected in global scope
}

export interface MirrorConfig {
  posthog?: PostHogMirror;
  ga4?: GA4Mirror;
  meta?: MetaMirror;
}

export interface ConsentState {
  analytics?: boolean;
  marketing?: boolean;
  performance?: boolean;
}

export interface MirrorParityKey {
  /** s10 signal_id — used by every vendor as their idempotency key. */
  signalId: string;
}

/**
 * Mirror an event to configured vendor SDKs.
 * Respects consent state — skips vendor calls if consent not granted.
 * Mirror failures are swallowed and never propagate to the caller.
 */
export function mirrorEvent(
  name: string,
  attrs: Record<string, unknown>,
  mirrors: MirrorConfig,
  consent: ConsentState,
  parity?: MirrorParityKey,
): void {
  const insertId = parity?.signalId;

  if (consent.analytics !== false && mirrors.posthog) {
    try {
      // PostHog dedups on $insert_id when present.
      const props = insertId ? { ...attrs, $insert_id: insertId } : attrs;
      mirrors.posthog.capture(name, props);
    } catch {
      // Never let mirror failures affect s10
    }
  }

  if (consent.analytics !== false && mirrors.ga4) {
    try {
      const g = (globalThis as Record<string, unknown>)["gtag"];
      if (typeof g === "function") {
        const params: Record<string, unknown> = {
          ...attrs,
          send_to: mirrors.ga4.measurementId,
        };
        if (insertId) {
          // GA4 honors `event_id` for de-duplication when measurement
          // protocol + gtag fire the same event.
          params.event_id = insertId;
        }
        (g as (...args: unknown[]) => void)("event", name, params);
      }
    } catch {
      // swallow
    }
  }

  if (consent.marketing !== false && mirrors.meta) {
    try {
      const f = (globalThis as Record<string, unknown>)["fbq"];
      if (typeof f === "function") {
        // Meta Pixel + CAPI dedup on `eventID`.
        const meta = insertId ? { eventID: insertId } : undefined;
        if (meta) {
          (f as (...args: unknown[]) => void)("trackCustom", name, attrs, meta);
        } else {
          (f as (...args: unknown[]) => void)("trackCustom", name, attrs);
        }
      }
    } catch {
      // swallow
    }
  }
}

export function mirrorIdentify(
  userId: string,
  traits: Record<string, unknown>,
  mirrors: MirrorConfig,
  consent: ConsentState,
): void {
  if (consent.analytics !== false && mirrors.posthog) {
    try {
      mirrors.posthog.identify(userId, traits);
    } catch {
      // swallow
    }
  }
}

/**
 * Mirror a business vital to the ad platforms under the standard event name
 * each one optimizes campaigns on (Meta `Purchase`, GA4 `purchase`, ...).
 * A custom-named event cannot be picked as a campaign's conversion goal the
 * same way, so vitals must not go through `mirrorEvent`.
 *
 * Only value, currency, label and plan are shared. Attribution and click ids
 * stay in s10.
 */
export function mirrorVital(
  name: string,
  def: { meta?: string; ga4?: string },
  payload: { value?: number; currency?: string; label?: string; plan?: string },
  mirrors: MirrorConfig,
  consent: ConsentState,
  parity?: MirrorParityKey,
): void {
  const insertId = parity?.signalId;
  const money: Record<string, unknown> = {};
  if (typeof payload.value === "number" && Number.isFinite(payload.value)) {
    money.value = payload.value;
    if (payload.currency) money.currency = payload.currency;
  }
  const props: Record<string, unknown> = { ...money };
  if (payload.label) props.label = payload.label;
  if (payload.plan) props.plan = payload.plan;

  if (consent.analytics !== false && mirrors.posthog) {
    try {
      mirrors.posthog.capture(name, insertId ? { ...props, $insert_id: insertId } : props);
    } catch {
      // swallow
    }
  }

  if (consent.analytics !== false && mirrors.ga4) {
    try {
      const g = (globalThis as Record<string, unknown>)["gtag"];
      if (typeof g === "function") {
        (g as (...args: unknown[]) => void)("event", def.ga4 ?? name.replace(/\./g, "_"), {
          ...props,
          send_to: mirrors.ga4.measurementId,
          ...(insertId ? { event_id: insertId, transaction_id: insertId } : {}),
        });
      }
    } catch {
      // swallow
    }
  }

  if (consent.marketing !== false && mirrors.meta) {
    try {
      const f = (globalThis as Record<string, unknown>)["fbq"] as ((...args: unknown[]) => void) | undefined;
      if (typeof f === "function") {
        const dedup = insertId ? [{ eventID: insertId }] : [];
        if (def.meta) f("track", def.meta, money, ...dedup);
        else f("trackCustom", name, props, ...dedup);
      }
    } catch {
      // swallow
    }
  }
}

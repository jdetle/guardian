/**
 * Mirror SDK — parity + consent tests.
 *
 * Falsifies:
 *   1. mirrorEvent passes signal_id as $insert_id to PostHog (parity-100)
 *   2. mirrorEvent passes signal_id as event_id to GA4 (gtag) (parity-100)
 *   3. mirrorEvent passes signal_id as eventID to Meta fbq (parity-100)
 *   4. consent.analytics === false skips PostHog and GA4
 *   5. consent.marketing === false skips Meta
 *   6. mirror failures never throw to caller (try/catch sink)
 *   7. without parity arg, vendor calls fire without idempotency keys (back-compat)
 */

import { describe, expect, it } from "bun:test";
import { mirrorEvent, type MirrorConfig } from "../mirror.js";

// Helper to capture vendor calls
function makeMirrors() {
  const phCalls: Array<{ name: string; props?: Record<string, unknown> }> = [];
  const gtagCalls: unknown[][] = [];
  const fbqCalls: unknown[][] = [];

  const config: MirrorConfig = {
    posthog: {
      capture: (name: string, props?: Record<string, unknown>) => {
        phCalls.push({ name, props });
      },
      identify: () => {},
    },
    ga4: { measurementId: "G-TEST123" },
    meta: { pixelId: "PX-TEST" },
  };

  // Stub gtag and fbq globally for this test
  (globalThis as Record<string, unknown>)["gtag"] = (...args: unknown[]) => {
    gtagCalls.push(args);
  };
  (globalThis as Record<string, unknown>)["fbq"] = (...args: unknown[]) => {
    fbqCalls.push(args);
  };

  return { config, phCalls, gtagCalls, fbqCalls };
}

describe("mirrorEvent — parity", () => {
  it("passes signal_id as $insert_id to PostHog", () => {
    const { config, phCalls } = makeMirrors();
    mirrorEvent("checkout", { amount: 100 }, config, {}, { signalId: "01HXY" });
    expect(phCalls.length).toBe(1);
    expect(phCalls[0]?.props?.["$insert_id"]).toBe("01HXY");
    expect(phCalls[0]?.props?.["amount"]).toBe(100);
  });

  it("passes signal_id as event_id to GA4 gtag", () => {
    const { config, gtagCalls } = makeMirrors();
    mirrorEvent("checkout", { amount: 100 }, config, {}, { signalId: "01HXY" });
    const call = gtagCalls.find(c => c[0] === "event" && c[1] === "checkout");
    expect(call).toBeDefined();
    const params = call?.[2] as Record<string, unknown>;
    expect(params.event_id).toBe("01HXY");
    expect(params.send_to).toBe("G-TEST123");
  });

  it("passes signal_id as eventID to Meta fbq trackCustom", () => {
    const { config, fbqCalls } = makeMirrors();
    mirrorEvent("checkout", { amount: 100 }, config, {}, { signalId: "01HXY" });
    const call = fbqCalls.find(c => c[0] === "trackCustom" && c[1] === "checkout");
    expect(call).toBeDefined();
    const meta = call?.[3] as Record<string, unknown> | undefined;
    expect(meta?.eventID).toBe("01HXY");
  });

  it("back-compat: omits dedup keys when no parity arg supplied", () => {
    const { config, phCalls, gtagCalls, fbqCalls } = makeMirrors();
    mirrorEvent("checkout", { amount: 100 }, config, {});
    expect(phCalls[0]?.props?.["$insert_id"]).toBeUndefined();
    const gtagParams = gtagCalls[0]?.[2] as Record<string, unknown>;
    expect(gtagParams.event_id).toBeUndefined();
    expect(fbqCalls[0]?.[3]).toBeUndefined();
  });
});

describe("mirrorEvent — consent gating", () => {
  it("skips PostHog and GA4 when consent.analytics === false", () => {
    const { config, phCalls, gtagCalls } = makeMirrors();
    mirrorEvent("e", {}, config, { analytics: false }, { signalId: "01HXY" });
    expect(phCalls.length).toBe(0);
    expect(gtagCalls.length).toBe(0);
  });

  it("skips Meta when consent.marketing === false", () => {
    const { config, fbqCalls } = makeMirrors();
    mirrorEvent("e", {}, config, { marketing: false }, { signalId: "01HXY" });
    expect(fbqCalls.length).toBe(0);
  });

  it("fires when consent flags are undefined (default permissive)", () => {
    const { config, phCalls, gtagCalls, fbqCalls } = makeMirrors();
    mirrorEvent("e", {}, config, {}, { signalId: "01HXY" });
    expect(phCalls.length).toBe(1);
    expect(gtagCalls.length).toBe(1);
    expect(fbqCalls.length).toBe(1);
  });
});

describe("mirrorEvent — failure isolation", () => {
  it("does not throw when PostHog capture throws", () => {
    const config: MirrorConfig = {
      posthog: {
        capture: () => {
          throw new Error("posthog blew up");
        },
        identify: () => {},
      },
    };
    expect(() => mirrorEvent("e", {}, config, {}, { signalId: "x" })).not.toThrow();
  });

  it("does not throw when gtag throws", () => {
    (globalThis as Record<string, unknown>)["gtag"] = () => {
      throw new Error("gtag blew up");
    };
    const config: MirrorConfig = { ga4: { measurementId: "G-X" } };
    expect(() => mirrorEvent("e", {}, config, {}, { signalId: "x" })).not.toThrow();
  });
});

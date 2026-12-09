import { describe, expect, test } from "bun:test";

import { estimateCostUsd } from "@/lib/llm-cost";

describe("estimateCostUsd", () => {
  test("uses per-model input/output rates", () => {
    // sonnet-4: $3/M in, $15/M out → 1M in + 1M out = 3 + 15 = 18.
    expect(estimateCostUsd("claude-sonnet-4-6", 1_000_000, 1_000_000)).toBe(18);
  });

  test("matches by model-id prefix so version suffixes still resolve", () => {
    expect(estimateCostUsd("claude-opus-4-8", 1_000_000, 0)).toBe(15);
  });

  test("unknown model falls back to a sane default rate", () => {
    // Fallback is sonnet-class (3/15); 1M out → 15.
    expect(estimateCostUsd("some-future-model", 0, 1_000_000)).toBe(15);
  });

  test("rounds to 6 decimal places without float noise", () => {
    const c = estimateCostUsd("claude-haiku-4-5", 1234, 567);
    expect(Number.isFinite(c)).toBe(true);
    expect(c).toBe(Math.round(c * 1_000_000) / 1_000_000);
  });
});

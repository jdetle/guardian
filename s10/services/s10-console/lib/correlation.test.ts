import { describe, expect, test } from "bun:test";

import {
  attributeFiltersForCorrelation,
  correlationHref,
  readCorrelation,
  traceFromEnvelope,
  withCorrelation,
} from "./correlation";

describe("correlation", () => {
  test("readCorrelation parses trace and did", () => {
    expect(readCorrelation({ trace: "abc", did: "user-1" })).toEqual({
      traceId: "abc",
      distinctId: "user-1",
    });
  });

  test("attributeFiltersForCorrelation maps API keys", () => {
    expect(
      attributeFiltersForCorrelation({ traceId: "t1", distinctId: "d1" }),
    ).toEqual({
      "trace_context.trace_id": "t1",
      "identity.distinct_id": "d1",
    });
  });

  test("withCorrelation sets and clears params", () => {
    const base = new URLSearchParams("role=operator&win=24h");
    const next = withCorrelation(base, { traceId: "tid" });
    expect(next.get("trace")).toBe("tid");
    expect(next.get("win")).toBe("24h");
    const cleared = withCorrelation(next, {}, { clear: true });
    expect(cleared.has("trace")).toBe(false);
  });

  test("correlationHref builds path with query", () => {
    const href = correlationHref("/signals", new URLSearchParams("win=1h"), {
      traceId: "x",
    });
    expect(href).toContain("/signals?");
    expect(href).toContain("trace=x");
    expect(href).toContain("win=1h");
  });

  test("traceFromEnvelope reads nested trace_context", () => {
    expect(traceFromEnvelope({ trace_context: { trace_id: "tr-99" } })).toBe("tr-99");
  });
});

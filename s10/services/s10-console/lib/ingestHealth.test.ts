import { describe, expect, test } from "bun:test";

import { rollupSourceIngest } from "./ingestHealth";

describe("rollupSourceIngest", () => {
  test("sums metric envelopes by source and status", () => {
    const rows = rollupSourceIngest([
      {
        tenant_id: "_internal",
        kind: "metric",
        ingested_at_ms: 1,
        envelope: {
          source: "posthog",
          attributes: { source: "posthog", status: "ok" },
          measurements: { value: 10 },
        },
      },
      {
        tenant_id: "_internal",
        kind: "metric",
        ingested_at_ms: 2,
        envelope: {
          attributes: { source: "posthog", status: "error" },
          measurements: { value: 2 },
        },
      },
    ] as never);
    expect(rows).toEqual(
      expect.arrayContaining([
        { source: "posthog", status: "ok", total: 10 },
        { source: "posthog", status: "error", total: 2 },
      ]),
    );
  });
});

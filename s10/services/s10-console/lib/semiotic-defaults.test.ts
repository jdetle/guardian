import { describe, expect, test } from "bun:test";

import { S10_CATEGORICAL, S10_CHART_COLORS } from "@/lib/semiotic-theme";
import {
  HBAR_MARGIN,
  XY_MARGIN,
  barDataToOrdinal,
  heatToCells,
  latencyRowsToSeries,
  pointsToXY,
  seriesPalette,
} from "@/lib/semiotic-defaults";

const SERIES = [
  { key: "ok", label: "succeeded", c: "var(--c-fern)" },
  { key: "fail", label: "failed", c: "var(--c-clay)" },
];

describe("pointsToXY", () => {
  test("flattens multi-series points into long-form rows", () => {
    const rows = pointsToXY(
      [
        { t: 1, ok: 10, fail: 2 },
        { t: 2, ok: 12, fail: 0 },
      ],
      SERIES
    );
    expect(rows).toHaveLength(4);
    expect(rows[0]).toEqual({ t: 1, v: 10, k: "succeeded" });
    expect(rows.filter((r) => r.k === "failed").map((r) => r.v)).toEqual([2, 0]);
  });

  test("skips hidden series and missing values (gaps stay gaps)", () => {
    const rows = pointsToXY(
      [
        { t: 1, ok: 10 },
        { t: 2, ok: 12, fail: 3 },
      ],
      SERIES,
      { fail: false }
    );
    expect(rows.every((r) => r.k === "succeeded")).toBe(true);

    const withGap = pointsToXY([{ t: 1, ok: 10 }, { t: 2, ok: 12, fail: 3 }], SERIES);
    expect(withGap.filter((r) => r.k === "failed")).toHaveLength(1);
  });
});

describe("seriesPalette", () => {
  test("resolves chip vars in series order and respects visibility", () => {
    expect(seriesPalette(SERIES)).toEqual([S10_CHART_COLORS.fern, S10_CHART_COLORS.clay]);
    expect(seriesPalette(SERIES, { ok: false })).toEqual([S10_CHART_COLORS.clay]);
  });

  test("falls back to the categorical cycle for unknown colors", () => {
    const palette = seriesPalette([{ key: "a", label: "a", c: "var(--nope)" }]);
    expect(palette).toEqual([S10_CATEGORICAL[0]]);
  });
});

describe("latencyRowsToSeries", () => {
  test("emits one row per percentile with numeric timestamps", () => {
    const rows = latencyRowsToSeries([{ key: "1700000000000", p50: 12.4, p95: 88.6, p99: 140 }]);
    expect(rows).toHaveLength(3);
    expect(rows.map((r) => r.pct)).toEqual(["p50", "p95", "p99"]);
    expect(rows[0]).toEqual({ t: 1700000000000, ms: 12, pct: "p50" });
    expect(rows[1].ms).toBe(89);
  });

  test("drops rows whose key is not a timestamp", () => {
    expect(latencyRowsToSeries([{ key: "not-a-ts", p50: 1, p95: 2, p99: 3 }])).toHaveLength(0);
  });
});

describe("barDataToOrdinal", () => {
  test("resolves chip colors and cycles the palette for unset ones", () => {
    const rows = barDataToOrdinal([
      { key: "bug", count: 4, c: "var(--c-clay)" },
      { key: "page", count: 9 },
    ]);
    expect(rows[0].color).toBe(S10_CHART_COLORS.clay);
    expect(rows[1].color).toBe(S10_CATEGORICAL[1]);
  });
});

describe("heatToCells", () => {
  test("flattens the matrix and skips holes", () => {
    const cells = heatToCells({
      rows: ["wk1", "wk2"],
      cols: ["0", "1"],
      values: [
        [100, 40],
        [100, Number.NaN],
      ],
    });
    expect(cells).toHaveLength(3);
    expect(cells[1]).toEqual({ row: "wk1", col: "1", value: 40 });
  });
});

describe("margins", () => {
  test("hbar keeps the house 130px label column; xy keeps a 44px y-gutter", () => {
    expect(HBAR_MARGIN.left).toBe(130);
    expect(XY_MARGIN.left).toBe(44);
  });
});

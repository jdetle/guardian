/* ============================================================================
   Shared semiotic chart defaults and data adapters.

   Pure module (no React, no DOM) so it stays bun-test friendly and importable
   from both server and client components. The console's data layer speaks the
   house shapes (Point/Series/BarDatum from app/components/charts.tsx); these
   adapters reshape them into the long-form rows semiotic accessors expect,
   resolving `var(--c-*)` chip colors to canvas-safe hex along the way.

   Accessor rule: charts receive string accessors into these adapted rows —
   never closures — per semiotic's own performance guidance.
   ============================================================================ */

import type { BarDatum, Point, Series } from "@/app/components/charts";
import { S10_CATEGORICAL, resolveChartColor } from "@/lib/semiotic-theme";

/** Standard margins for axis-bearing XY charts (44px y-gutter, 26px x-gutter). */
export const XY_MARGIN = { top: 8, right: 12, bottom: 26, left: 44 } as const;

/** Horizontal bars: 130px label column, matching the house BarChart layout. */
export const HBAR_MARGIN = { top: 4, right: 12, bottom: 4, left: 130 } as const;

/** Chrome-free inline sparklines (table cells). */
export const SPARK_MARGIN = { top: 2, right: 2, bottom: 2, left: 2 } as const;

/** Long-form XY row produced by the adapters below. */
export type XYRow = { t: number; v: number; k: string };

/**
 * Flatten the house multi-series shape (Point = {t, [seriesKey]: number})
 * into long-form rows keyed by series label, honoring the chart's visibility
 * toggles. Points missing a series key are skipped rather than zero-filled so
 * gaps render as gaps.
 */
export function pointsToXY(
  data: Point[],
  series: Series[],
  visible?: Record<string, boolean>
): XYRow[] {
  const rows: XYRow[] = [];
  for (const s of series) {
    if (visible && visible[s.key] === false) continue;
    for (const p of data) {
      const v = p[s.key];
      if (typeof v === "number" && Number.isFinite(v)) {
        rows.push({ t: p.t, v, k: s.label });
      }
    }
  }
  return rows;
}

/**
 * Resolve the series chip colors (`var(--c-*)` strings from lib/enums.ts) to
 * the hex palette semiotic needs, in series order, falling back to the
 * categorical cycle for series without an explicit color.
 */
export function seriesPalette(series: Series[], visible?: Record<string, boolean>): string[] {
  return series
    .filter((s) => !visible || visible[s.key] !== false)
    .map((s, i) => resolveChartColor(s.c) ?? S10_CATEGORICAL[i % S10_CATEGORICAL.length]);
}

/** Latency aggregate rows → long-form percentile series for lineBy="pct". */
export function latencyRowsToSeries(
  rows: { key: string; p50: number; p95: number; p99: number }[]
): { t: number; ms: number; pct: "p50" | "p95" | "p99" }[] {
  const out: { t: number; ms: number; pct: "p50" | "p95" | "p99" }[] = [];
  for (const r of rows) {
    const t = Number(r.key);
    if (!Number.isFinite(t)) continue;
    out.push({ t, ms: Math.round(r.p50), pct: "p50" });
    out.push({ t, ms: Math.round(r.p95), pct: "p95" });
    out.push({ t, ms: Math.round(r.p99), pct: "p99" });
  }
  return out;
}

/** House BarDatum rows → ordinal rows with canvas-safe colors. */
export function barDataToOrdinal(
  data: BarDatum[]
): { key: string; count: number; color: string }[] {
  return data.map((d, i) => ({
    key: d.key,
    count: d.count,
    color: resolveChartColor(d.c) ?? S10_CATEGORICAL[i % S10_CATEGORICAL.length],
  }));
}

/** House heatmap matrix → flat cells for semiotic's Heatmap accessors. */
export function heatToCells(data: {
  rows: string[];
  cols: string[];
  values: number[][];
}): { row: string; col: string; value: number }[] {
  const cells: { row: string; col: string; value: number }[] = [];
  data.rows.forEach((row, ri) => {
    data.cols.forEach((col, ci) => {
      const value = data.values[ri]?.[ci];
      if (typeof value === "number" && Number.isFinite(value)) {
        cells.push({ row, col, value });
      }
    });
  });
  return cells;
}

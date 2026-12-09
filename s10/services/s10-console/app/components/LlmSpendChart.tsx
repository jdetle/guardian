"use client";

import { AreaChart, type Point, type Series } from "@/app/components/charts";
import { fmtDay } from "@/lib/enums";

/** Daily LLM spend over the page window — one USD series from the
   `/v1/llm/cost?group_by=day` rollup (keys are `YYYY-MM-DD`). */
export function LlmSpendChart({ points }: { points: { day: string; cost: number }[] }) {
  const series: Series[] = [{ key: "spend", label: "USD", c: "var(--c-olive)" }];
  const data: Point[] = points
    .map((p) => ({ t: Date.parse(`${p.day}T00:00:00Z`), spend: p.cost }))
    .filter((p) => Number.isFinite(p.t));
  return (
    <AreaChart
      data={data}
      series={series}
      visible={{ spend: true }}
      height={200}
      mode="area"
      xfmt={fmtDay}
      yShort={false}
    />
  );
}

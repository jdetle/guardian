"use client";

import { useState } from "react";

import { AreaChart, Legend, type Point, type Series } from "@/app/components/charts";
import { fmtDay, fmtHour } from "@/lib/enums";

/** The Overview hero chart. A single live "signals" series — per-category
   hourly stacking isn't expressible in one s10-query aggregate call. */
export function HeroTimeseries({
  points,
  bucket,
}: {
  points: { t: number; count: number }[];
  bucket: "hour" | "day";
}) {
  const series: Series[] = [{ key: "signals", label: "signals", c: "var(--c-mustard)" }];
  const [vis, setVis] = useState<Record<string, boolean>>({ signals: true });
  const data: Point[] = points.map((p) => ({ t: p.t, signals: p.count }));
  return (
    <>
      <div className="legend-host" style={{ display: "flex", justifyContent: "flex-end" }}>
        <Legend
          series={series}
          visible={vis}
          onToggle={(k) => setVis((v) => ({ ...v, [k]: !v[k] }))}
        />
      </div>
      <AreaChart
        data={data}
        series={series}
        visible={vis}
        height={250}
        mode="area"
        xfmt={bucket === "day" ? fmtDay : fmtHour}
      />
    </>
  );
}

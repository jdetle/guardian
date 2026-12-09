"use client";

import { useState } from "react";

import { AreaChart, Legend, type Point, type Series } from "@/app/components/charts";
import { fmtDay, fmtHour } from "@/lib/enums";

/** p50/p95/p99 latency over time from a `bucket:*` metrics aggregate (keys
   are epoch-ms strings). Line mode — percentile series must not stack. */
export function LatencyChart({
  rows,
  bucket,
}: {
  rows: { key: string; p50: number; p95: number; p99: number }[];
  bucket: "hour" | "day";
}) {
  const series: Series[] = [
    { key: "p50", label: "p50", c: "var(--c-olive)" },
    { key: "p95", label: "p95", c: "var(--c-mustard)" },
    { key: "p99", label: "p99", c: "var(--c-clay)" },
  ];
  const [vis, setVis] = useState<Record<string, boolean>>({ p50: true, p95: true, p99: true });
  const data: Point[] = rows
    .map((r) => ({
      t: Number(r.key),
      p50: Math.round(r.p50),
      p95: Math.round(r.p95),
      p99: Math.round(r.p99),
    }))
    .filter((p) => Number.isFinite(p.t));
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
        height={220}
        mode="line"
        xfmt={bucket === "day" ? fmtDay : fmtHour}
        yShort={false}
      />
    </>
  );
}

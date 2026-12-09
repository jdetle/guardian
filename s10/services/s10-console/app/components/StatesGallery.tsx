/* ============================================================================
   s10 Console — data-surface states gallery (reference). Client component so the
   ErrorState retry handler is interactive. Ported from admin.jsx's States.
   ============================================================================ */
"use client";

import { LineChart, Heatmap, Scatterplot } from "semiotic/xy";
import { BarChart, ViolinPlot } from "semiotic/ordinal";
import { ForceDirectedGraph, Treemap } from "semiotic/network";

import {
  EmptyState,
  ErrorState,
  SkeletonChart,
  SkeletonRows,
  TruncatedBanner,
} from "@/app/components/charts";
import { SemioticPanel } from "@/app/components/semiotic/SemioticPanel";
import { HBAR_MARGIN, XY_MARGIN, barDataToOrdinal } from "@/lib/semiotic-defaults";
import { S10_CATEGORICAL } from "@/lib/semiotic-theme";

/* Deterministic fixtures — the gallery doubles as the visual harness for the
   semiotic theme bridge (dark contrast, tick legibility, tooltip surfaces),
   so the same marks must render on every visit. */
const DAY = 86_400_000;
const T0 = Date.UTC(2026, 4, 1);
const XY_FIXTURE = [4, 6, 5, 9, 7, 12, 10, 14, 11, 16, 13, 18].flatMap((v, i) => [
  { t: T0 + i * DAY, v, k: "ingested" },
  { t: T0 + i * DAY, v: Math.max(0, v - 2 - (i % 3)), k: "scrubbed" },
]);
const BAR_FIXTURE = barDataToOrdinal([
  { key: "page", count: 1240, c: "var(--c-slate)" },
  { key: "event", count: 980, c: "var(--c-olive)" },
  { key: "metric", count: 410, c: "var(--c-mustard)" },
  { key: "span", count: 322, c: "var(--c-iris)" },
  { key: "bug", count: 41, c: "var(--c-clay)" },
]);
const HEAT_FIXTURE = ["wk 0", "wk 1", "wk 2", "wk 3"].flatMap((row, ri) =>
  ["0", "1", "2", "3"].map((col, ci) => ({
    row,
    col,
    value: ci === 0 ? 100 : Math.max(4, 64 - ri * 9 - ci * 13),
  }))
);
const NET_FIXTURE = {
  nodes: ["web", "ingest", "wal", "query", "console"].map((id) => ({ id })),
  edges: [
    { source: "web", target: "ingest" },
    { source: "ingest", target: "wal" },
    { source: "wal", target: "query" },
    { source: "query", target: "console" },
    { source: "ingest", target: "query" },
  ],
};
// Issue-triage shape: x = occurrence count, y = affected users, size = recency,
// color = verdict — the "what to fix first" quadrant.
const SCATTER_FIXTURE = [
  { x: 4, y: 2, size: 6, group: "open" },
  { x: 18, y: 9, size: 14, group: "open" },
  { x: 42, y: 5, size: 9, group: "ignored" },
  { x: 7, y: 7, size: 11, group: "open" },
  { x: 120, y: 38, size: 22, group: "open" },
  { x: 33, y: 3, size: 4, group: "resolved" },
];
// LCP distribution by device — bimodal mobile tail vs tight desktop cluster,
// the shape a p50/p95 pair averages away. One row per observation.
const VIOLIN_FIXTURE = ["desktop", "mobile"].flatMap((category) =>
  (category === "desktop"
    ? [820, 900, 950, 1010, 1080, 1120, 1180, 1240, 1300, 1500]
    : [1400, 1600, 1750, 1900, 2050, 2200, 2400, 2700, 3100, 3600]
  ).map((value) => ({ category, value }))
);
// LLM cost by model · operation — a single hierarchy root, value-weighted.
// Root carries an optional `value` so the "value" accessor typechecks against
// the node type (semiotic sums leaf values for the layout).
const TREE_FIXTURE: { name: string; value?: number; children: { name: string; value: number }[] } = {
  name: "llm cost",
  children: [
    { name: "opus · ask", value: 1240 },
    { name: "opus · report", value: 820 },
    { name: "sonnet · classify", value: 410 },
    { name: "sonnet · summarize", value: 280 },
    { name: "haiku · tag", value: 90 },
  ],
};

export function StatesGallery() {
  return (
    <div className="page fade-in">
      <div className="eyebrow">Reference</div>
      <h1 className="page-h1">Data-surface states</h1>
      <p className="page-lede">
        Every data surface in the console is designed for these states. Shown here once as a
        reference.
      </p>

      <div className="grid" style={{ gridTemplateColumns: "1fr 1fr", gap: 14, marginTop: 16 }}>
        <div className="panel">
          <div className="panel-head">
            <span className="panel-title">Loading · skeleton</span>
          </div>
          <div className="panel-pad">
            <SkeletonChart height={180} />
          </div>
        </div>
        <div className="panel">
          <div className="panel-head">
            <span className="panel-title">Loading · rows</span>
          </div>
          <div className="panel-pad">
            <SkeletonRows n={5} />
          </div>
        </div>
        <div className="panel">
          <div className="panel-head">
            <span className="panel-title">Empty</span>
          </div>
          <EmptyState
            title="No data in this window"
            hint="Nothing was ingested for this selection. Widen the window or clear filters."
            glyph="empty"
          />
        </div>
        <div className="panel">
          <div className="panel-head">
            <span className="panel-title">Error</span>
          </div>
          <div className="panel-pad">
            <ErrorState
              message="GET /v1/admin/aggregate → 503 upstream_unavailable"
              onRetry={() => {}}
            />
          </div>
        </div>
        <div className="panel" style={{ gridColumn: "span 2" }}>
          <div className="panel-head">
            <span className="panel-title">High cardinality · truncated</span>
          </div>
          <div className="panel-pad" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <TruncatedBanner>
              Result exceeded the <b>10,000-series cardinality cap</b> — showing the top 50 by
              volume. Add a filter to narrow the dimension.
            </TruncatedBanner>
            <div className="row wrap" style={{ gap: 7 }}>
              {["/p/8a2f…", "/p/19cc…", "/p/77b0…", "/p/c41e…", "/p/0d92…"].map((x) => (
                <span key={x} className="chip sm" style={{ ["--chip-c" as string]: "var(--c-neutral)" }}>
                  <span className="chip-dot" />
                  {x}
                </span>
              ))}
              <span className="chip sm" style={{ ["--chip-c" as string]: "var(--c-mustard)" }}>
                +9,950 more
              </span>
            </div>
          </div>
        </div>
      </div>

      <div className="eyebrow" style={{ marginTop: 28 }}>
        Reference · semiotic
      </div>
      <h2 className="page-h1" style={{ fontSize: 19 }}>
        Semiotic chart families
      </h2>
      <p className="page-lede">
        One chart per family, themed by the <code>--semiotic-*</code> bridge. This section is the
        standing visual harness for dark-theme contrast, tick legibility, tooltip surfaces, and
        chip-aligned series colors.
      </p>

      <div className="grid" style={{ gridTemplateColumns: "1fr 1fr", gap: 14, marginTop: 16 }}>
        <div className="panel">
          <div className="panel-head">
            <span className="panel-title">xy · LineChart (multi-series, time axis)</span>
          </div>
          <div className="panel-pad">
            <SemioticPanel height={220}>
              <LineChart
                data={XY_FIXTURE}
                xAccessor="t"
                yAccessor="v"
                lineBy="k"
                xScaleType="time"
                height={220}
                responsiveWidth
                margin={XY_MARGIN}
                colorScheme={S10_CATEGORICAL}
              />
            </SemioticPanel>
          </div>
        </div>
        <div className="panel">
          <div className="panel-head">
            <span className="panel-title">ordinal · BarChart (horizontal, chip colors)</span>
          </div>
          <div className="panel-pad">
            <SemioticPanel height={220}>
              <BarChart
                data={BAR_FIXTURE}
                categoryAccessor="key"
                valueAccessor="count"
                colorBy="key"
                colorScheme={BAR_FIXTURE.map((d) => d.color)}
                orientation="horizontal"
                height={220}
                responsiveWidth
                margin={HBAR_MARGIN}
              />
            </SemioticPanel>
          </div>
        </div>
        <div className="panel">
          <div className="panel-head">
            <span className="panel-title">xy · Heatmap (retention shape)</span>
          </div>
          <div className="panel-pad">
            <SemioticPanel height={220}>
              <Heatmap
                data={HEAT_FIXTURE}
                xAccessor="col"
                yAccessor="row"
                valueAccessor="value"
                height={220}
                responsiveWidth
                // Explicit: the CSS-var theme bridge can't deliver
                // `colors.sequential` (no --semiotic-* var for it), so without
                // this the chart falls back to "blues". See SEM-001.
                colorScheme="oranges"
              />
            </SemioticPanel>
          </div>
        </div>
        <div className="panel">
          <div className="panel-head">
            <span className="panel-title">network · ForceDirectedGraph (ingest topology)</span>
          </div>
          <div className="panel-pad">
            <SemioticPanel height={220}>
              <ForceDirectedGraph
                nodes={NET_FIXTURE.nodes}
                edges={NET_FIXTURE.edges}
                nodeIDAccessor="id"
                height={220}
                responsiveWidth
                colorScheme={S10_CATEGORICAL}
              />
            </SemioticPanel>
          </div>
        </div>
        <div className="panel">
          <div className="panel-head">
            <span className="panel-title">xy · Scatterplot (issue triage)</span>
          </div>
          <div className="panel-pad">
            <SemioticPanel height={220}>
              <Scatterplot
                data={SCATTER_FIXTURE}
                xAccessor="x"
                yAccessor="y"
                sizeBy="size"
                colorBy="group"
                height={220}
                responsiveWidth
                margin={XY_MARGIN}
                colorScheme={S10_CATEGORICAL}
              />
            </SemioticPanel>
          </div>
        </div>
        <div className="panel">
          <div className="panel-head">
            <span className="panel-title">ordinal · ViolinPlot (latency distribution)</span>
          </div>
          <div className="panel-pad">
            <SemioticPanel height={220}>
              <ViolinPlot
                data={VIOLIN_FIXTURE}
                categoryAccessor="category"
                valueAccessor="value"
                height={220}
                responsiveWidth
                colorScheme={S10_CATEGORICAL}
              />
            </SemioticPanel>
          </div>
        </div>
        <div className="panel" style={{ gridColumn: "span 2" }}>
          <div className="panel-head">
            <span className="panel-title">network · Treemap (cost breakdown)</span>
          </div>
          <div className="panel-pad">
            <SemioticPanel height={240}>
              <Treemap
                data={TREE_FIXTURE}
                childrenAccessor="children"
                valueAccessor="value"
                nodeIdAccessor="name"
                nodeLabel="name"
                colorBy="name"
                height={240}
                responsiveWidth
                colorScheme={S10_CATEGORICAL}
              />
            </SemioticPanel>
          </div>
        </div>
      </div>
    </div>
  );
}

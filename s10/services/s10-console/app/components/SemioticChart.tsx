"use client";

/* ============================================================================
   <SemioticChart /> — beta visualization renderer.

   Wraps the `semiotic` library and maps the three `semiotic_*` chart_spec
   kinds that Sonnet may pick when ?beta=1 to concrete semiotic components.
   Each kind defines a minimal-shape data contract that Sonnet can populate
   without needing the full semiotic API:

   - `semiotic_xy`      → <LineChart>          data: [{x, y, series?}]
   - `semiotic_ordinal` → <BarChart>           data: [{category, value, color?}]
   - `semiotic_network` → <ForceDirectedGraph> { nodes: [{id, label?}], edges: [{source, target}] }

   Components come from the per-family subpath bundles (semiotic/xy etc.),
   not the root bundle — the root bundle is ~2.3x the gzip cost of a family
   bundle and duplicates everything the subpaths already ship. Theming is
   inherited from the `--semiotic-*` custom properties injected by
   <SemioticThemeStyle /> in the console layout.

   Anything unexpected falls through to a labeled EmptyState rather than
   crashing the page, backstopped by ChartBoundary (see SemioticPanel.tsx for
   why that boundary is hand-rolled — SEMIOTIC-TRACKER SEM-001).
   ============================================================================ */

import { LineChart as SemioticLine, Heatmap, Scatterplot } from "semiotic/xy";
import { BarChart as SemioticBar, ViolinPlot } from "semiotic/ordinal";
import { ForceDirectedGraph, SankeyDiagram, Treemap } from "semiotic/network";

import { EmptyState } from "@/app/components/charts";
import { ChartBoundary } from "@/app/components/semiotic/SemioticPanel";
import { S10_CATEGORICAL } from "@/lib/semiotic-theme";
import type { SemioticChartSpec } from "@/app/(console)/signals/tools";

const HEIGHT = 320;

function as<T>(v: unknown): T | undefined {
  return v as T | undefined;
}

function XyChart({ props }: { props: Record<string, unknown> }) {
  const data = as<Array<Record<string, unknown>>>(props.data);
  if (!Array.isArray(data) || data.length === 0) {
    return <EmptyState title="No data in this window" glyph="empty" />;
  }
  // Semiotic's LineChart groups by a `series` field when present in the data;
  // no accessor prop is needed (per the package's own example in LineChartProps).
  return (
    <SemioticLine
      data={data as Array<{ x: number; y: number; series?: string }>}
      xAccessor="x"
      yAccessor="y"
      height={HEIGHT}
      xLabel={as<string>(props.xLabel) ?? "x"}
      yLabel={as<string>(props.yLabel) ?? "y"}
      // The CSS-var theme carries chrome colors only (no categorical vars) —
      // the palette must ride in as a prop. See SEM-001 in the header comment.
      colorScheme={S10_CATEGORICAL}
    />
  );
}

function OrdinalChart({ props }: { props: Record<string, unknown> }) {
  const data = as<Array<Record<string, unknown>>>(props.data);
  if (!Array.isArray(data) || data.length === 0) {
    return <EmptyState title="No data in this window" glyph="empty" />;
  }
  return (
    <SemioticBar
      data={data as Array<{ category: string; value: number; color?: string }>}
      categoryAccessor="category"
      valueAccessor="value"
      height={HEIGHT}
      colorScheme={S10_CATEGORICAL}
    />
  );
}

function NetworkChart({ props }: { props: Record<string, unknown> }) {
  const nodes = as<Array<Record<string, unknown>>>(props.nodes);
  const edges = as<Array<Record<string, unknown>>>(props.edges);
  if (!Array.isArray(nodes) || !Array.isArray(edges) || nodes.length === 0) {
    return <EmptyState title="No graph in this window" glyph="empty" />;
  }
  return (
    <ForceDirectedGraph
      nodes={nodes as Array<{ id: string; label?: string }>}
      edges={edges as Array<{ source: string; target: string }>}
      nodeIDAccessor="id"
      height={HEIGHT}
      colorScheme={S10_CATEGORICAL}
    />
  );
}

function SankeyChart({ props }: { props: Record<string, unknown> }) {
  const nodes = as<Array<{ id: string; label?: string }>>(props.nodes);
  const rawEdges = as<Array<{ source: string; target: string; value?: number }>>(props.edges);
  if (!Array.isArray(nodes) || !Array.isArray(rawEdges) || nodes.length === 0) {
    return <EmptyState title="No flow in this window" glyph="empty" />;
  }
  // Sankey is acyclic + value-weighted; default a missing weight to 1 so a
  // bare {source,target} edge still lays out instead of collapsing the ribbon.
  const edges = rawEdges.map((e) => ({
    source: e.source,
    target: e.target,
    value: typeof e.value === "number" && Number.isFinite(e.value) ? e.value : 1,
  }));
  return (
    <SankeyDiagram
      nodes={nodes}
      edges={edges}
      nodeIdAccessor="id"
      sourceAccessor="source"
      targetAccessor="target"
      valueAccessor="value"
      orientation="horizontal"
      nodeAlign="left"
      edgeColorBy="gradient"
      edgeOpacity={0.55}
      height={HEIGHT}
      showLegend={false}
      colorScheme={S10_CATEGORICAL}
    />
  );
}

function HeatmapChart({ props }: { props: Record<string, unknown> }) {
  const data = as<Array<Record<string, unknown>>>(props.data);
  if (!Array.isArray(data) || data.length === 0) {
    return <EmptyState title="No data in this window" glyph="empty" />;
  }
  // Heatmap wants a named sequential scale ("viridis", "oranges", …); the
  // categorical chip palette would flatten every cell to one hue. See SEM-001.
  const colorScheme = as<string>(props.colorScheme) ?? "viridis";
  return (
    <Heatmap
      data={data as Array<{ x: string | number; y: string | number; value: number }>}
      xAccessor="x"
      yAccessor="y"
      valueAccessor="value"
      colorScheme={colorScheme}
      height={HEIGHT}
    />
  );
}

function ScatterChart({ props }: { props: Record<string, unknown> }) {
  const data = as<Array<Record<string, unknown>>>(props.data);
  if (!Array.isArray(data) || data.length === 0) {
    return <EmptyState title="No data in this window" glyph="empty" />;
  }
  // Only wire size/color encodings the data actually carries — an accessor
  // pointing at an absent field yields NaN radii / blank fills.
  const sizeBy = data.some((d) => typeof d.size === "number") ? "size" : undefined;
  const colorBy = data.some((d) => typeof d.group === "string") ? "group" : undefined;
  return (
    <Scatterplot
      data={data as Array<{ x: number; y: number; size?: number; group?: string }>}
      xAccessor="x"
      yAccessor="y"
      sizeBy={sizeBy}
      colorBy={colorBy}
      xLabel={as<string>(props.xLabel) ?? "x"}
      yLabel={as<string>(props.yLabel) ?? "y"}
      height={HEIGHT}
      colorScheme={S10_CATEGORICAL}
    />
  );
}

function ViolinChart({ props }: { props: Record<string, unknown> }) {
  const data = as<Array<Record<string, unknown>>>(props.data);
  if (!Array.isArray(data) || data.length === 0) {
    return <EmptyState title="No data in this window" glyph="empty" />;
  }
  return (
    <ViolinPlot
      data={data as Array<{ category: string; value: number }>}
      categoryAccessor="category"
      valueAccessor="value"
      orientation="vertical"
      height={HEIGHT}
      colorScheme={S10_CATEGORICAL}
    />
  );
}

function TreemapChart({ props }: { props: Record<string, unknown> }) {
  const data = as<{ name?: string; value?: number; children?: unknown[] }>(props.data);
  if (!data || typeof data !== "object" || !Array.isArray(data.children) || data.children.length === 0) {
    return <EmptyState title="No data in this window" glyph="empty" />;
  }
  return (
    <Treemap
      data={data as { name: string; value?: number; children: Array<{ name: string; value: number }> }}
      childrenAccessor="children"
      valueAccessor="value"
      nodeIdAccessor="name"
      nodeLabel="name"
      colorBy="name"
      height={HEIGHT}
      colorScheme={S10_CATEGORICAL}
    />
  );
}

export function SemioticChart({ spec }: { spec: SemioticChartSpec }) {
  const props = (spec.props ?? {}) as Record<string, unknown>;
  return (
    <ChartBoundary
      fallback={
        <EmptyState
          glyph="alert"
          title="Semiotic could not render this spec"
          hint="The model returned a chart shape this beta renderer doesn't yet support. Toggle beta off to fall back to the house chart vocabulary."
        />
      }
    >
      {spec.kind === "semiotic_xy" ? <XyChart props={props} /> : null}
      {spec.kind === "semiotic_ordinal" ? <OrdinalChart props={props} /> : null}
      {spec.kind === "semiotic_network" ? <NetworkChart props={props} /> : null}
      {spec.kind === "semiotic_sankey" ? <SankeyChart props={props} /> : null}
      {spec.kind === "semiotic_heatmap" ? <HeatmapChart props={props} /> : null}
      {spec.kind === "semiotic_scatter" ? <ScatterChart props={props} /> : null}
      {spec.kind === "semiotic_violin" ? <ViolinChart props={props} /> : null}
      {spec.kind === "semiotic_treemap" ? <TreemapChart props={props} /> : null}
    </ChartBoundary>
  );
}

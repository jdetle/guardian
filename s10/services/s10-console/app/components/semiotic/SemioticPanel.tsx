"use client";

/* ============================================================================
   Shared chrome for semiotic charts.

   <SemioticPanel> is the one wrapper every semiotic chart in the console
   renders inside: it pins a minimum height (so canvas/SVG swaps never
   collapse the panel), and backstops render crashes with a house EmptyState
   instead of taking down the page.

   ChartBoundary is hand-rolled rather than semiotic's own ChartErrorBoundary
   because that component is only exported from the root "semiotic" bundle,
   which would drag ~203KB gz of duplicate chart code into the client chunk.
   // SEMIOTIC-TRACKER SEM-001: replace with the upstream export once a
   // subpath ships one. Row: docs/semiotic/tracker.md

   clientOnlyChart() is the per-chart hydration escape hatch: if a specific
   chart exhibits SSR/hydration drift (e.g. responsiveWidth measurement
   mismatches), wrap its import so it renders client-only behind a skeleton
   without changing the call site shape.
   ============================================================================ */

import * as React from "react";
import dynamic from "next/dynamic";

import { EmptyState, SkeletonChart } from "@/app/components/charts";

export class ChartBoundary extends React.Component<
  { fallback: React.ReactNode; children: React.ReactNode },
  { failed: boolean }
> {
  state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  render() {
    return this.state.failed ? this.props.fallback : this.props.children;
  }
}

export function SemioticPanel({
  height = 280,
  title = "Chart failed to render",
  hint,
  children,
}: {
  /** Reserved vertical space; charts inside should use the same height. */
  height?: number;
  /** Boundary fallback title. */
  title?: string;
  hint?: React.ReactNode;
  children: React.ReactNode;
}) {
  return (
    <ChartBoundary fallback={<EmptyState glyph="alert" title={title} hint={hint} />}>
      <div style={{ minHeight: height }}>{children}</div>
    </ChartBoundary>
  );
}

/**
 * Wrap a semiotic chart import so it renders client-only behind a skeleton.
 * Usage:
 *   const LineChart = clientOnlyChart(() =>
 *     import("semiotic/xy").then((m) => ({ default: m.LineChart }))
 *   );
 */
export function clientOnlyChart<P extends object>(
  loader: () => Promise<{ default: React.ComponentType<P> }>,
  height = 280
) {
  return dynamic(loader, { ssr: false, loading: () => <SkeletonChart height={height} /> });
}

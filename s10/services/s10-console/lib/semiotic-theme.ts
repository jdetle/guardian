/* ============================================================================
   s10 dark theme for semiotic charts.

   Bridges the console's CSS design tokens (app/globals.css) into semiotic's
   `SemioticTheme` shape. Every color is a literal:
   semiotic does arithmetic on theme colors, and its canvas can read neither
   `var(--…)` nor `light-dark(…)`. The chart hues have one value for both
   themes. The text and surface literals here are the dark ones, and
   globals.css replaces them wherever the chart draws SVG.

   Consumed two ways:
   - <SemioticThemeStyle /> serializes it to `--semiotic-*` CSS custom
     properties via `themeToCSS()` (zero client JS).
   - Chart wrappers import S10_CATEGORICAL / resolveChartColor for
     per-series and per-datum colors that must match the chip colors
     defined in lib/enums.ts.
   ============================================================================ */

import type { SemioticTheme } from "semiotic/themes";

/** Hex equivalents of the `--c-*` chart tokens in globals.css. */
export const S10_CHART_COLORS = {
  sage: "#3d8f55",
  olive: "#4472e0",
  mustard: "#a8780a",
  bark: "#8f6f52",
  terracotta: "#c4582f",
  rose: "#c4587c",
  clay: "#d14d4d",
  plum: "#1a88c9",
  iris: "#7a5cf0",
  slate: "#c0701a",
  teal: "#0f9486",
  cyan: "#b14fc4",
  fern: "#6f8f1c",
  neutral: "#7b8494",
} as const;

/** Hex equivalents of the severity / status tokens in globals.css. */
export const S10_STATUS_COLORS = {
  sevFatal: "#f07a72",
  sevError: "#e4827a",
  sevWarning: "#e4c06d",
  sevInfo: "#8fbfe0",
  sevDebug: "#9aa3b4",
  ok: "#86c797",
  warn: "#e4c06d",
  bad: "#e4827a",
} as const;

const INK = "#e9ebf0"; //        --ink
const MUTED_INK = "#9aa3b4"; //  --muted-ink
const SURFACE = "#171b23"; //    --raised
const GRID = "rgba(205, 214, 232, 0.12)"; //   --line
const BORDER = "rgba(205, 214, 232, 0.22)"; // --line-strong

/**
 * Default categorical cycle. The first ten entries follow the KIND enum
 * order in lib/enums.ts (event, page, identify, alias, group, log, metric,
 * span, bug, raw) so that series colors in kind-keyed charts match the
 * kind chips rendered next to them.
 */
export const S10_CATEGORICAL: string[] = [
  S10_CHART_COLORS.olive, //   kind: event
  S10_CHART_COLORS.slate, //   kind: page
  S10_CHART_COLORS.teal, //    kind: identify
  S10_CHART_COLORS.cyan, //    kind: alias
  S10_CHART_COLORS.fern, //    kind: group
  S10_CHART_COLORS.neutral, // kind: log
  S10_CHART_COLORS.mustard, // kind: metric
  S10_CHART_COLORS.iris, //    kind: span
  S10_CHART_COLORS.clay, //    kind: bug
  S10_CHART_COLORS.plum, //    kind: raw
  S10_CHART_COLORS.sage,
  S10_CHART_COLORS.bark,
  S10_CHART_COLORS.terracotta,
  S10_CHART_COLORS.rose,
];

export const S10_DARK_THEME: SemioticTheme = {
  mode: "dark",
  colors: {
    primary: S10_CHART_COLORS.olive,
    secondary: S10_CHART_COLORS.slate,
    categorical: S10_CATEGORICAL,
    sequential: "blues",
    diverging: "RdBu",
    // Panels own their surface wash; charts paint nothing behind marks.
    background: "transparent",
    surface: SURFACE,
    text: INK,
    textSecondary: MUTED_INK,
    grid: GRID,
    border: BORDER,
    cellBorder: GRID,
    focus: S10_CHART_COLORS.olive,
    selection: S10_CHART_COLORS.olive,
    selectionOpacity: 0.15,
    annotation: INK,
    success: S10_STATUS_COLORS.ok,
    warning: S10_STATUS_COLORS.warn,
    danger: S10_STATUS_COLORS.bad,
    error: S10_STATUS_COLORS.sevFatal,
    info: S10_STATUS_COLORS.sevInfo,
  },
  typography: {
    fontFamily: "ui-sans-serif, system-ui, -apple-system, 'Segoe UI', Roboto, Arial, sans-serif", // --font-ui
    tickFontFamily:
      "ui-monospace, 'SF Mono', 'JetBrains Mono', Menlo, Monaco, Consolas, monospace", // --font-mono
    titleSize: 13,
    labelSize: 12,
    tickSize: 12,
    legendSize: 12,
  },
  tooltip: {
    background: SURFACE,
    text: INK,
    borderRadius: "8px", // --radius-sm
    fontSize: "12px",
    shadow: "0 4px 12px rgba(0, 0, 0, 0.45), 0 24px 60px rgba(0, 0, 0, 0.4)", // --shadow-pop
  },
  borderRadius: "8px", // --radius-sm
};

/**
 * Map the `var(--…)` color strings carried by lib/enums.ts chip metadata
 * (e.g. KIND.event.c === "var(--c-olive)") to theme hex values usable in
 * semiotic props. CSS variables render fine in the console's own SVG, but
 * semiotic's canvas renderer and color math need literals. Hex/rgba/named
 * colors pass through untouched.
 */
const VAR_TO_HEX: Record<string, string> = {
  "--c-sage": S10_CHART_COLORS.sage,
  "--c-olive": S10_CHART_COLORS.olive,
  "--c-mustard": S10_CHART_COLORS.mustard,
  "--c-bark": S10_CHART_COLORS.bark,
  "--c-terracotta": S10_CHART_COLORS.terracotta,
  "--c-rose": S10_CHART_COLORS.rose,
  "--c-clay": S10_CHART_COLORS.clay,
  "--c-plum": S10_CHART_COLORS.plum,
  "--c-iris": S10_CHART_COLORS.iris,
  "--c-slate": S10_CHART_COLORS.slate,
  "--c-teal": S10_CHART_COLORS.teal,
  "--c-cyan": S10_CHART_COLORS.cyan,
  "--c-fern": S10_CHART_COLORS.fern,
  "--c-neutral": S10_CHART_COLORS.neutral,
  "--sev-fatal": S10_STATUS_COLORS.sevFatal,
  "--sev-error": S10_STATUS_COLORS.sevError,
  "--sev-warning": S10_STATUS_COLORS.sevWarning,
  "--sev-info": S10_STATUS_COLORS.sevInfo,
  "--sev-debug": S10_STATUS_COLORS.sevDebug,
  "--ok": S10_STATUS_COLORS.ok,
  "--warn": S10_STATUS_COLORS.warn,
  "--bad": S10_STATUS_COLORS.bad,
};

export function resolveChartColor(c: string | undefined): string | undefined {
  if (!c) return undefined;
  const m = /^var\((--[a-z0-9-]+)\)$/i.exec(c.trim());
  if (!m) return c;
  return VAR_TO_HEX[m[1]];
}

/**
 * Serialize S10_DARK_THEME to the `--semiotic-*` custom-property block that
 * semiotic's chart bundles read at render time.
 *
 * This hand-rolls what `themeToCSS()` from "semiotic/themes" produces.
 * We cannot call the upstream serializer from a server component because the
 * themes bundle ships behind a `"use client"` banner even though the function
 * is pure (SEMIOTIC-TRACKER SEM-002, docs/semiotic/tracker.md). Output parity
 * with the upstream serializer is pinned by lib/semiotic-theme.test.ts, which
 * runs both against the same theme — if upstream changes its serialization,
 * that test fails and this function gets updated alongside the bump.
 *
 * Note: the upstream var vocabulary carries chrome colors only — there are no
 * `--semiotic-categorical-*` variables. Chart wrappers must pass the palette
 * explicitly (`colors={S10_CATEGORICAL}`) until theming is reachable without
 * the root bundle (SEM-001).
 */
export function semioticThemeCSS(selector = ":root"): string {
  const { colors: c, typography: t, tooltip } = S10_DARK_THEME;
  const lines: string[] = [];
  const push = (name: string, v: string | number | undefined) => {
    if (v !== undefined) lines.push(`  --semiotic-${name}: ${v};`);
  };

  push("bg", c.background);
  push("text", c.text);
  push("text-secondary", c.textSecondary);
  push("grid", c.grid);
  push("border", c.border);
  push("primary", c.primary);
  push("font-family", t.fontFamily);
  push("focus", c.focus);
  push("selection-color", c.selection);
  push("selection-opacity", c.selectionOpacity);
  push("diverging", c.diverging);
  push("tooltip-bg", tooltip?.background);
  push("tooltip-text", tooltip?.text);
  push("tooltip-radius", tooltip?.borderRadius);
  push("tooltip-font-size", tooltip?.fontSize);
  push("tooltip-shadow", tooltip?.shadow);
  push("border-radius", S10_DARK_THEME.borderRadius);
  push("annotation-color", c.annotation);
  push("legend-font-size", t.legendSize !== undefined ? `${t.legendSize}px` : undefined);
  push("tick-font-family", t.tickFontFamily);
  push("tick-font-size", `${t.tickSize}px`);
  push("axis-label-font-size", `${t.labelSize}px`);
  push("secondary", c.secondary);
  push("surface", c.surface);
  push("success", c.success);
  push("danger", c.danger);
  push("warning", c.warning);
  push("error", c.error);
  push("info", c.info);

  return `${selector} {\n${lines.join("\n")}\n}`;
}

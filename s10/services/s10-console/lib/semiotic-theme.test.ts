import { describe, expect, test } from "bun:test";

import { themeToCSS } from "semiotic/themes";

import { KIND, SEVERITY } from "@/lib/enums";
import {
  S10_CATEGORICAL,
  S10_CHART_COLORS,
  S10_DARK_THEME,
  resolveChartColor,
  semioticThemeCSS,
} from "@/lib/semiotic-theme";

const HEX = /^#[0-9a-f]{6}$/;
const HEX_OR_RGBA = /^(#[0-9a-f]{6}|rgba\(\d+, \d+, \d+, 0?\.\d+\)|transparent)$/;

describe("S10_DARK_THEME", () => {
  test("is a dark theme with the full semantic role set", () => {
    expect(S10_DARK_THEME.mode).toBe("dark");
    for (const role of ["success", "warning", "danger", "error", "info"] as const) {
      expect(S10_DARK_THEME.colors[role]).toMatch(HEX);
    }
  });

  test("every color is a literal d3-parsable value, never oklch or var()", () => {
    const flat = [
      ...Object.values(S10_DARK_THEME.colors).filter(
        (v): v is string => typeof v === "string"
      ),
      ...S10_DARK_THEME.colors.categorical,
    ];
    for (const c of flat) {
      // `sequential` / `diverging` are d3 scheme names, not colors.
      if (c === S10_DARK_THEME.colors.sequential) continue;
      if (c === S10_DARK_THEME.colors.diverging) continue;
      expect(c).toMatch(HEX_OR_RGBA);
    }
  });

  test("categorical cycle has 14 entries and leads with the KIND chip order", () => {
    expect(S10_CATEGORICAL).toHaveLength(14);
    expect(new Set(S10_CATEGORICAL).size).toBe(14);
    const kindOrder = Object.values(KIND).map((k) => resolveChartColor(k.c));
    expect(kindOrder).toEqual(S10_CATEGORICAL.slice(0, kindOrder.length));
  });

  test("typography uses literal font stacks (canvas ctx.font cannot read var())", () => {
    expect(S10_DARK_THEME.typography.fontFamily).not.toContain("var(");
    expect(S10_DARK_THEME.typography.tickFontFamily).toContain("monospace");
  });
});

describe("one palette", () => {
  test("globals.css and the chart theme hold the same chart hues", async () => {
    const css = await Bun.file(new URL("../app/globals.css", import.meta.url)).text();
    for (const [name, hex] of Object.entries(S10_CHART_COLORS)) {
      expect(css).toMatch(new RegExp(`--c-${name}:\\s*${hex};`));
    }
  });
});

describe("semioticThemeCSS", () => {
  test("serializes the theme to --semiotic-* custom properties", () => {
    const css = semioticThemeCSS(":root");
    expect(css).toContain(":root");
    expect(css).toContain("--semiotic-text: #e9ebf0");
    expect(css).toContain("--semiotic-primary: #4472e0");
  });

  // SEMIOTIC-TRACKER SEM-002: themes bundle is "use client"-bannered, so the
  // server component uses our serializer. This parity pin guarantees the two
  // never drift — when a semiotic bump changes themeToCSS output, this fails
  // and semioticThemeCSS must be updated in the same PR.
  test("matches upstream themeToCSS byte for byte", () => {
    expect(semioticThemeCSS(":root")).toBe(themeToCSS(S10_DARK_THEME, ":root"));
  });
});

describe("resolveChartColor", () => {
  test("maps enums.ts chip var() strings to theme hex", () => {
    expect(resolveChartColor("var(--c-mustard)")).toBe(S10_CHART_COLORS.mustard);
    expect(resolveChartColor(KIND.bug.c)).toBe(S10_CHART_COLORS.clay);
    expect(resolveChartColor(SEVERITY.error.c)).toMatch(HEX);
  });

  test("passes through literals and rejects unknown vars", () => {
    expect(resolveChartColor("#123456")).toBe("#123456");
    expect(resolveChartColor("rgba(0, 0, 0, 0.5)")).toBe("rgba(0, 0, 0, 0.5)");
    expect(resolveChartColor(undefined)).toBeUndefined();
    expect(resolveChartColor("var(--not-a-token)")).toBeUndefined();
  });
});

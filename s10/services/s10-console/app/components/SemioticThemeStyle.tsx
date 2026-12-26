/* ============================================================================
   <SemioticThemeStyle /> — injects the s10 dark theme for semiotic charts
   as `--semiotic-*` CSS custom properties scoped to :root.

   This is a server component on purpose: semiotic's chart bundles read
   `--semiotic-*` variables at render time, so one style block themes every
   chart on the page with zero client JS. Two upstream limitations shape the
   implementation:

   // SEMIOTIC-TRACKER SEM-001: ThemeProvider/ChartErrorBoundary are exported
   // only from the root "semiotic" bundle — context theming would pull the
   // full library into the client chunk. Row: docs/semiotic/tracker.md
   // SEMIOTIC-TRACKER SEM-002: "semiotic/themes" ships a "use client" banner,
   // so its themeToCSS() cannot be called from a server component; `bun run
   // generate` calls it ahead of time and a test keeps the result current.
   // Row: docs/semiotic/tracker.md
   ============================================================================ */

import { SEMIOTIC_THEME_CSS } from "@/lib/semiotic-theme.generated";

export function SemioticThemeStyle() {
  return <style id="s10-semiotic-theme" dangerouslySetInnerHTML={{ __html: SEMIOTIC_THEME_CSS }} />;
}

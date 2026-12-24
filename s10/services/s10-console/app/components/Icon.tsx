/* ============================================================================
   s10 Console — Icon
   Hand-drawn inline SVG icons in the design-system house style:
   stroke="currentColor", round caps/joins. No icon library.
   Ported verbatim from the design bundle's icons.jsx.
   ============================================================================ */
import type { CSSProperties } from "react";

export const I_PATHS: Record<string, string> = {
  /* nav */
  overview: '<path d="M3 13h8V3H3zM13 21h8V3h-8zM3 21h8v-6H3z"/>',
  signals: '<path d="M3 12h4l2 6 4-14 2 8h6"/>',
  bug: '<path d="M9 4l1.5 2M15 4l-1.5 2"/><rect x="7" y="7" width="10" height="11" rx="5"/><path d="M3 11h4M17 11h4M3 17h4M17 17h4M12 7v11"/>',
  ask: '<path d="M12 3l1.8 4.6L18.5 9l-3.6 3 1 5L12 14.6 8.1 17l1-5L5.5 9l4.7-1.4z"/>',
  admin: '<path d="M12 3l8 4v5c0 5-3.5 7.5-8 9-4.5-1.5-8-4-8-9V7z"/>',
  roadmap: '<path d="M4 6h10M4 12h16M4 18h7"/><circle cx="18" cy="6" r="1.6"/><circle cx="14" cy="18" r="1.6"/>',

  /* utility */
  copy: '<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V5a2 2 0 0 1 2-2h8"/>',
  check: '<path d="M5 12.5l4.5 4.5L19 6"/>',
  close: '<path d="M6 6l12 12M18 6L6 18"/>',
  chevron: '<path d="M9 6l6 6-6 6"/>',
  chevdown: '<path d="M6 9l6 6 6-6"/>',
  caret: '<path d="M6 9l6 6 6-6"/>',
  menu: '<path d="M4 7h16M4 12h16M4 17h16"/>',
  search: '<circle cx="11" cy="11" r="7"/><path d="M20 20l-4-4"/>',
  lock: '<rect x="5" y="11" width="14" height="9" rx="2"/><path d="M8 11V8a4 4 0 0 1 8 0v3"/>',
  shield: '<path d="M12 3l8 4v5c0 5-3.5 7.5-8 9-4.5-1.5-8-4-8-9V7z"/>',
  shieldcheck:
    '<path d="M12 3l8 4v5c0 5-3.5 7.5-8 9-4.5-1.5-8-4-8-9V7z"/><path d="M9 12l2 2 4-4"/>',
  clock: '<circle cx="12" cy="12" r="8"/><path d="M12 8v4l3 2"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  pin: '<path d="M12 17v5M9 3h6l-1 6 3 3v2H7v-2l3-3z"/>',
  drag: '<circle cx="9" cy="6" r="1"/><circle cx="15" cy="6" r="1"/><circle cx="9" cy="12" r="1"/><circle cx="15" cy="12" r="1"/><circle cx="9" cy="18" r="1"/><circle cx="15" cy="18" r="1"/>',
  expand: '<path d="M8 3H3v5M16 3h5v5M8 21H3v-5M16 21h5v-5"/>',
  trendup: '<path d="M3 17l6-6 4 4 8-8M21 7v5M21 7h-5"/>',
  trenddown: '<path d="M3 7l6 6 4-4 8 8M21 17v-5M21 17h-5"/>',
  info: '<circle cx="12" cy="12" r="8"/><path d="M12 11v5M12 8h.01"/>',
  alert: '<path d="M12 3l9 16H3z"/><path d="M12 10v4M12 17h.01"/>',
  link: '<path d="M9 15l6-6M10 6l1-1a4 4 0 0 1 6 6l-1 1M14 18l-1 1a4 4 0 0 1-6-6l1-1"/>',
  filter: '<path d="M3 5h18l-7 8v6l-4-2v-4z"/>',
  funnel: '<path d="M3 4h18l-7 9v6l-4 2v-8z"/>',
  database:
    '<ellipse cx="12" cy="6" rx="8" ry="3"/><path d="M4 6v12c0 1.7 3.6 3 8 3s8-1.3 8-3V6M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3"/>',
  layers: '<path d="M12 3l9 5-9 5-9-5z"/><path d="M3 13l9 5 9-5M3 16.5l9 5 9-5"/>',
  sort: '<path d="M7 4v16M7 20l-3-3M7 20l3-3M17 20V4M17 4l-3 3M17 4l3 3"/>',
  refresh:
    '<path d="M4 12a8 8 0 0 1 14-5l2 2M20 12a8 8 0 0 1-14 5l-2-2"/><path d="M20 4v5h-5M4 20v-5h5"/>',
  external:
    '<path d="M14 5h5v5M19 5l-8 8M12 5H6a2 2 0 0 0-2 2v11a2 2 0 0 0 2 2h11a2 2 0 0 0 2-2v-6"/>',
  globe:
    '<circle cx="12" cy="12" r="8"/><path d="M4 12h16M12 4c2.5 2.5 2.5 13 0 16M12 4c-2.5 2.5-2.5 13 0 16"/>',
  user: '<circle cx="12" cy="8" r="3.5"/><path d="M5 20c1-4 4-5.5 7-5.5s6 1.5 7 5.5"/>',
  fingerprint:
    '<path d="M12 11a2 2 0 0 1 2 2c0 3-.5 5-1 6.5M9 8.5A5 5 0 0 1 17 13c0 2-.3 3.5-.7 5M6 13a6 6 0 0 1 1.5-4M12 4a9 9 0 0 1 9 9"/>',
  beaker:
    '<path d="M9 3h6M10 3v6l-5 9a2 2 0 0 0 2 3h10a2 2 0 0 0 2-3l-5-9V3"/><path d="M7 15h10"/>',

  /* kinds */
  event: '<circle cx="12" cy="12" r="7"/><circle cx="12" cy="12" r="2.5"/>',
  page: '<path d="M6 3h8l4 4v14H6z"/><path d="M14 3v4h4M9 12h6M9 16h6"/>',
  identify: '<circle cx="12" cy="8" r="3.5"/><path d="M5 20c1-4 4-5.5 7-5.5s6 1.5 7 5.5"/>',
  alias: '<circle cx="8" cy="9" r="3"/><circle cx="16" cy="9" r="3"/><path d="M11 9h2"/>',
  group:
    '<circle cx="9" cy="9" r="3"/><circle cx="16.5" cy="10" r="2.5"/><path d="M3.5 19c.6-3 3-4.5 5.5-4.5s4.9 1.5 5.5 4.5M16.5 14.5c2 .2 3.5 1.6 4 4"/>',
  log: '<path d="M4 6h16M4 10h16M4 14h10M4 18h13"/>',
  metric: '<path d="M4 20V10M10 20V4M16 20v-8M22 20H2"/>',
  span: '<path d="M3 8h12M8 8v8M8 16h13"/><circle cx="3" cy="8" r="1.4"/><circle cx="8" cy="16" r="1.4"/>',
  raw: '<path d="M8 6l-4 6 4 6M16 6l4 6-4 6M14 4l-4 16"/>',

  /* categories */
  perf: '<circle cx="12" cy="13" r="8"/><path d="M12 13l4-4M12 5V3M5 6l1 1M19 6l-1 1"/>',
  nav: '<circle cx="12" cy="12" r="8"/><path d="M15 9l-2.5 5.5L7 17l2.5-5.5z"/>',
  life: '<path d="M12 3v4M12 17v4M3 12h4M17 12h4"/><circle cx="12" cy="12" r="4"/>',
  err: '<circle cx="12" cy="12" r="8"/><path d="M9 9l6 6M15 9l-6 6"/>',
  product: '<path d="M4 7l8-4 8 4-8 4z"/><path d="M4 7v10l8 4 8-4V7"/>',
  auth: '<rect x="5" y="11" width="14" height="9" rx="2"/><path d="M8 11V8a4 4 0 0 1 8 0v3"/>',
  system:
    '<rect x="5" y="5" width="14" height="14" rx="2"/><path d="M9 9h6v6H9zM9 2v3M15 2v3M9 19v3M15 19v3M2 9h3M2 15h3M19 9h3M19 15h3"/>',

  /* sources */
  own: '<path d="M4 12l8-8 8 8M6 10v9h12v-9"/>',
  dot: '<circle cx="12" cy="12" r="5"/>',

  /* misc glyphs */
  empty: '<circle cx="11" cy="11" r="7"/><path d="M16 16l5 5M8 11h6"/>',
  spark: '<path d="M12 3v5M12 16v5M3 12h5M16 12h5M6 6l3 3M18 6l-3 3M6 18l3-3M18 18l-3-3"/>',
  retention: '<path d="M4 19V9M9 19V5M14 19v-7M19 19v-3"/>',
  branch:
    '<circle cx="6" cy="6" r="2.5"/><circle cx="6" cy="18" r="2.5"/><circle cx="18" cy="9" r="2.5"/><path d="M6 8.5v7M8.5 6.5c5 0 7 .5 7 2.5"/>',
};

export type IconProps = {
  name: string;
  size?: number;
  sw?: number;
  className?: string;
  style?: CSSProperties;
};

export function Icon({ name, size = 16, sw = 2, className, style }: IconProps) {
  const d = I_PATHS[name] || I_PATHS.dot;
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      className={className}
      style={style}
      fill="none"
      stroke="currentColor"
      strokeWidth={sw}
      strokeLinecap="round"
      strokeLinejoin="round"
      dangerouslySetInnerHTML={{ __html: d }}
    />
  );
}

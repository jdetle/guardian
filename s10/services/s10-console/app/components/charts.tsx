/* ============================================================================
   s10 Console — hand-built SVG/CSS charts (the Ask fixed vocabulary):
   AreaChart, BarChart, StatBig, Heatmap, TreeChart, DataTable, Sparkline,
   plus Skeleton / Empty / Error / Truncated states.
   Ported from the design bundle's charts.jsx.
   ============================================================================ */
"use client";

import {
  Fragment,
  useCallback,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
  type RefObject,
} from "react";

import { Icon } from "@/app/components/Icon";
import { fmtHour, nf, nfShort } from "@/lib/enums";

export function useWidth(ref: RefObject<HTMLElement | null>): number {
  const [w, setW] = useState(640);
  useLayoutEffect(() => {
    if (!ref.current) return;
    const el = ref.current;
    const ro = new ResizeObserver((entries) => {
      const cw = entries[0].contentRect.width;
      if (cw > 0) setW(cw);
    });
    ro.observe(el);
    setW(el.clientWidth || 640);
    return () => ro.disconnect();
  }, [ref]);
  return w;
}

export type Series = { key: string; label: string; c: string };
export type Point = { t: number } & Record<string, number>;

/* ── Area / line chart (stacked multi-series) ───────────────────────────── */
export function AreaChart({
  data,
  series,
  visible,
  height = 240,
  mode = "area",
  xfmt = fmtHour,
  yShort = true,
}: {
  data: Point[];
  series: Series[];
  visible: Record<string, boolean>;
  height?: number;
  mode?: "area" | "line";
  xfmt?: (t: number) => string;
  yShort?: boolean;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const W = useWidth(ref);
  const [hi, setHi] = useState<number | null>(null);
  const padL = 44,
    padR = 12,
    padT = 14,
    padB = 26;
  const innerW = Math.max(10, W - padL - padR);
  const innerH = height - padT - padB;
  const vis = series.filter((s) => visible[s.key] !== false);

  const stacks = data.map((d) => {
    let acc = 0;
    const parts = vis.map((s) => {
      const v = d[s.key] || 0;
      const seg = { key: s.key, c: s.c, y0: acc, y1: acc + v, v };
      acc += v;
      return seg;
    });
    return { total: acc, parts, d };
  });
  const maxY = Math.max(1, ...stacks.map((s) => s.total)) * 1.12;
  const n = data.length;
  const x = (i: number) => padL + (n <= 1 ? innerW / 2 : (i / (n - 1)) * innerW);
  const y = (v: number) => padT + innerH - (v / maxY) * innerH;

  // Empty-data short-circuit: a hover that lands at an out-of-bounds index
  // would read `stacks[hi].parts` and crash. Render the empty state instead.
  if (n === 0) {
    return (
      <div ref={ref} className="chart-wrap" style={{ height }}>
        <EmptyState title="No data in this window" glyph="empty" />
      </div>
    );
  }

  const hover = hi != null ? stacks[hi] : null;

  const areaPath = (key: string) => {
    const top = stacks.map((s, i) => {
      const seg = s.parts.find((p) => p.key === key);
      return `${x(i)},${y(seg ? seg.y1 : 0)}`;
    });
    const bot = stacks
      .map((s, i) => {
        const seg = s.parts.find((p) => p.key === key);
        return `${x(i)},${y(seg ? seg.y0 : 0)}`;
      })
      .reverse();
    return `M${top.join("L")}L${bot.join("L")}Z`;
  };
  const linePath = (key: string) =>
    stacks
      .map((s, i) => {
        const seg = s.parts.find((p) => p.key === key);
        return `${i === 0 ? "M" : "L"}${x(i)},${y(seg ? seg.y1 : 0)}`;
      })
      .join("");

  const ticks = 4;
  const onMove = (e: React.MouseEvent) => {
    if (!ref.current || n === 0) return;
    const rect = ref.current.getBoundingClientRect();
    const px = e.clientX - rect.left;
    let idx = Math.round(((px - padL) / innerW) * (n - 1));
    idx = Math.max(0, Math.min(n - 1, idx));
    setHi(idx);
  };

  return (
    <div
      className="chart-wrap"
      ref={ref}
      style={{ height }}
      onMouseMove={onMove}
      onMouseLeave={() => setHi(null)}
    >
      <svg width={W} height={height} style={{ display: "block" }}>
        {Array.from({ length: ticks + 1 }, (_, i) => {
          const v = (maxY / ticks) * i;
          const yy = y(v);
          return (
            <g key={i}>
              <line
                className="grid-line"
                x1={padL}
                x2={W - padR}
                y1={yy}
                y2={yy}
                opacity={i === 0 ? 0.9 : 0.5}
              />
              <text className="axis-label" x={padL - 8} y={yy + 3} textAnchor="end">
                {yShort ? nfShort(Math.round(v)) : Math.round(v)}
              </text>
            </g>
          );
        })}
        {data.map((d, i) =>
          i % Math.ceil(n / 8) === 0 || i === n - 1 ? (
            <text key={i} className="axis-label" x={x(i)} y={height - 8} textAnchor="middle">
              {xfmt(d.t)}
            </text>
          ) : null,
        )}
        {vis.map((s) => (
          <g key={s.key}>
            {mode === "area" && <path d={areaPath(s.key)} fill={s.c} opacity={0.22} />}
            <path
              d={linePath(s.key)}
              fill="none"
              stroke={s.c}
              strokeWidth={mode === "area" ? 1.6 : 2.2}
              strokeLinejoin="round"
            />
          </g>
        ))}
        {hi != null && hover && data[hi] ? (
          <g>
            <line
              x1={x(hi)}
              x2={x(hi)}
              y1={padT}
              y2={padT + innerH}
              stroke="var(--ink)"
              strokeWidth="1"
              opacity="0.28"
            />
            {hover.parts.map((p) => (
              <circle
                key={p.key}
                cx={x(hi)}
                cy={y(p.y1)}
                r="3"
                fill={p.c}
                stroke="var(--paper)"
                strokeWidth="1.5"
              />
            ))}
          </g>
        ) : null}
      </svg>
      {hi != null && hover && data[hi] ? (
        <div
          className="chart-tip"
          style={{ left: Math.min(Math.max(x(hi), 80), W - 80), top: padT + 6 }}
        >
          <div className="tip-t">{xfmt(data[hi].t)}</div>
          {[...hover.parts].reverse().map((p) => {
            const s = series.find((ss) => ss.key === p.key);
            return (
              <div className="tip-row" key={p.key}>
                <span className="lg-dot" style={{ background: p.c }} />
                <span>{s?.label}</span>
                <span className="tip-v">{nf(p.v)}</span>
              </div>
            );
          })}
          <div
            className="tip-row"
            style={{ marginTop: 4, paddingTop: 4, borderTop: "1px solid var(--line)" }}
          >
            <span style={{ width: 8 }} />
            <span className="muted">total</span>
            <span className="tip-v">{nf(hover.total)}</span>
          </div>
        </div>
      ) : null}
    </div>
  );
}

export function Legend({
  series,
  visible,
  onToggle,
}: {
  series: Series[];
  visible: Record<string, boolean>;
  onToggle: (key: string) => void;
}) {
  return (
    <div className="legend">
      {series.map((s) => {
        const on = visible[s.key] !== false;
        return (
          <span
            key={s.key}
            className={"legend-item " + (on ? "on" : "off")}
            onClick={() => onToggle(s.key)}
          >
            <span className="lg-dot" style={{ background: s.c }} />
            {s.label}
          </span>
        );
      })}
    </div>
  );
}

export type BarDatum = { key: string; count: number; c?: string };

/** USD formatter, kept here so server components can request it via the `fmt`
 * token instead of passing a function across the RSC boundary (not allowed). */
function usdFmt(n: number): string {
  return `$${n.toFixed(n < 1 ? 4 : 2)}`;
}

export function BarChart({
  data,
  valueFmt,
  fmt = "num",
}: {
  data: BarDatum[];
  /** Client-component callers may pass a formatter directly. */
  valueFmt?: (n: number) => string;
  /** Server components pass a token instead (functions can't cross the boundary). */
  fmt?: "num" | "usd";
}) {
  const format = valueFmt ?? (fmt === "usd" ? usdFmt : nf);
  const max = Math.max(1, ...data.map((d) => d.count));
  return (
    <div className="bars" style={{ display: "flex", flexDirection: "column", gap: 7 }}>
      {data.map((d) => (
        <div className="bd-row" key={d.key} style={{ gridTemplateColumns: "130px 1fr 64px" }}>
          <div className="bd-label">
            {d.c ? <span className="chip-dot" style={{ background: d.c }} /> : null}
            <span>{d.key}</span>
          </div>
          <div className="bd-track">
            <span
              className="bd-fill"
              style={{ width: `${(d.count / max) * 100}%`, background: d.c || "var(--terracotta)" }}
            />
          </div>
          <div className="bd-count">{format(d.count)}</div>
        </div>
      ))}
    </div>
  );
}

export function StatBig({
  value,
  unit,
  delta,
  label,
  sub,
}: {
  value: number | string;
  unit?: string;
  delta?: number | null;
  label?: ReactNode;
  sub?: ReactNode;
}) {
  return (
    <div style={{ padding: "20px 4px", textAlign: "center" }}>
      {label ? (
        <div className="stat-label" style={{ justifyContent: "center", marginBottom: 8 }}>
          {label}
        </div>
      ) : null}
      <div
        style={{
          fontFamily: "var(--font-display)",
          fontWeight: 650,
          fontSize: 56,
          letterSpacing: "-0.03em",
          lineHeight: 1,
        }}
      >
        {nf(value)}
        {unit ? (
          <span style={{ fontSize: 26, color: "var(--muted-ink)", marginLeft: 4 }}>{unit}</span>
        ) : null}
      </div>
      {delta != null ? (
        <div
          className={"stat-sub " + (delta >= 0 ? "delta-up" : "delta-down")}
          style={{ justifyContent: "center", marginTop: 12, fontSize: 13 }}
        >
          <Icon name={delta >= 0 ? "trendup" : "trenddown"} size={15} /> {delta >= 0 ? "+" : ""}
          {delta}% vs previous window
        </div>
      ) : null}
      {sub ? (
        <div className="muted" style={{ marginTop: 6, fontSize: 12 }}>
          {sub}
        </div>
      ) : null}
    </div>
  );
}

export function Heatmap({
  data,
}: {
  data: { rows: string[]; cols: string[]; values: (number|null)[][] };
}) {
  const { rows, cols, values } = data;
  const flat = values.flat().filter((v):v is number=>v!=null);
  const max = Math.max(1, ...flat);
  const [hover, setHover] = useState<string | null>(null);
  const color = (v: number) =>
    `color-mix(in oklch, var(--c-clay) ${Math.round((v / max) * 86) + 6}%, var(--code-bg))`;
  return (
    <div style={{ overflowX: "auto" }}>
      <div
        className="heat"
        style={{ gridTemplateColumns: `120px repeat(${cols.length}, minmax(40px, 1fr))` }}
      >
        <div />
        {cols.map((c) => (
          <div key={c} className="heat-axis-x">
            {c}
          </div>
        ))}
        {rows.map((r, ri) => (
          <Fragment key={r}>
            <div className="heat-axis-y">{r}</div>
            {cols.map((c, ci) => {
              const v = values[ri][ci];
              if(v==null)return <div className="heat-cell muted" key={c} title="Incomplete period">—</div>;
              return (
                <div
                  key={c}
                  className="heat-cell"
                  style={{
                    background: color(v),
                    color: v / max > 0.5 ? "var(--ink)" : "var(--muted-ink)",
                  }}
                  onMouseEnter={() => setHover(`${r} × ${c}: ${nf(v)}`)}
                  onMouseLeave={() => setHover(null)}
                  title={`${r} × ${c}: ${nf(v)}`}
                >
                  {nfShort(v)}
                </div>
              );
            })}
          </Fragment>
        ))}
      </div>
      <div className="muted" style={{ fontSize: 11, marginTop: 9, height: 14 }}>
        {hover || "rows × columns · color encodes count"}
      </div>
    </div>
  );
}

export type TreeNode = { key: string; count: number; c?: string; children?: TreeNode[] };

export function TreeChart({ data }: { data: TreeNode[] }) {
  const [open, setOpen] = useState<Record<string, boolean>>(() =>
    Object.fromEntries(data.map((d) => [d.key, true])),
  );
  const max = Math.max(1, ...data.map((d) => d.count));
  return (
    <div className="tree">
      {data.map((node) => {
        const isOpen = open[node.key];
        const cmax = Math.max(1, ...(node.children || []).map((c) => c.count));
        return (
          <div className="tree-node" key={node.key}>
            <div
              className="tree-row"
              onClick={() => setOpen((o) => ({ ...o, [node.key]: !o[node.key] }))}
            >
              <span className="tree-tw">
                <Icon
                  name="chevron"
                  size={12}
                  style={{
                    transform: isOpen ? "rotate(90deg)" : "none",
                    transition: "transform 120ms",
                  }}
                />
              </span>
              <span className="chip-dot" style={{ background: node.c }} />
              <span style={{ color: "var(--ink)", minWidth: 90 }}>{node.key}</span>
              <span
                className="tree-bar-mini"
                style={{ width: `${(node.count / max) * 160 + 6}px`, background: node.c, opacity: 0.7 }}
              />
              <span className="muted" style={{ marginLeft: "auto" }}>
                {nf(node.count)}
              </span>
            </div>
            {isOpen &&
              (node.children || []).map((c) => (
                <div className="tree-row" key={c.key} style={{ paddingLeft: 34 }}>
                  <span style={{ color: "var(--muted-ink)", minWidth: 96 }}>{c.key}</span>
                  <span
                    className="tree-bar-mini"
                    style={{ width: `${(c.count / cmax) * 130 + 4}px`, background: node.c, opacity: 0.4 }}
                  />
                  <span className="muted" style={{ marginLeft: "auto" }}>
                    {nf(c.count)}
                  </span>
                </div>
              ))}
          </div>
        );
      })}
    </div>
  );
}

export function DataTable({ data }: { data: { cols: string[]; rows: (string | number)[][] } }) {
  const { cols, rows } = data;
  return (
    <div style={{ overflowX: "auto" }}>
      <table className="tbl">
        <thead>
          <tr>
            {cols.map((c) => (
              <th key={c}>{c}</th>
            ))}
          </tr>
        </thead>
        <tbody>
          {rows.map((r, i) => (
            <tr key={i} style={{ cursor: "default" }}>
              {r.map((cell, j) => (
                <td key={j} className={j === 0 ? "" : j >= cols.length - 2 ? "mono" : ""}>
                  {cell}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

export function Sparkline({
  points,
  w = 96,
  h = 24,
  c = "var(--olive)",
}: {
  points: number[];
  w?: number;
  h?: number;
  c?: string;
}) {
  const max = Math.max(1, ...points),
    min = Math.min(...points);
  const rng = max - min || 1;
  const step = w / (points.length - 1);
  const path = points
    .map(
      (p, i) =>
        `${i === 0 ? "M" : "L"}${(i * step).toFixed(1)},${(h - ((p - min) / rng) * (h - 4) - 2).toFixed(1)}`,
    )
    .join("");
  return (
    <svg
      className="spark"
      width={w}
      height={h}
      viewBox={`0 0 ${w} ${h}`}
      preserveAspectRatio="none"
    >
      <path
        d={path}
        fill="none"
        stroke={c}
        strokeWidth="1.5"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <circle
        cx={w.toFixed(1)}
        cy={(h - ((points[points.length - 1] - min) / rng) * (h - 4) - 2).toFixed(1)}
        r="2"
        fill={c}
      />
    </svg>
  );
}

/* ── States ─────────────────────────────────────────────────────────────── */
export function SkeletonChart({ height = 240 }: { height?: number }) {
  return (
    <div
      style={{
        height,
        display: "flex",
        flexDirection: "column",
        justifyContent: "flex-end",
        gap: 8,
        padding: "10px 4px",
      }}
    >
      <div className="skel" style={{ height: 12, width: "30%", marginBottom: "auto" }} />
      <div style={{ display: "flex", alignItems: "flex-end", gap: 6, height: "70%" }}>
        {[58, 72, 45, 88, 64, 92, 70, 80, 52, 76, 60, 84].map((hh, i) => (
          <div key={i} className="skel" style={{ flex: 1, height: `${hh}%`, animationDelay: `${i * 60}ms` }} />
        ))}
      </div>
    </div>
  );
}

export function SkeletonRows({ n = 6 }: { n?: number }) {
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 8, padding: 4 }}>
      {Array.from({ length: n }, (_, i) => (
        <div
          key={i}
          className="skel"
          style={{ height: 30, animationDelay: `${i * 70}ms`, opacity: 1 - i * 0.07 }}
        />
      ))}
    </div>
  );
}

export function EmptyState({
  title = "No data in this window",
  hint,
  glyph = "empty",
  action,
}: {
  title?: string;
  hint?: ReactNode;
  glyph?: string;
  action?: ReactNode;
}) {
  return (
    <div className="empty">
      <span className="e-glyph">
        <Icon name={glyph} size={30} sw={1.6} />
      </span>
      <div className="e-title">{title}</div>
      {hint ? <div style={{ maxWidth: 320 }}>{hint}</div> : null}
      {action}
    </div>
  );
}

export function ErrorState({
  title = "Could not reach s10-query",
  message,
  onRetry,
}: {
  title?: string;
  message?: string;
  onRetry?: () => void;
}) {
  return (
    <div className="errstate">
      <span className="e-glyph">
        <Icon name="alert" size={28} sw={1.8} />
      </span>
      <div className="e-title">{title}</div>
      {message ? (
        <div className="mono" style={{ fontSize: 11.5, maxWidth: 420, color: "var(--muted-ink)" }}>
          {message}
        </div>
      ) : null}
      {onRetry ? (
        <button className="ctl" style={{ marginTop: 4 }} onClick={onRetry}>
          <Icon name="refresh" size={13} /> Retry
        </button>
      ) : null}
    </div>
  );
}

export function TruncatedBanner({ children }: { children: ReactNode }) {
  return (
    <div className="banner-trunc">
      <Icon name="alert" size={15} />
      <span>{children}</span>
    </div>
  );
}

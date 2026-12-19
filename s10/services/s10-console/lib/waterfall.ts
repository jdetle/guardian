import type { TraceNode } from "./s10";

type Timing = { label: string; left?: number; width?: number };

export function waterfall(nodes: TraceNode[]): Timing[] {
  // A short span can be only a few million nanoseconds long. Infer legacy
  // epoch nanoseconds from the absolute timestamps, never from the duration.
  const ms = (value: number) => value >= 1e17 ? value / 1e6 : value;
  let first = Infinity;
  let last = -Infinity;
  const intervals = nodes.map(({ start_time: start, end_time: end }) => {
    if (start == null || end == null || !Number.isFinite(start) || !Number.isFinite(end)) {
      return "Timing unavailable";
    }
    if ((start >= 1e17) !== (end >= 1e17)) return "Inconsistent units";
    if (end < start) return "Clock skew · end before start";
    first = Math.min(first, ms(start));
    last = Math.max(last, ms(end));
    return { start: ms(start), end: ms(end) };
  });
  // Native and decoded OTLP spans use milliseconds. Mixing relative time
  // with modern Unix time gives no common origin for the waterfall.
  const mixedClocks = first < 1e11 && last >= 1e11;
  const range = last - first || 1;
  const display = (ms: number) => Number(ms.toFixed(3));
  return intervals.map(interval => {
    if (typeof interval === "string") return { label: interval };
    const offset = interval.start - first;
    const duration = interval.end - interval.start;
    if (mixedClocks) return { label: `${display(duration)} ms · mixed clocks` };
    return {
      label: `+${display(offset)} ms · ${display(duration)} ms`,
      left: 100 * offset / range,
      width: 100 * duration / range,
    };
  });
}

import { expect, test } from "bun:test";
import { waterfall } from "./waterfall";

const span = (start_time: number, end_time?: number) =>
  ({ start_time, end_time, kind: "span", ingested_at_ms: 0 });

test("overlaps share a scale regardless of arrival order", () => {
  const [child, root, missing, skew] = waterfall([span(125, 175), span(100, 200), span(1), span(999, 0)]);
  expect(child).toEqual({ left: 25, width: 50, label: "+25 ms · 50 ms" });
  expect(root.width).toBe(100);
  expect(missing).toEqual({ label: "Timing unavailable" });
  expect(skew.label).toContain("Clock skew");
});

test("normalize epoch ns and avoid dividing by zero for instant spans", () => {
  const start = 1_700_000_000_000_000_000;
  expect(waterfall([span(start, start + 50_000_000)])[0].label).toBe("+0 ms · 50 ms");
  expect(waterfall([span(2, 2)])[0]).toMatchObject({ left: 0, width: 0 });
  expect(waterfall([span(2, start)])[0].label).toBe("Inconsistent units");
  expect(waterfall([])).toEqual([]);
});

test("mixed relative and epoch clocks show durations without misleading bars", () => {
  const rows = waterfall([span(0, 10), span(1_700_000_000_000, 1_700_000_000_020)]);
  expect(rows).toEqual([{ label: "10 ms · mixed clocks" }, { label: "20 ms · mixed clocks" }]);
});

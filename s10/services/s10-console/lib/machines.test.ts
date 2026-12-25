import { expect, test } from "bun:test";
import { machines } from "./machines";

const row = (key: string, sum: number, count = 1) => ({ key, sum, count, avg: sum / count });
test("machine identity and observed seconds determine pressure, not position or CPU", () => {
  const rows = machines([row("a", 90), row("b", 10)], [row("b", 120), row("a", 60)],
    [row("a", 0), row("b", 60)], [row("a", 0), row("b", 30)]);
  expect(rows[0]).toEqual({ name: "b", cpu: 10, pressure: { idle: 0.5, critical: 0.25, seconds: 120 } });
});
test("incomplete or inconsistent data never presents a machine as clear", () => {
  for (const time of [[], [row("m", 0)], [row("m", 60, 2)], [row("m", 5)]]) {
    expect(machines([row("m", 10)], time, [row("m", 5)], [row("m", 2)])[0].pressure).toBeNull();
  }
});

import { expect, test } from "bun:test";
import { journey, points, trackerCoverage, coveragePct, goalRate } from "./journeys";
import type { FunnelResult } from "./s10";

const sample = (...counts: number[]): FunnelResult => ({
  windowHours: 24,
  steps: counts.map((count, i) => ({ name: String(i), count, pct_of_prev: 0, pct_of_start: 0 })),
});
test("loss uses the previous step as denominator and ranks by count", () => {
  expect(journey(sample(120, 46, 23)).loss).toEqual({ from: "0", to: "1", count: 74, rate: 74 / 120 });
  expect(journey(sample(1, 1)).loss).toBeUndefined();
  expect(journey(sample(0, 0)).rate).toBeUndefined();
  expect(journey(sample(10, 0)).rate).toBe(0);
  expect(points(0.5, 0.25)).toBe("+25.0 pp");
  expect(points(0.1)).toBe("—");
});
test("coverage and session goal rates never manufacture missing denominators", () => {
  const r = { pages: 10000, navigation: 0, identified: 2, goals: 3, converted: 2, sessions: 5 };
  expect(coveragePct(r)).toBe("<0.1%");
  expect(coveragePct({ ...r, identified: 0 })).toBe("0%");
  expect(goalRate(r)).toBeUndefined();
  expect(goalRate({ ...r, sessionGoals: 2 })).toBeUndefined();
  expect(goalRate({ ...r, sessionGoals: 3 })).toBe(0.4);
  expect(goalRate({ ...r, goals: 0, converted: 0 })).toBe(0);
  expect(goalRate({ ...r, sessions: 0 })).toBeUndefined();
});

test("current coverage does not impute IDs for historical pages", () => {
  const r = { pages: 171, identified: 3, navigation: 0, currentPages: 3, currentIdentified: 3 };
  expect(coveragePct(r)).toBe("1.8%");
  expect(trackerCoverage(r)).toBe("100% of 3 new views");
  expect(trackerCoverage({ ...r, currentPages: 0, currentIdentified: 0 })).toBe("No new views");
  expect(trackerCoverage({ ...r, pages: 3 })).toBeUndefined();
});

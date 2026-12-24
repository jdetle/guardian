import { expect, test } from "bun:test";
import { reviewSteps, reviewAdvice } from "./jacquard";
import { defaults } from "./sites";

const report = (...counts: number[]) => ({
  windowHours: 24,
  steps: counts.map((count, i) => ({ name: reviewSteps[i], count, pct_of_start: 0, pct_of_prev: 0 })),
});
test("Jacquard and the original tenant use the same evidence goal", () => {
  for (const tenant of ["jacquard", "lovelace"])
    expect(defaults.get(tenant)).toBe("review_evidence_opened");
  expect(defaults.get("rust-blog")).toBe("post_read");
});
test("missing data, no visitors and two different drop points stay distinct", () => {
  expect(reviewAdvice(null)).toContain("unavailable");
  expect(reviewAdvice(report(0, 0, 0))).toContain("No linked");
  expect(reviewAdvice(report(8, 2, 1))).toContain("before opening");
  expect(reviewAdvice(report(8, 7, 1))).toContain("after opening");
  expect(reviewAdvice(report(8, 8, 8))).toContain("Every linked");
});

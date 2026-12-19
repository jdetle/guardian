import { expect, test } from "bun:test";
import { releaseImpact } from "./release-impact";

const sample = {
  operations: 4, completed: 2, failed: 1, attempts: 5,
  measured_attempts: 2, estimated_attempts: 1, measured_cost_usd: 0.03,
  estimated_cost_usd: 0.002, known_cost_per_completed_usd: 0.016,
};

test("terminal failure excludes pending operations and reports partial spend", () => {
  expect(releaseImpact(sample)).toEqual({
    failure: "33.3% (1/3)", unresolved: 1, coverage: "3/5 priced",
    measured: "$0.03", estimated: "$0.002", perSuccess: "$0.016 (partial)",
  });
});

test("an unresolved operation with missing prices has no failure rate or unit cost", () => {
  expect(releaseImpact({ ...sample, operations: 1, completed: 0, failed: 0, attempts: 1,
    measured_attempts: 0, estimated_attempts: 0, known_cost_per_completed_usd: null,
  })).toEqual({ failure: "—", unresolved: 1, coverage: "0/1 priced", measured: "—", estimated: "—", perSuccess: "—" });
});

test("known free usage and very small charges remain distinct", () => {
  const impact = releaseImpact({ ...sample, measured_attempts: 4, measured_cost_usd: 0,
    estimated_cost_usd: 0.0000002, known_cost_per_completed_usd: 0.0000001 });
  expect(impact.measured).toBe("$0.00");
  expect(impact.perSuccess).toBe("<$0.000001");
});

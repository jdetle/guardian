import { expect, test } from "bun:test";
import { logFindings } from "./log-findings";

test("group causes by service without duplicating wrappers or counting informational events", () => {
  const cause = "migration 13 was previously applied but is missing in the resolved migrations";
  const rows = [
    cause, "Error: run Postgres migrations", cause, "Caused by:",
    "Error: Failed to find Server Action.", "The Server Reference ID did not match the expected format.",
    's10 {"name":"catalogue.growth.stalled"}', 's10 {"name":"catalogue.growth"}', "s10 {", "s10 null",
  ].map(message => ({ service: "one", message }));
  const results = logFindings([...rows, {service: "two", message: cause}]);
  expect(results.map(r => r.matches)).toEqual([2, 2, 1, 1]);
  expect(results[0].title).toContain("13");
  expect(results[3].service).toBe("two");
});

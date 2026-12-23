import { test, expect } from "bun:test";
import { excludedPages } from "./traffic";
test("only automation and bot pages contribute to the excluded automation count", () => {
  const counts = (pages: number) => ({pages, ids: 0, sessions: 0});
  expect(excludedPages(null)).toBe(0);
  expect(excludedPages({likely:counts(11), unknown:counts(7), bot:counts(1), automation:counts(2),
    suspected:counts(10), replay:counts(5000), test:counts(3)})).toBe(13);
});

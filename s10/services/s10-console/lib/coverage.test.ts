import { expect, test } from "bun:test";
import { coverage, status, DAY } from "./coverage";

test("20,000 windows flag disappearing coverage without implying zero visitors", () => {
  for (let i = 0; i < 20000; i++) {
    const window = { tenant: "app", from_ms: i * DAY, to_ms: (i+1)*DAY };
    const count = i % 20;
    const sample = { meta: {...window, truncated:false}, data:{dimension:"kind",rows:[{key:"event", count}]} };
    expect(status(coverage(sample, window).get("event"), 20)).toBe(count < 10 ? "Check delivery or volume" : "Receiving");
    for (const change of [{tenant:"other"}, {from_ms:-1}, {truncated:true}]) {
      expect(() => coverage({...sample, meta:{...sample.meta,...change}}, window)).toThrow();
    }
  }
  expect(status(undefined, 99)).toBe("Unavailable");
  expect(status(0)).toBe("Insufficient evidence");
});

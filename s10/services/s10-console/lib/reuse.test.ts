import { test, expect } from "bun:test";
import { preview, readAudit } from "./reuse";

const fixture = {eligible:100, hits:20, misses:80, priced_micros:800000, avoided_micros:160000};
const load = (row: unknown) => readAudit(JSON.stringify({diagnostics:{}, operations:{faq:row}}));

test("reconcile a thousand operations and charge overhead once", () => {
  const operations = Object.fromEntries(Array.from({length:1000}, (_,i) => ["op"+i,fixture]));
  const audit = readAudit(JSON.stringify({diagnostics:{conflicting:2,compatible:7},operations}));
  expect(audit.rejected).toBe(2);
  for (let lookup=0;lookup<500;lookup++) {
    expect(preview(audit,lookup,20000000)?.net).toBe(140000000-lookup*100000);
  }
});
test("unpriced opportunities are separate and impossible bills fail closed", () => {
  const row = {eligible:1,hits:1,unpriced_hits:1,unpriced:1};
  expect(preview(load(row),10,5)?.unknown).toBe(1);
  expect(preview(load(row),10,5)?.net).toBe(-15);
  expect(preview(load(fixture),Number.MAX_SAFE_INTEGER,0)).toBeNull();
  for (const change of [{eligible:1},{unpriced:101},{hits:-2},{priced_micros:0},{hits:20.5}]) {
    expect(() => load({...fixture,...change})).toThrow();
  }
});

import { test, expect } from "bun:test";
import { localLoginAllowed } from "./local-auth";

test("local operator requires explicit mode and the full generated token", () => {
  const key = "a".repeat(64);
  expect(localLoginAllowed(key,key,"local")).toBe(true);
  expect(localLoginAllowed(key,key,undefined)).toBe(false);
  for (const value of [null,undefined,1,{}, "", "test", "A".repeat(64), key+"\n"]) {
    expect(localLoginAllowed(value,key,"local")).toBe(false);
  }
  for (let i=0;i<10000;i++) {
    const other = i.toString(16).padStart(64,"0");
    expect(localLoginAllowed(other,key,"local")).toBe(false);
  }
});

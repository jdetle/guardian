/* ============================================================================
   Tests for lib/enums.ts — the scope/URL-param parser is a trust boundary:
   role and window come straight off the query string, so resolveScope must
   sanitize every hostile value down to a safe default rather than forward it
   to the act-as layer.

   Run: `bun test lib/enums.test.ts`
   ============================================================================ */
import { describe, expect, test } from "bun:test";

import {
  nfShort,
  resolveScope,
  tenantName,
  windowBucket,
  windowRange,
} from "@/lib/enums";

describe("resolveScope — sanitization", () => {
  test("valid params round-trip", () => {
    const s = resolveScope({ role: "viewer", tenant: "rust-blog", win: "7d" });
    expect(s.role).toBe("viewer");
    expect(s.tenant).toBe("rust-blog");
    expect(s.win).toBe("7d");
    expect(s.bucket).toBe("day"); // 7d > 48h
  });

  test("unknown role collapses to operator? NO — must NOT silently escalate beyond default", () => {
    // An attacker-supplied bogus role must fall back to the configured default
    // (operator is the console's own identity); the act-as layer still gates
    // what the server returns. The contract is: never accept an *unknown* role
    // string as if it were a real one.
    const s = resolveScope({ role: "superadmin" });
    expect(s.role).toBe("operator"); // default, not the injected string
  });

  test("injection-y role string is rejected", () => {
    const s = resolveScope({ role: "operator'); DROP--" });
    expect(s.role).toBe("operator");
  });

  test("missing params yield safe defaults (operator / all / 24h)", () => {
    const s = resolveScope({});
    expect(s).toMatchObject({ role: "operator", tenant: "all", win: "24h", bucket: "hour" });
  });

  test("unknown window falls back to 24h", () => {
    expect(resolveScope({ win: "9999y" }).win).toBe("24h");
  });

  test("array-valued params take the first element (Next can pass string[])", () => {
    const s = resolveScope({ role: ["viewer", "operator"], tenant: ["rust-blog"], win: ["1h"] });
    expect(s.role).toBe("viewer");
    expect(s.tenant).toBe("rust-blog");
    expect(s.win).toBe("1h");
  });

  test("fromMs/toMs form a coherent window", () => {
    const now = 1_000_000_000_000;
    const { fromMs, toMs } = windowRange("24h", now);
    expect(toMs).toBe(now);
    expect(toMs - fromMs).toBe(24 * 3_600_000);
  });
});

describe("windowBucket", () => {
  test("<=48h is hourly, >48h is daily", () => {
    expect(windowBucket("15m")).toBe("hour");
    expect(windowBucket("24h")).toBe("hour");
    expect(windowBucket("7d")).toBe("day");
    expect(windowBucket("30d")).toBe("day");
  });
});

describe("tenantName", () => {
  test("rust-blog surfaces as jdetle.com; all → All tenants; unknown → id", () => {
    expect(tenantName("rust-blog")).toBe("jdetle.com");
    expect(tenantName("all")).toBe("All tenants");
    expect(tenantName("mystery-tenant")).toBe("mystery-tenant");
  });
});

describe("nfShort", () => {
  test("compact number formatting", () => {
    expect(nfShort(950)).toBe("950");
    expect(nfShort(1500)).toBe("1.5k");
    expect(nfShort(12_000)).toBe("12k");
    expect(nfShort(2_500_000)).toBe("2.5M");
  });
});

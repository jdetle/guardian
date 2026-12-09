/* ============================================================================
   Tests for lib/issue-grouping.ts — the console-side port of the ingest
   fingerprinter. The first block mirrors the unit tests in
   services/s10/s10-core/src/fingerprint.rs one-for-one: if either side's
   normalization changes, the mirrored expectations diverge and grouping
   between old (console-derived) and new (server-filled) fingerprints breaks.

   Run: `bun test lib/issue-grouping.test.ts`
   ============================================================================ */
import { describe, expect, test } from "bun:test";

import {
  computeFingerprint,
  deriveFingerprint,
  issueGroupKey,
  normalizeTemplate,
} from "@/lib/issue-grouping";

describe("computeFingerprint — mirrors fingerprint.rs", () => {
  test("same crash with different ids collapses", () => {
    const a = computeFingerprint(
      "TypeError: cannot read user 12345",
      "at loadUser (app.js:120:9)\nat main (app.js:30:1)",
    );
    const b = computeFingerprint(
      "TypeError: cannot read user 99999",
      "at loadUser (app.js:999:1)\nat main (app.js:31:7)",
    );
    expect(a).toBe(b);
    expect(a).toHaveLength(16);
    expect(a).toMatch(/^[0-9a-f]{16}$/);
  });

  test("different messages differ", () => {
    const a = computeFingerprint("TypeError: x is undefined");
    const b = computeFingerprint("ReferenceError: y is not defined");
    expect(a).not.toBe(b);
  });

  test("hex addresses and uuids normalize", () => {
    const a = computeFingerprint("panic at 0xdeadbeef for 550e8400-e29b-41d4-a716-446655440000");
    const b = computeFingerprint("panic at 0xcafebabe for 123e4567-e89b-12d3-a456-426614174000");
    expect(a).toBe(b);
  });

  test("only top frames participate", () => {
    const head =
      "at a (x.rs:1:1)\nat b (x.rs:2:2)\nat c (x.rs:3:3)\nat d (x.rs:4:4)\nat e (x.rs:5:5)";
    const a = computeFingerprint("boom", `${head}\nat tail1 (y.rs:9:9)`);
    const b = computeFingerprint("boom", `${head}\nat tail2 (z.rs:8:8)`);
    expect(a).toBe(b);
  });

  test("stackless and stacked crashes group separately", () => {
    const a = computeFingerprint("boom");
    const b = computeFingerprint("boom", "at a (x.rs:1:1)");
    expect(a).not.toBe(b);
  });

  test("bundler build hashes and host variants collapse across deploys", () => {
    // Safari-style frames are one whitespace token: the per-deploy chunk hash
    // and the www/bare-host variance must not split the issue.
    const a = computeFingerprint(
      "Resource failed to load: script https://www.clarity.ms/tag/vx6vutcs1m",
      "e@https://www.jdetle.com/_next/static/chunks/42mjphmh9am0s.js:31:470\nr@https://www.jdetle.com/_next/static/chunks/1igqn2ngw3ukl.js:7:5342",
    );
    const b = computeFingerprint(
      "Resource failed to load: script https://www.clarity.ms/tag/vx6vutcs1m",
      "e@https://jdetle.com/_next/static/chunks/0vdp2qkr-5heu.js:31:470\nr@https://jdetle.com/_next/static/chunks/3wws3yg9s16nw.js:7:5342",
    );
    expect(a).toBe(b);
  });

  test("V8 and JSC/Gecko stack dialects collapse to one issue", () => {
    // Chrome: `Error: <message>` preamble + `at fn (loc)` frames.
    const v8 = computeFingerprint(
      "Resource failed to load: script https://www.googletagmanager.com/gtag/js?id=G-ABC123",
      "Error: Resource failed to load: script https://www.googletagmanager.com/gtag/js?id=G-ABC123\nat e (https://jdetle.com/_next/static/chunks/42mjphmh9am0s.js:31:470)\nat r (https://jdetle.com/_next/static/chunks/1igqn2ngw3ukl.js:7:5342)",
    );
    // Safari/Firefox: bare `fn@loc` frames, no preamble.
    const jsc = computeFingerprint(
      "Resource failed to load: script https://www.googletagmanager.com/gtag/js?id=G-ABC123",
      "e@https://www.jdetle.com/_next/static/chunks/0vdp2qkr-5heu.js:31:470\nr@https://www.jdetle.com/_next/static/chunks/3wws3yg9s16nw.js:7:5342",
    );
    expect(v8).toBe(jsc);
  });

  test("frameless synthetic stacks still participate in the hash", () => {
    const a = computeFingerprint("s10 canary — startup probe", "s10 canary — startup probe");
    const b = computeFingerprint("s10 canary — startup probe");
    expect(a).not.toBe(b);
  });

  test("pinned cross-language vectors — must equal fingerprint.rs exactly", () => {
    // The canary value is also what the deployed ingest stored in live
    // envelopes (bug.fingerprint) — it anchors old-algorithm compatibility.
    // If either pin breaks here or in fingerprint.rs, the two implementations
    // have drifted and console grouping will split from server grouping.
    expect(computeFingerprint("s10 canary — startup probe", "s10 canary — startup probe")).toBe(
      "e60be9f605a28537",
    );
    const msg =
      "Resource failed to load: script https://www.googletagmanager.com/gtag/js?id=G-ABC123";
    const v8 = [
      `Error: ${msg}`,
      "at e (https://jdetle.com/_next/static/chunks/42mjphmh9am0s.js:31:470)",
      "at r (https://jdetle.com/_next/static/chunks/1igqn2ngw3ukl.js:7:5342)",
    ].join("\n");
    expect(computeFingerprint(msg, v8)).toBe("285ee80bdaf21634");
  });

  test("different resources stay distinct issues", () => {
    const stack = "e@https://jdetle.com/_next/static/chunks/0vdp2qkr-5heu.js:31:470";
    const a = computeFingerprint(
      "Resource failed to load: script https://www.clarity.ms/tag/vx6vutcs1m",
      stack,
    );
    const b = computeFingerprint(
      "Resource failed to load: script https://plausible.io/js/pa-HRDk6uSQvdeP6j3mL0toe.js",
      stack,
    );
    expect(a).not.toBe(b);
  });
});

describe("normalizeTemplate", () => {
  test("digit runs mask, words survive", () => {
    expect(normalizeTemplate("Failed to fetch /api/orders?page=3&size=50")).toBe(
      normalizeTemplate("Failed to fetch /api/orders?page=7&size=25"),
    );
  });

  test("ulid-like and long-hex tokens become <id>", () => {
    expect(normalizeTemplate("session 01HZX3V9K8TESTTESTTESTTEST expired")).toBe(
      "session <id> expired",
    );
    expect(normalizeTemplate("token deadbeefdeadbeef rejected")).toBe("token <id> rejected");
  });

  test("line:col positions collapse without merging files", () => {
    expect(normalizeTemplate("at load (app.js:120:9)")).toBe("at load (app.js:#:#)");
    expect(normalizeTemplate("at load (app.js:120:9)")).not.toBe(
      normalizeTemplate("at load (other.js:120:9)"),
    );
  });

  test("url origins drop, paths and id-like path segments mask", () => {
    expect(
      normalizeTemplate("e@https://www.jdetle.com/_next/static/chunks/42mjphmh9am0s.js:31:470"),
    ).toBe("e@/_next/static/chunks/<id>.js:#:#");
    // A bare origin with no path still leaves a marker.
    expect(normalizeTemplate("ping https://example.com failed")).toBe("ping <url> failed");
  });
});

describe("deriveFingerprint — same inputs ensure_fingerprint reads", () => {
  test("uses envelope name plus bug.stack", () => {
    const fp = deriveFingerprint({
      name: "boom",
      bug: { stack: "at a (x.rs:1:1)" },
    });
    expect(fp).toBe(computeFingerprint("boom", "at a (x.rs:1:1)"));
  });

  test("falls back to string body, then to the (no message) sentinel", () => {
    expect(deriveFingerprint({ name: "  ", body: "kaboom" })).toBe(computeFingerprint("kaboom"));
    expect(deriveFingerprint({})).toBe(computeFingerprint("(no message)"));
  });
});

describe("issueGroupKey", () => {
  test("same fingerprint in different tenants never merges", () => {
    expect(issueGroupKey("rust-blog", "abc123")).not.toBe(issueGroupKey("other", "abc123"));
  });

  test("same tenant + fingerprint is one issue", () => {
    expect(issueGroupKey("rust-blog", "abc123")).toBe(issueGroupKey("rust-blog", "abc123"));
  });
});

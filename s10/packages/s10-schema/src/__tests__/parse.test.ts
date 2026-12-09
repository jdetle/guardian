/**
 * Phase 0.A — Schema parse/roundtrip acceptance tests (A8–A10, TypeScript)
 *
 * These tests are written BEFORE @s10/schema exists.
 * They will fail to import until Phase 1 (feat/s10-schema) ships the package.
 * When Phase 1 merges, `bun test packages/s10-schema` must pass A8–A10.
 */

// This import will fail until Phase 1 ships.
import {
  parseEnvelope,
  buildEnvelope,
  SIGNAL_CATEGORIES,
  type SignalEnvelope,
} from "../index";

const validFixture: Record<string, unknown> = {
  schema_version: "s10/2",
  signal_id: "01HX0000000000000000000000",
  occurred_at: "2026-04-17T12:00:00Z",
  kind: "event",
  name: "signup_completed",
  resource: {
    service_name: "agentdds-webapp",
    environment: "production",
    sdk_name: "s10-web",
    sdk_version: "2.0.0",
    sdk_language: "typescript",
  },
  identity: {
    distinct_id: "user_42",
    session_id: "sess_xyz",
  },
  attributes: {
    plan: "pro",
  },
  measurements: {
    lcp_ms: 1200,
  },
};

// ── A8: parseEnvelope(validFixture) returns the envelope without throwing ────

test("A8: parseEnvelope returns envelope for valid input", () => {
  const result = parseEnvelope(validFixture);
  expect(result).toBeDefined();
  expect(result.kind).toBe("event");
  expect(result.signal_id).toBe("01HX0000000000000000000000");
  expect(result.schema_version).toBe("s10/2");
});

// ── A9: parseEnvelope({}) throws referencing "kind" ──────────────────────────

test("A9: parseEnvelope({}) throws mentioning 'kind'", () => {
  expect(() => parseEnvelope({})).toThrow(/kind/i);
});

// ── A9b: parseEnvelope with missing signal_id throws ─────────────────────────

test("A9b: parseEnvelope with missing signal_id throws", () => {
  const { signal_id: _, ...noId } = validFixture;
  expect(() => parseEnvelope(noId)).toThrow();
});

// ── A9c: parseEnvelope with missing occurred_at throws ───────────────────────

test("A9c: parseEnvelope with missing occurred_at throws", () => {
  const { occurred_at: _, ...noTs } = validFixture;
  expect(() => parseEnvelope(noTs)).toThrow();
});

// ── A10: buildEnvelope produces schema_version="s10/2" and a ULID signal_id ──

test("A10: buildEnvelope sets schema_version and generates ULID signal_id", () => {
  const env = buildEnvelope({ kind: "event", name: "signup" });

  expect(env.schema_version).toBe("s10/2");
  expect(env.signal_id).toBeDefined();

  // ULID: 26 chars, Crockford base32 alphabet
  expect(env.signal_id).toMatch(/^[0-9A-HJKMNP-TV-Z]{26}$/);

  expect(env.kind).toBe("event");
  expect(env.name).toBe("signup");

  // occurred_at is auto-set to now if not provided
  expect(env.occurred_at).toBeDefined();
  expect(() => new Date(env.occurred_at as string)).not.toThrow();
});

// ── A10b: All 10 kind variants accepted by buildEnvelope ─────────────────────

test("A10b: all 10 kind variants accepted by buildEnvelope", () => {
  const kinds = [
    "event",
    "identify",
    "alias",
    "group",
    "page",
    "log",
    "metric",
    "span",
    "bug",
    "raw",
  ] as const;

  for (const kind of kinds) {
    const env = buildEnvelope({ kind });
    expect(env.kind).toBe(kind);
  }
});

// ── A11: SIGNAL_CATEGORIES includes expected taxonomy values ─────────────────

test("A11: SIGNAL_CATEGORIES exports the expected taxonomy members", () => {
  expect(SIGNAL_CATEGORIES).toContain("performance");
  expect(SIGNAL_CATEGORIES).toContain("navigation");
  expect(SIGNAL_CATEGORIES).toContain("error");
  // Spot-check the full set is stable
  expect(SIGNAL_CATEGORIES).toHaveLength(7);
});

// ── A12: buildEnvelope preserves category field when supplied ─────────────────

test("A12: buildEnvelope preserves category when provided", () => {
  const env = buildEnvelope({ kind: "event", name: "web_vitals", category: "performance" });
  expect(env.category).toBe("performance");
});

test("A12b: buildEnvelope preserves category=navigation for page kind", () => {
  const env = buildEnvelope({ kind: "page", category: "navigation" });
  expect(env.category).toBe("navigation");
});

test("A12c: buildEnvelope preserves category=error for bug kind", () => {
  const env = buildEnvelope({ kind: "bug", category: "error" });
  expect(env.category).toBe("error");
});

// ── A13: parseEnvelope round-trips category field ────────────────────────────

test("A13: parseEnvelope round-trips category field", () => {
  const withCategory = { ...validFixture, category: "performance" };
  const result = parseEnvelope(withCategory);
  expect(result.category).toBe("performance");
});

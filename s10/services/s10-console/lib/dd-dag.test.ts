import { describe, expect, test } from "bun:test";

import {
  DD_KINDS,
  DD_KIND_COLORS,
  dagLayers,
  dagStats,
  dagToSankey,
  ddKindColorScheme,
  leafCounts,
  parseDdDag,
  sankeyKindScheme,
} from "@/lib/dd-dag";
import { DD_SAMPLE } from "@/lib/dd-sample";

const mini = (nodes: object[]) =>
  JSON.stringify({ schema_version: "1.0.0", root_id: "n0", nodes });

const N = (id: string, parents: string[], kind = "Action", label = `node ${id}`) => ({
  id,
  kind,
  label,
  parents,
});

describe("parseDdDag", () => {
  test("accepts the dd skill's worked example", () => {
    const r = parseDdDag(DD_SAMPLE);
    expect(r.ok).toBe(true);
    if (r.ok) {
      expect(r.dag.nodes).toHaveLength(8);
      expect(r.dag.tier).toBe("Overloaded");
      expect(r.dag.root_id).toBe("n0");
    }
  });

  test.each([
    ["not json", "{nope", /Not valid JSON/],
    ["missing root_id", JSON.stringify({ schema_version: "1", nodes: [N("n0", [])] }), /root_id/],
    ["empty nodes", mini([]), /non-empty/],
    ["duplicate id", mini([N("n0", []), N("n0", ["n0"])]), /Duplicate/],
    ["unknown kind", mini([{ ...N("n0", []), kind: "Vibes" }]), /unknown kind/],
    ["unknown parent", mini([N("n0", []), N("n1", ["nope"])]), /unknown parent/],
    ["self parent", mini([N("n0", []), N("n1", ["n1"])]), /itself/],
    ["two roots", mini([N("n0", []), N("n1", [])]), /exactly one parentless/],
  ])("rejects %s", (_name, text, message) => {
    const r = parseDdDag(text);
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error).toMatch(message);
  });

  test("rejects a cycle below the root", () => {
    // n1 and n2 point at each other — parentless root exists, so only the
    // Kahn pass can catch it.
    const r = parseDdDag(
      mini([N("n0", []), N("n1", ["n0", "n2"]), N("n2", ["n1"])])
    );
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error).toMatch(/cycle/);
  });
});

describe("layers + weights on the sample", () => {
  const dag = (() => {
    const r = parseDdDag(DD_SAMPLE);
    if (!r.ok) throw new Error(r.error);
    return r.dag;
  })();

  test("longest-path layering puts the converging consequence last", () => {
    const layers = dagLayers(dag);
    expect(layers).not.toBeNull();
    expect(layers?.n0).toBe(0);
    expect(layers?.n3).toBe(3);
    expect(layers?.n4).toBe(4);
    expect(layers?.n7).toBe(5);
  });

  test("leaf weights make the trunk thick and the leaves thin", () => {
    const w = leafCounts(dag);
    // n7 is the only childless node; n3 fans out to three children that all
    // converge back into it.
    expect(w.n7).toBe(1);
    expect(w.n3).toBe(3);
    expect(w.n0).toBe(3);
  });

  test("dagToSankey emits one edge per parent reference with short labels", () => {
    const { nodes, edges } = dagToSankey(dag);
    expect(nodes).toHaveLength(8);
    expect(edges).toHaveLength(9); // n1..n6 single-parent (6) + n7's three parents
    expect(edges.filter((e) => e.target === "n7")).toHaveLength(3);
    const n3 = nodes.find((n) => n.id === "n3");
    expect(n3?.short.startsWith("n3 · ")).toBe(true);
    expect(n3?.short.length).toBeLessThanOrEqual("n3 · ".length + 34);
  });

  test("dagStats summarizes the chain", () => {
    const s = dagStats(dag);
    expect(s).toMatchObject({ nodes: 8, depth: 5, leaves: 1, stall: 0, tier: "Overloaded" });
    expect(s.kinds.Action).toBe(4);
    expect(s.kinds.Validation).toBe(2);
  });
});

describe("kind palette", () => {
  test("every dd kind has a theme color", () => {
    for (const k of DD_KINDS) expect(DD_KIND_COLORS[k]).toMatch(/^#[0-9a-f]{6}$/);
  });

  test("colorScheme order matches semiotic's sorted-category assignment", () => {
    // BarChart-style components assign scheme entries to categories in
    // sorted order, so this palette is sorted by kind name: Action,
    // Cognition, Consequence, Observation, Validation.
    expect(ddKindColorScheme()).toEqual([
      DD_KIND_COLORS.Action,
      DD_KIND_COLORS.Cognition,
      DD_KIND_COLORS.Consequence,
      DD_KIND_COLORS.Observation,
      DD_KIND_COLORS.Validation,
    ]);
  });

  test("sankeyKindScheme follows first-seen kind order (SankeyDiagram semantics)", () => {
    const r = parseDdDag(DD_SAMPLE);
    if (!r.ok) throw new Error(r.error);
    // Sample node order: n0 Cognition, n1-n3 Action, n4-n5 Validation,
    // n6 Action, n7 Consequence → first-seen distinct order below.
    expect(sankeyKindScheme(r.dag.nodes)).toEqual([
      DD_KIND_COLORS.Cognition,
      DD_KIND_COLORS.Action,
      DD_KIND_COLORS.Validation,
      DD_KIND_COLORS.Consequence,
    ]);
  });
});

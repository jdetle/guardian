import { expect, test } from "bun:test";
import { buildForest } from "./trace-tree";

const span = (span_id: string, parent_span_id?: string, tenant_id = "a") =>
  ({ span_id, parent_span_id, tenant_id, kind: "span", ingested_at_ms: 0 });

test("out-of-order children only join parents in their tenant", () => {
  const roots = buildForest([span("c", "p"), span("orphan", "p", "b"), span("p")]);
  expect(roots).toHaveLength(2);
  expect(roots[0].warning).toBe("Missing parent");
  expect(roots[1].children[0].span_id).toBe("c");
});

test("duplicate IDs retain both rows and do not claim children", () => {
  const roots = buildForest([span("a"), span("a"), span("b", "a")]);
  expect(roots.map(n => n.warning)).toEqual(["Duplicate span ID", "Duplicate span ID", "Ambiguous parent"]);
});

test("cycles retain every span exactly once", () => {
  const roots = buildForest([span("a", "b"), span("b", "a"), span("c", "c")]);
  expect(roots.map(n => n.warning)).toEqual(["Parent cycle", "Parent cycle"]);
  expect(roots[0].children.map(n => n.span_id)).toEqual(["b"]);
  expect(roots[0].children[0].children).toEqual([]);
});

test("duplicate rows still attach to a unique parent", () => {
  const roots = buildForest([span("p"), span("a", "p"), span("a", "p")]);
  expect(roots).toHaveLength(1);
  expect(roots[0].children.map(n => n.warning)).toEqual(["Duplicate span ID", "Duplicate span ID"]);
});

/* ============================================================================
   dd DAG parsing + semiotic adapters.

   The /dd skill (dialectic decomposition) emits a validated DAG of SMART
   leaves as JSON — schema 1.0.0 from agentdds packages/dd-core/src/schema.rs:
   { schema_version, root_id, tier, stall_count, trace_id, nodes: [{ id, kind,
   label, parents[], smart{7 criteria}, failure_modes[] }] }. Nodes are typed
   with the five DBT link kinds; edges are child→parents references; multiple
   parents are legal (it is a DAG, not a tree).

   This module is pure (no React, no DOM — bun-test friendly): it validates a
   pasted blob structurally (unique ids, resolvable parents, single root,
   acyclic via Kahn) and reshapes it for semiotic's SankeyDiagram, whose
   layered columns are the natural "beautiful DAG" rendering: the decomposition
   flows root → leaves with ribbon width carrying subtree weight.
   ============================================================================ */

import { S10_CHART_COLORS } from "@/lib/semiotic-theme";

export const DD_KINDS = [
  "Observation",
  "Cognition",
  "Action",
  "Validation",
  "Consequence",
] as const;
export type DdKind = (typeof DD_KINDS)[number];

export interface DdSmart {
  specific?: string;
  measurable?: string;
  achievable?: string;
  relevant?: string;
  time_bound?: string;
  grounded?: string;
  falsifiable?: string;
}

export interface DdNode {
  id: string;
  kind: DdKind;
  label: string;
  parents: string[];
  smart?: DdSmart;
  failure_modes?: string[];
}

export interface DdDag {
  schema_version: string;
  root_id: string;
  tier?: string;
  stall_count?: number;
  trace_id?: string;
  nodes: DdNode[];
}

export type DdParseResult = { ok: true; dag: DdDag } | { ok: false; error: string };

/** dd-core caps DAGs at 64 nodes; anything larger is not a dd blob. */
export const DD_MAX_NODES = 64;

function fail(error: string): DdParseResult {
  return { ok: false, error };
}

/**
 * Parse + structurally validate a pasted dd JSON blob. Mirrors the checks the
 * ingest-dag skill performs before stacking (unique ids, parents resolve,
 * single parentless root matching root_id, acyclic) — a wrong topology renders
 * a wrong picture just as it stacks wrong PRs.
 */
export function parseDdDag(text: string): DdParseResult {
  let raw: unknown;
  try {
    raw = JSON.parse(text);
  } catch (e) {
    return fail(`Not valid JSON: ${e instanceof Error ? e.message : String(e)}`);
  }
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) {
    return fail("Expected a JSON object with schema_version, root_id, nodes[].");
  }
  const blob = raw as Record<string, unknown>;
  if (typeof blob.schema_version !== "string") return fail("Missing schema_version.");
  if (typeof blob.root_id !== "string") return fail("Missing root_id.");
  if (!Array.isArray(blob.nodes) || blob.nodes.length === 0) {
    return fail("nodes must be a non-empty array.");
  }
  if (blob.nodes.length > DD_MAX_NODES) {
    return fail(`nodes exceeds the dd cap of ${DD_MAX_NODES} (got ${blob.nodes.length}).`);
  }

  const nodes: DdNode[] = [];
  const ids = new Set<string>();
  for (const [i, n] of (blob.nodes as unknown[]).entries()) {
    if (typeof n !== "object" || n === null) return fail(`nodes[${i}] is not an object.`);
    const node = n as Record<string, unknown>;
    if (typeof node.id !== "string" || node.id.length === 0) {
      return fail(`nodes[${i}] is missing an id.`);
    }
    if (ids.has(node.id)) return fail(`Duplicate node id "${node.id}".`);
    ids.add(node.id);
    if (!DD_KINDS.includes(node.kind as DdKind)) {
      return fail(`Node "${node.id}" has unknown kind "${String(node.kind)}".`);
    }
    if (typeof node.label !== "string" || node.label.length === 0) {
      return fail(`Node "${node.id}" is missing a label.`);
    }
    const parents = Array.isArray(node.parents) ? node.parents : null;
    if (!parents || parents.some((p) => typeof p !== "string")) {
      return fail(`Node "${node.id}" needs a parents array of node ids.`);
    }
    if (parents.includes(node.id)) return fail(`Node "${node.id}" lists itself as a parent.`);
    nodes.push({
      id: node.id,
      kind: node.kind as DdKind,
      label: node.label,
      parents: parents as string[],
      smart: (node.smart as DdSmart | undefined) ?? undefined,
      failure_modes: (node.failure_modes as string[] | undefined) ?? undefined,
    });
  }

  for (const n of nodes) {
    for (const p of n.parents) {
      if (!ids.has(p)) return fail(`Node "${n.id}" references unknown parent "${p}".`);
    }
  }

  const roots = nodes.filter((n) => n.parents.length === 0);
  if (!ids.has(blob.root_id)) return fail(`root_id "${blob.root_id}" is not among the nodes.`);
  if (roots.length !== 1 || roots[0].id !== blob.root_id) {
    return fail(
      `Expected exactly one parentless node matching root_id "${blob.root_id}" ` +
        `(found ${roots.length === 0 ? "none" : roots.map((r) => `"${r.id}"`).join(", ")}).`
    );
  }

  const dag: DdDag = {
    schema_version: blob.schema_version,
    root_id: blob.root_id,
    tier: typeof blob.tier === "string" ? blob.tier : undefined,
    stall_count: typeof blob.stall_count === "number" ? blob.stall_count : undefined,
    trace_id: typeof blob.trace_id === "string" ? blob.trace_id : undefined,
    nodes,
  };

  if (dagLayers(dag) === null) return fail("The graph contains a cycle — not a valid dd DAG.");
  return { ok: true, dag };
}

/**
 * Longest-path layer per node via Kahn's algorithm (root = 0). Returns null
 * when a cycle prevents processing every node. The layer is what SankeyDiagram
 * recomputes internally; we use it for the depth stat and the node list order.
 */
export function dagLayers(dag: DdDag): Record<string, number> | null {
  const indegree = new Map<string, number>();
  const children = new Map<string, string[]>();
  for (const n of dag.nodes) {
    indegree.set(n.id, n.parents.length);
    for (const p of n.parents) {
      children.set(p, [...(children.get(p) ?? []), n.id]);
    }
  }
  const layers: Record<string, number> = {};
  const queue = dag.nodes.filter((n) => n.parents.length === 0).map((n) => n.id);
  for (const id of queue) layers[id] = 0;
  let processed = 0;
  while (queue.length > 0) {
    const id = queue.shift() as string;
    processed += 1;
    for (const child of children.get(id) ?? []) {
      layers[child] = Math.max(layers[child] ?? 0, layers[id] + 1);
      const left = (indegree.get(child) ?? 0) - 1;
      indegree.set(child, left);
      if (left === 0) queue.push(child);
    }
  }
  return processed === dag.nodes.length ? layers : null;
}

/**
 * Descendant-leaf count per node (a leaf counts as 1). Used as the sankey
 * ribbon weight so the trunk of the decomposition reads thick and the SMART
 * leaves read thin. Diamond shapes double-count shared descendants — fine for
 * visual weight, never used as a metric.
 */
export function leafCounts(dag: DdDag): Record<string, number> {
  const children = new Map<string, string[]>();
  for (const n of dag.nodes) {
    for (const p of n.parents) children.set(p, [...(children.get(p) ?? []), n.id]);
  }
  const memo: Record<string, number> = {};
  const count = (id: string): number => {
    if (memo[id] !== undefined) return memo[id];
    const kids = children.get(id) ?? [];
    memo[id] = kids.length === 0 ? 1 : kids.reduce((a, k) => a + count(k), 0);
    return memo[id];
  };
  for (const n of dag.nodes) count(n.id);
  return memo;
}

const LABEL_MAX = 34;

export interface SankeyShape {
  nodes: { id: string; kind: DdKind; label: string; short: string }[];
  edges: { source: string; target: string; value: number }[];
}

/** Reshape a dd DAG into SankeyDiagram nodes/edges (string accessors only). */
export function dagToSankey(dag: DdDag): SankeyShape {
  const weights = leafCounts(dag);
  const nodes = dag.nodes.map((n) => ({
    id: n.id,
    kind: n.kind,
    label: n.label,
    short:
      `${n.id} · ` +
      (n.label.length > LABEL_MAX ? `${n.label.slice(0, LABEL_MAX - 1)}…` : n.label),
  }));
  const edges = dag.nodes.flatMap((n) =>
    n.parents.map((p) => ({ source: p, target: n.id, value: Math.max(1, weights[n.id]) }))
  );
  return { nodes, edges };
}

export interface DdStats {
  nodes: number;
  depth: number;
  leaves: number;
  stall: number;
  tier?: string;
  kinds: Record<DdKind, number>;
}

export function dagStats(dag: DdDag): DdStats {
  const layers = dagLayers(dag) ?? {};
  const hasChild = new Set(dag.nodes.flatMap((n) => n.parents));
  const kinds = Object.fromEntries(DD_KINDS.map((k) => [k, 0])) as Record<DdKind, number>;
  for (const n of dag.nodes) kinds[n.kind] += 1;
  return {
    nodes: dag.nodes.length,
    depth: Math.max(0, ...Object.values(layers)),
    leaves: dag.nodes.filter((n) => !hasChild.has(n.id)).length,
    stall: dag.stall_count ?? 0,
    tier: dag.tier,
    kinds,
  };
}

/** DBT link kind → console chart token (chips and marks stay in agreement). */
export const DD_KIND_COLORS: Record<DdKind, string> = {
  Observation: S10_CHART_COLORS.slate, //   facts gathered — cool, neutral
  Cognition: S10_CHART_COLORS.iris, //      analysis/decision — matches span
  Action: S10_CHART_COLORS.mustard, //      side-effecting step — the accent
  Validation: S10_CHART_COLORS.fern, //     quality gate — green
  Consequence: S10_CHART_COLORS.terracotta, // downstream effect — warm
};

/**
 * Palette ordered for semiotic's `colorBy` + `colorScheme`, which assigns
 * scheme entries to categories in SORTED order (confirmed against BarChart in
 * the states gallery), not data order. Sorted kinds: Action, Cognition,
 * Consequence, Observation, Validation.
 */
export function ddKindColorScheme(): string[] {
  return [...DD_KINDS].sort().map((k) => DD_KIND_COLORS[k]);
}

/**
 * Palette for SankeyDiagram, which — unlike BarChart — assigns `colorScheme`
 * entries to `colorBy` categories in FIRST-SEEN data order (d3 scaleOrdinal
 * semantics), confirmed live on /dag at 3.7.1: with the sorted palette the
 * chart gave Cognition the Action color and disagreed with the kind chips.
 * Candidate upstream issue: assignment order is inconsistent across chart
 * families (docs/semiotic/tracker.md backlog #14).
 */
export function sankeyKindScheme(nodes: { kind: DdKind }[]): string[] {
  const seen: DdKind[] = [];
  for (const n of nodes) {
    if (!seen.includes(n.kind)) seen.push(n.kind);
  }
  return seen.map((k) => DD_KIND_COLORS[k]);
}

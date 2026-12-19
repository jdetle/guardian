import type { TraceNode } from "./s10";

export type TreeNode = TraceNode & {
  index: number;
  children: TreeNode[];
  warning?: string;
};

// A span ID is unique only inside one tenant's trace. Keep ambiguous rows
// visible, but never guess which duplicate should own another span.
export function buildForest(nodes: TraceNode[]): TreeNode[] {
  const rows: TreeNode[] = nodes.map((node, index) => ({ ...node, index, children: [] }));
  const byId = new Map<string, TreeNode | null>();
  const key = (row: TreeNode, id: string) => JSON.stringify([row.tenant_id, id]);
  for (const row of rows) {
    if (!row.span_id) continue;
    const id = key(row, row.span_id);
    byId.set(id, byId.has(id) ? null : row);
  }

  const parents = new Map<TreeNode, TreeNode>();
  for (const row of rows) {
    if (row.span_id && !byId.get(key(row, row.span_id))) {
      row.warning = "Duplicate span ID";
    }
    if (!row.parent_span_id) continue;
    const parent = byId.get(key(row, row.parent_span_id));
    if (parent) parents.set(row, parent);
    else row.warning ??= parent === null ? "Ambiguous parent" : "Missing parent";
  }

  // Walk each edge once. Break one edge per cycle before linking children.
  const done = new Set<TreeNode>();
  for (const row of rows) {
    if (done.has(row)) continue;
    const path = new Set<TreeNode>();
    let current: TreeNode | undefined = row;
    while (current && !done.has(current)) {
      if (path.has(current)) {
        parents.delete(current);
        current.warning = "Parent cycle";
        break;
      }
      path.add(current);
      current = parents.get(current);
    }
    for (const visited of path) done.add(visited);
  }
  for (const [child, parent] of parents) parent.children.push(child);
  return rows.filter(row => !parents.has(row));
}

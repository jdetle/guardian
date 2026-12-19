"use client";

/* ============================================================================
   TraceTree — renders the span hierarchy for one trace_id. Takes the flat node
   list from /v1/trace and assembles a parent/child tree via span_id /
   parent_span_id, then renders it recursively (the same indent-and-chevron
   pattern as BugContext's DOM tree). Span fields only — no raw envelope, no
   prompt text (the endpoint already projects an allowlist).
   ============================================================================ */

import { useState } from "react";

import type { TraceNode } from "@/lib/s10";

type TreeNode = TraceNode & { children: TreeNode[] };

function buildForest(nodes: TraceNode[]): TreeNode[] {
  const byId = new Map<string, TreeNode>();
  for (const n of nodes) {
    if (n.span_id) byId.set(JSON.stringify([n.tenant_id, n.span_id]), { ...n, children: [] });
  }
  const roots: TreeNode[] = [];
  for (const n of nodes) {
    const self: TreeNode = n.span_id ? byId.get(JSON.stringify([n.tenant_id, n.span_id]))! : { ...n, children: [] };
    const parent = n.parent_span_id ? byId.get(JSON.stringify([n.tenant_id, n.parent_span_id])) : undefined;
    if (parent && parent !== self) parent.children.push(self);
    else roots.push(self);
  }
  return roots;
}

function durationMs(n: TraceNode): number | null {
  if (n.start_time == null || n.end_time == null) return null;
  // Span times may be ns or ms; normalize ns→ms when the value is implausibly large.
  const span = n.end_time - n.start_time;
  return span > 1e12 ? Math.round(span / 1e6) : span;
}

function statusColor(status?: string | null): string {
  if (status === "Error" || status === "error") return "var(--c-clay)";
  if (status === "Ok" || status === "ok") return "var(--ok)";
  return "var(--muted-ink)";
}

function SpanNode({ node, depth }: { node: TreeNode; depth: number }) {
  const [open, setOpen] = useState(depth < 4);
  const dur = durationMs(node);
  const hasChildren = node.children.length > 0;
  return (
    <div style={{ paddingLeft: depth > 0 ? 14 : 0, borderLeft: depth > 0 ? "1px solid var(--hairline)" : undefined }}>
      <div className="row" style={{ gap: 8, alignItems: "center", padding: "3px 0" }}>
        {hasChildren ? (
          <button className="tl-chevron" onClick={() => setOpen((o) => !o)} aria-label={open ? "collapse" : "expand"}>
            {open ? "▾" : "▸"}
          </button>
        ) : (
          <span className="chip-dot" style={{ background: statusColor(node.status), width: 6, height: 6 }} />
        )}
        <span style={{ fontFamily: "var(--font-mono)", fontSize: 12 }}>{node.name || node.kind}</span>
        {node.service ? <span className="muted">{node.service}</span> : null}
        {node.span_kind ? <span className="muted" style={{ fontSize: 11 }}>{node.span_kind}</span> : null}
        <div className="spacer" />
        {dur != null ? <span className="muted mono" style={{ fontSize: 11 }}>{dur}ms</span> : null}
      </div>
      {open && hasChildren ? (
        <div>
          {node.children.map((c, i) => (
            <SpanNode key={c.span_id ?? `${depth}-${i}`} node={c} depth={depth + 1} />
          ))}
        </div>
      ) : null}
    </div>
  );
}

export function TraceTree({ traceId, nodes }: { traceId: string; nodes: TraceNode[] }) {
  const forest = buildForest(nodes);
  return (
    <div className="panel" style={{ marginBottom: 14 }}>
      <div className="panel-head">
        <span className="panel-title">Trace</span>
        <span className="muted mono" style={{ fontSize: 11, marginLeft: 6 }}>{traceId.slice(0, 16)}…</span>
        <div className="spacer" />
        <span className="muted" style={{ fontSize: 11 }}>{nodes.length} spans</span>
      </div>
      <div className="panel-pad">
        {forest.length ? (
          forest.map((n, i) => <SpanNode key={n.span_id ?? i} node={n} depth={0} />)
        ) : (
          <span className="muted">No spans for this trace in the current window.</span>
        )}
      </div>
    </div>
  );
}

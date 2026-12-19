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

import { buildForest, type TreeNode } from "@/lib/trace-tree";

import { waterfall } from "@/lib/waterfall";

function statusColor(status?: string | null): string {
  if (status === "Error" || status === "error") return "var(--c-clay)";
  if (status === "Ok" || status === "ok") return "var(--ok)";
  return "var(--muted-ink)";
}

function SpanNode({ node, depth, timings }: { node: TreeNode; depth: number; timings: ReturnType<typeof waterfall> }) {
  const [open, setOpen] = useState(depth < 4);
  const timing = timings[node.index];
  const hasChildren = node.children.length > 0;
  return (
    <div style={{ paddingLeft: depth > 0 && depth <= 8 ? 14 : 0, borderLeft: depth > 0 && depth <= 8 ? "1px solid var(--hairline)" : undefined }}>
      <div className="row" style={{ gap: 8, flexWrap: "nowrap", alignItems: "center", padding: "3px 0" }}>
        <div className="row" style={{ flex: 1, minWidth: 0, gap: 8, flexWrap: "wrap", overflowWrap: "anywhere" }}>
          {hasChildren ? (
            <button className="tl-chevron" onClick={() => setOpen((o) => !o)} aria-label={open ? "collapse" : "expand"}>
              {open ? "▾" : "▸"}
            </button>
          ) : (
            <span className="chip-dot" style={{ background: statusColor(node.status), width: 6, height: 6 }} />
          )}
          <span style={{ fontFamily: "var(--font-mono)", fontSize: 12, overflowWrap: "anywhere" }}>{node.name || node.kind}</span>
          {node.warning && <span className="muted">{node.warning}</span>}
          {node.service ? <span className="muted">{node.service}</span> : null}
          {node.span_kind ? <span className="muted" style={{ fontSize: 11 }}>{node.span_kind}</span> : null}
        </div>
        <div className="mono" style={{ width: 200, flexShrink: 0, fontSize: 11 }}>
          {timing.label}
          {timing.left != null && (
            <div aria-hidden="true" style={{ position: "relative", background: "var(--hairline)", height: 5, marginTop: 3 }}>
              <div style={{ position: "absolute", height: "100%", background: statusColor(node.status),
                left: `min(${timing.left}%, 100% - 2px)`, width: `${timing.width}%`, minWidth: 2 }} />
            </div>
          )}
        </div>
      </div>
      {open && hasChildren ? (
        <div>
          {node.children.map(c => (
            <SpanNode timings={timings} key={c.index} node={c} depth={depth + 1} />
          ))}
        </div>
      ) : null}
    </div>
  );
}

export function TraceTree({ traceId, nodes }: { traceId: string; nodes: TraceNode[] }) {
  const forest = buildForest(nodes);
  const timings = waterfall(nodes);
  return (
    <div className="panel" style={{ marginBottom: 14 }}>
      <div className="panel-head">
        <span className="panel-title">Trace</span>
        <span className="muted mono" style={{ fontSize: 11, marginLeft: 6 }}>{traceId.slice(0, 16)}…</span>
        <div className="spacer" />
        <span className="muted" style={{ fontSize: 11 }}>{nodes.length} spans</span>
      </div>
      <div className="panel-pad" style={{ overflowX: "auto" }}>
        {forest.length > 0 && <p className="muted">Start relative to earliest timed span · duration</p>}
        {forest.length ? (
          <div style={{ minWidth: 520 }}>
            {forest.map(n => <SpanNode timings={timings} key={n.index} node={n} depth={0} />)}
          </div>
        ) : (
          <span className="muted">No spans for this trace in the current window.</span>
        )}
      </div>
    </div>
  );
}

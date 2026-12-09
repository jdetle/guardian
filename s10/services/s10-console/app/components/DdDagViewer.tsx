"use client";

/* ============================================================================
   <DdDagViewer /> — renders a /dd (dialectic decomposition) DAG beautifully.

   Paste the JSON blob the dd skill emits (schema 1.0.0) — or load the bundled
   worked example — and the decomposition renders as a semiotic SankeyDiagram:
   columns are dependency layers (root → consequences), ribbon width carries
   subtree weight, and node color encodes the five DBT link kinds using the
   same palette as the console chips. Clicking a node in the list below the
   chart opens its SMART+Grounded+Falsifiable contract and failure modes —
   the part of a dd DAG that actually gets reviewed.

   Parsing/validation is pure and lives in lib/dd-dag.ts (unique ids, parents
   resolve, single root, acyclic) so a malformed blob degrades to a labeled
   error instead of a broken picture.
   ============================================================================ */

import { useMemo, useState } from "react";

import { SankeyDiagram } from "semiotic/network";

import { EmptyState } from "@/app/components/charts";
import { SemioticPanel } from "@/app/components/semiotic/SemioticPanel";
import {
  DD_KINDS,
  DD_KIND_COLORS,
  dagLayers,
  dagStats,
  dagToSankey,
  parseDdDag,
  sankeyKindScheme,
  type DdNode,
} from "@/lib/dd-dag";
import { DD_SAMPLE } from "@/lib/dd-sample";

const SMART_ROWS: { key: keyof NonNullable<DdNode["smart"]>; label: string }[] = [
  { key: "specific", label: "Specific" },
  { key: "measurable", label: "Measurable" },
  { key: "achievable", label: "Achievable" },
  { key: "relevant", label: "Relevant" },
  { key: "time_bound", label: "Time-bound" },
  { key: "grounded", label: "Grounded" },
  { key: "falsifiable", label: "Falsifiable" },
];

function KindChip({ kind }: { kind: string }) {
  return (
    <span
      className="chip sm"
      style={{ ["--chip-c" as string]: DD_KIND_COLORS[kind as keyof typeof DD_KIND_COLORS] }}
    >
      <span className="chip-dot" />
      {kind}
    </span>
  );
}

function Stat({ label, value, tone }: { label: string; value: string | number; tone?: string }) {
  return (
    <span className="chip sm" style={tone ? { ["--chip-c" as string]: tone } : undefined}>
      {tone ? <span className="chip-dot" /> : null}
      {label}: {value}
    </span>
  );
}

export function DdDagViewer() {
  const [text, setText] = useState("");
  const [selected, setSelected] = useState<string | null>(null);

  const parsed = useMemo(() => (text.trim() ? parseDdDag(text) : null), [text]);
  const dag = parsed?.ok ? parsed.dag : null;
  const shape = useMemo(() => (dag ? dagToSankey(dag) : null), [dag]);
  const stats = useMemo(() => (dag ? dagStats(dag) : null), [dag]);
  const layers = useMemo(() => (dag ? dagLayers(dag) ?? {} : {}), [dag]);

  const ordered = useMemo(
    () =>
      dag
        ? [...dag.nodes].sort(
            (a, b) => (layers[a.id] ?? 0) - (layers[b.id] ?? 0) || a.id.localeCompare(b.id)
          )
        : [],
    [dag, layers]
  );
  const selectedNode = ordered.find((n) => n.id === selected) ?? null;

  return (
    <div className="page fade-in">
      <div className="eyebrow">Tools</div>
      <h1 className="page-h1">Decomposition DAG</h1>
      <p className="page-lede">
        Render the DAG a <code>/dd</code> run emits. Columns are dependency layers, ribbon width
        is subtree weight, color is the DBT link kind. Click a node for its SMART contract.
      </p>

      <div className="panel" style={{ marginTop: 16 }}>
        <div className="panel-head">
          <span className="panel-title">dd JSON (schema 1.0.0)</span>
          <button className="ctl" onClick={() => setText(DD_SAMPLE)}>
            Load sample
          </button>
        </div>
        <div className="panel-pad">
          <textarea
            className="mono"
            value={text}
            onChange={(e) => {
              setText(e.target.value);
              setSelected(null);
            }}
            placeholder='Paste the dd output blob — {"schema_version":"1.0.0","root_id":"n0","nodes":[…]}'
            spellCheck={false}
            rows={text ? 5 : 8}
            style={{
              width: "100%",
              resize: "vertical",
              background: "var(--code-bg)",
              color: "var(--ink)",
              border: "1px solid var(--line)",
              borderRadius: "var(--radius-sm)",
              padding: 10,
              fontSize: 11.5,
            }}
          />
          {parsed && !parsed.ok ? (
            <div className="mono" style={{ color: "var(--bad)", fontSize: 11.5, marginTop: 8 }}>
              {parsed.error}
            </div>
          ) : null}
        </div>
      </div>

      {dag && shape && stats ? (
        <>
          <div className="row wrap" style={{ gap: 7, marginTop: 14 }}>
            {stats.tier ? <Stat label="tier" value={stats.tier} tone="var(--c-mustard)" /> : null}
            <Stat label="nodes" value={stats.nodes} />
            <Stat label="depth" value={stats.depth} />
            <Stat label="leaves" value={stats.leaves} />
            {stats.stall > 0 ? (
              <Stat label="stalls" value={stats.stall} tone="var(--warn)" />
            ) : null}
            {DD_KINDS.filter((k) => stats.kinds[k] > 0).map((k) => (
              <KindChip key={k} kind={k} />
            ))}
          </div>

          <div className="panel" style={{ marginTop: 14 }}>
            <div className="panel-head">
              <span className="panel-title">
                {dag.nodes.find((n) => n.id === dag.root_id)?.label ?? dag.root_id}
              </span>
            </div>
            <div className="panel-pad">
              <SemioticPanel height={440} title="DAG failed to render">
                <SankeyDiagram
                  nodes={shape.nodes}
                  edges={shape.edges}
                  nodeIdAccessor="id"
                  sourceAccessor="source"
                  targetAccessor="target"
                  valueAccessor="value"
                  nodeLabel="short"
                  colorBy="kind"
                  // Sankey assigns scheme entries in first-seen category
                  // order (not BarChart's sorted order) — sankeyKindScheme
                  // derives the palette from this DAG's node order so chart
                  // marks always match the kind chips.
                  colorScheme={sankeyKindScheme(shape.nodes)}
                  edgeColorBy="gradient"
                  edgeOpacity={0.55}
                  orientation="horizontal"
                  nodeAlign="left"
                  height={440}
                  responsiveWidth
                  showLegend={false}
                />
              </SemioticPanel>
            </div>
          </div>

          <div
            className="grid"
            style={{ gridTemplateColumns: "minmax(280px, 5fr) minmax(280px, 4fr)", gap: 14, marginTop: 14 }}
          >
            <div className="panel">
              <div className="panel-head">
                <span className="panel-title">Nodes by layer</span>
              </div>
              <div className="panel-pad" style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                {ordered.map((n) => (
                  <button
                    key={n.id}
                    className="ctl"
                    onClick={() => setSelected(n.id === selected ? null : n.id)}
                    style={{
                      display: "flex",
                      gap: 8,
                      alignItems: "baseline",
                      textAlign: "left",
                      width: "100%",
                      background: n.id === selected ? "var(--surface-3)" : "transparent",
                    }}
                  >
                    <span className="mono" style={{ color: "var(--muted-ink)", fontSize: 10.5 }}>
                      L{layers[n.id] ?? 0}
                    </span>
                    <span className="mono" style={{ fontSize: 11 }}>
                      {n.id}
                    </span>
                    <span
                      className="chip-dot"
                      style={{ ["--chip-c" as string]: DD_KIND_COLORS[n.kind], flexShrink: 0 }}
                    />
                    <span style={{ fontSize: 12.5 }}>{n.label}</span>
                  </button>
                ))}
              </div>
            </div>

            <div className="panel">
              <div className="panel-head">
                <span className="panel-title">
                  {selectedNode ? `${selectedNode.id} · SMART contract` : "SMART contract"}
                </span>
                {selectedNode ? <KindChip kind={selectedNode.kind} /> : null}
              </div>
              {selectedNode ? (
                <div className="panel-pad" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                  <div style={{ fontSize: 13 }}>{selectedNode.label}</div>
                  {selectedNode.parents.length > 0 ? (
                    <div className="mono" style={{ fontSize: 11, color: "var(--muted-ink)" }}>
                      parents: {selectedNode.parents.join(", ")}
                    </div>
                  ) : (
                    <div className="mono" style={{ fontSize: 11, color: "var(--muted-ink)" }}>
                      root node
                    </div>
                  )}
                  {SMART_ROWS.map(({ key, label }) =>
                    selectedNode.smart?.[key] ? (
                      <div key={key} style={{ fontSize: 12 }}>
                        <span className="mono" style={{ color: "var(--muted-ink)", fontSize: 10.5 }}>
                          {label}
                        </span>
                        <div>{selectedNode.smart[key]}</div>
                      </div>
                    ) : null
                  )}
                  {selectedNode.failure_modes?.length ? (
                    <div className="row wrap" style={{ gap: 6 }}>
                      {selectedNode.failure_modes.map((f) => (
                        <span
                          key={f}
                          className="chip sm"
                          style={{ ["--chip-c" as string]: "var(--sev-warning)" }}
                        >
                          <span className="chip-dot" />
                          {f}
                        </span>
                      ))}
                    </div>
                  ) : null}
                </div>
              ) : (
                <EmptyState
                  title="No node selected"
                  hint="Pick a node from the layer list to inspect its SMART criteria and failure modes."
                  glyph="empty"
                />
              )}
            </div>
          </div>
        </>
      ) : !text.trim() ? (
        <div className="panel" style={{ marginTop: 14 }}>
          <EmptyState
            title="No DAG loaded"
            hint='Paste a dd JSON blob above, or press "Load sample" to see the worked onboarding decomposition.'
            glyph="empty"
          />
        </div>
      ) : null}
    </div>
  );
}

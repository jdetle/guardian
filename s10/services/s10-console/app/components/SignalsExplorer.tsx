/* ============================================================================
   s10 Console — Signals Explorer (client). Server fetches a window of envelopes
   (role-redacted at the API); this component does in-memory faceted filtering,
   sorting, and the detail drawer. Identity / attribute filters are disabled for
   the Viewer role (the API would 403 them anyway).

   The Ask panel sits above the facets and drives the askSonnet server action.
   Beta (via ?beta=1) toggles the "beta · semiotic" chip and expands Sonnet's
   chart vocabulary (D4 plugs in the semiotic renderer).
   ============================================================================ */
"use client";

import Link from "next/link";
import { useMemo, useState, useTransition } from "react";

import { CorrelationSetLink } from "@/app/components/CorrelationSetLink";

import { askSonnet } from "@/app/(console)/signals/actions";
import type { AskReport as AskReportType } from "@/app/(console)/signals/actions";
import { AskReport } from "@/app/components/AskReport";
import { Chip, IdPill, type ChipType } from "@/app/components/chips";
import { EmptyState } from "@/app/components/charts";
import { Collapsible, JsonBlock } from "@/app/components/json";
import { Icon } from "@/app/components/Icon";
import type { Correlation } from "@/lib/correlation";
import { CATEGORY, GATED_SOURCES, KIND, RECEIVED_VIA, SEVERITY, SOURCE, absTime, relTime } from "@/lib/enums";
import type { EnvelopeRow, Scope } from "@/lib/s10";

type Display = {
  signalId?: string;
  time: number;
  kind: string;
  category?: string;
  source?: string;
  name?: string;
  severity?: string;
  summary?: string;
  envelope?: Record<string, unknown>;
  anonymized?: boolean;
  receivedVia?: string;
  consent?: Record<string, boolean>;
  traceId?: string;
  distinctId?: string;
  raw: EnvelopeRow;
};

function str(v: unknown): string | undefined {
  return typeof v === "string" && v ? v : undefined;
}

function normalize(row: EnvelopeRow): Display {
  const env = (row.envelope ?? {}) as Record<string, unknown>;
  const occ = env.occurred_at;
  const time =
    typeof occ === "number" ? occ : typeof occ === "string" ? Date.parse(occ) : row.ingested_at_ms;
  const measurements = (env.measurements ?? row.measurements ?? {}) as Record<string, unknown>;
  const attrs = (env.attributes ?? {}) as Record<string, unknown>;
  const measSummary =
    Object.entries(measurements)
      .slice(0, 2)
      .map(([k, v]) => `${k}=${typeof v === "number" ? v : String(v)}`)
      .join(" · ") || undefined;
  const summary = str(env.route) ?? str(row.route) ?? str(attrs.message) ?? measSummary;
  const consentRaw = env.consent;
  const consent =
    consentRaw && typeof consentRaw === "object" && !Array.isArray(consentRaw)
      ? (consentRaw as Record<string, boolean>)
      : undefined;
  const traceCtx = env.trace_context;
  const traceId =
    traceCtx && typeof traceCtx === "object" && !Array.isArray(traceCtx)
      ? str((traceCtx as Record<string, unknown>).trace_id)
      : undefined;
  const identity = env.identity;
  const distinctId =
    identity && typeof identity === "object" && !Array.isArray(identity)
      ? str((identity as Record<string, unknown>).distinct_id)
      : undefined;
  return {
    signalId: row.signal_id,
    time: Number.isNaN(time) ? row.ingested_at_ms : time,
    kind: row.kind,
    category: str(env.category),
    source: str(env.source),
    name: str(env.name),
    severity: str(env.severity) ?? str(row.severity),
    summary,
    envelope: row.envelope,
    anonymized: row.anonymized,
    receivedVia: str(env.received_via) ?? str(attrs.received_via),
    consent,
    traceId,
    distinctId,
    raw: row,
  };
}

function ViaChip({ value }: { value: string }) {
  const meta = RECEIVED_VIA[value];
  return (
    <span
      className="chip chip-s-sm chip-s-l"
      style={meta ? ({ ["--chip-c" as string]: meta.c } as React.CSSProperties) : undefined}
    >
      {meta?.label ?? value}
    </span>
  );
}

function ConsentLine({ consent }: { consent?: Record<string, boolean> }) {
  if (!consent || Object.keys(consent).length === 0) return null;
  const parts = Object.entries(consent)
    .filter(([, v]) => typeof v === "boolean")
    .map(([k, v]) => `${k}:${v ? "yes" : "no"}`);
  if (!parts.length) return null;
  return (
    <div className="muted" style={{ fontSize: 11, marginTop: 6 }}>
      consent · {parts.join(" · ")}
    </div>
  );
}

function FacetGroup({
  label,
  icon,
  type,
  options,
  selected,
  counts,
  onToggle,
}: {
  label: string;
  icon: string;
  type: ChipType;
  options: string[];
  selected: string[];
  counts?: Record<string, number>;
  onToggle: (v: string) => void;
}) {
  return (
    <div>
      <div className="fgroup-label">
        <Icon name={icon} size={12} /> {label}
      </div>
      <div>
        {options.map((o) => {
          const on = selected.includes(o);
          return (
            <div key={o} className={"fopt" + (on ? " on" : "")} onClick={() => onToggle(o)}>
              <span className="fcheck">{on ? <Icon name="check" size={10} /> : null}</span>
              <Chip type={type} value={o} size="sm" />
              {counts && counts[o] != null ? <span className="fcount">{counts[o]}</span> : null}
            </div>
          );
        })}
      </div>
    </div>
  );
}

function Drawer({
  row,
  redacted,
  onClose,
}: {
  row: Display;
  redacted: boolean;
  onClose: () => void;
}) {
  const env = row.envelope ?? {};
  const gated = row.source ? GATED_SOURCES.includes(row.source) : false;
  return (
    <>
      <div className="scrim" onClick={onClose} />
      <aside className="drawer">
        <div className="drawer-head">
          <Chip type="kind" value={row.kind} />
          {row.category ? <Chip type="category" value={row.category} size="sm" /> : null}
          <div style={{ flex: 1 }} />
          <span className="x-btn" onClick={onClose}>
            <Icon name="close" size={16} />
          </span>
        </div>
        <div className="drawer-body">
          <div
            style={{
              fontFamily: "var(--font-display)",
              fontWeight: 650,
              fontSize: 16,
              marginBottom: 3,
            }}
          >
            {row.name ?? (row.anonymized ? "anonymized signal" : row.kind)}
          </div>
          <div className="muted" suppressHydrationWarning style={{ fontSize: 12, marginBottom: 12 }}>
            {absTime(row.time)} · {relTime(row.time)}
          </div>

          {row.signalId ? (
            <div className="grid" style={{ gridTemplateColumns: "1fr", gap: 6, marginBottom: 14 }}>
              <div className="row between">
                <span className="muted" style={{ fontSize: 11 }}>
                  signal_id
                </span>
                <IdPill value={row.signalId} redacted={redacted} />
              </div>
            </div>
          ) : null}

          {row.source || row.receivedVia ? (
            <>
              <div className="fgroup-label">provenance</div>
              <div className="chiprow" style={{ marginBottom: 8 }}>
                {row.source ? <Chip type="source" value={row.source} size="sm" /> : null}
                {row.receivedVia ? <ViaChip value={row.receivedVia} /> : null}
                {gated ? (
                  <span className="pii-chip">
                    <Icon name="shieldcheck" size={11} /> source-gated · PII rules applied
                  </span>
                ) : null}
              </div>
              <ConsentLine consent={row.consent} />
              {(row.traceId || row.distinctId) && !redacted ? (
                <div className="chiprow" style={{ marginBottom: 14, marginTop: 8, gap: 8 }}>
                  {row.traceId ? (
                    <CorrelationSetLink traceId={row.traceId}>Correlate trace</CorrelationSetLink>
                  ) : null}
                  {row.distinctId ? (
                    <CorrelationSetLink distinctId={row.distinctId}>Correlate user</CorrelationSetLink>
                  ) : null}
                </div>
              ) : (
                <div style={{ marginBottom: 14 }} />
              )}
            </>
          ) : null}

          {redacted || row.anonymized ? (
            <div className="lockline" style={{ marginBottom: 12 }}>
              <Icon name="lock" size={12} /> Viewer role — identifiers are fuzzed and the raw
              envelope is withheld.
            </div>
          ) : null}

          <div className="fgroup-label" style={{ marginBottom: 4 }}>
            envelope
          </div>
          {row.envelope && !row.anonymized ? (
            <Collapsible title="root" meta={`${Object.keys(env).length} keys`} defaultOpen>
              <JsonBlock value={env} />
            </Collapsible>
          ) : (
            <JsonBlock
              value={{
                tenant_id: row.raw.tenant_id,
                kind: row.kind,
                ingested_at_ms: row.raw.ingested_at_ms,
                anonymized: true,
                route: row.raw.route,
                measurements: row.raw.measurements,
                severity: row.raw.severity,
                span_status: row.raw.span_status,
              }}
            />
          )}
        </div>
      </aside>
    </>
  );
}

export function SignalsExplorer({
  rows: rawRows,
  redacted,
  winLabel,
  scope,
  win,
  beta,
  correlation,
}: {
  rows: EnvelopeRow[];
  redacted: boolean;
  winLabel: string;
  scope: Scope;
  win: string;
  beta: boolean;
  correlation?: Correlation;
}) {
  const all = useMemo(() => rawRows.map(normalize), [rawRows]);

  // ── Ask panel state ──────────────────────────────────────────────────────
  const [askText, setAskText] = useState("");
  const [askReport, setAskReport] = useState<AskReportType | null>(null);
  const [askError, setAskError] = useState<string | null>(null);
  const [askPending, startAsk] = useTransition();
  const submitAsk = (prompt: string) => {
    setAskError(null);
    startAsk(async () => {
      try {
        const r = await askSonnet({ prompt, role: scope.role, tenant: scope.tenant, win, beta });
        setAskReport(r);
      } catch (e) {
        setAskError(e instanceof Error ? e.message : String(e));
        setAskReport(null);
      }
    });
  };

  const [kinds, setKinds] = useState<string[]>([]);
  const [cats, setCats] = useState<string[]>([]);
  const [sources, setSources] = useState<string[]>([]);
  const [sevs, setSevs] = useState<string[]>([]);
  const [nameQ, setNameQ] = useState("");
  const [sortNew, setSortNew] = useState(true);
  const [sel, setSel] = useState<Display | null>(null);

  const toggle =
    (setter: React.Dispatch<React.SetStateAction<string[]>>) => (v: string) =>
      setter((arr) => (arr.includes(v) ? arr.filter((x) => x !== v) : [...arr, v]));

  const counts = useMemo(() => {
    const c = { kind: {}, category: {}, source: {} } as Record<string, Record<string, number>>;
    for (const r of all) {
      if (r.kind) c.kind[r.kind] = (c.kind[r.kind] || 0) + 1;
      if (r.category) c.category[r.category] = (c.category[r.category] || 0) + 1;
      if (r.source) c.source[r.source] = (c.source[r.source] || 0) + 1;
    }
    return c;
  }, [all]);

  const rows = useMemo(() => {
    const r = all.filter(
      (x) =>
        (kinds.length === 0 || kinds.includes(x.kind)) &&
        (cats.length === 0 || (x.category != null && cats.includes(x.category))) &&
        (sources.length === 0 || (x.source != null && sources.includes(x.source))) &&
        (sevs.length === 0 || (x.severity != null && sevs.includes(x.severity))) &&
        (nameQ === "" || (x.name ?? "").toLowerCase().includes(nameQ.toLowerCase())),
    );
    return [...r].sort((a, b) => (sortNew ? b.time - a.time : a.time - b.time));
  }, [all, kinds, cats, sources, sevs, nameQ, sortNew]);

  const activeFilters = kinds.length + cats.length + sources.length + sevs.length + (nameQ ? 1 : 0);
  const clear = () => {
    setKinds([]);
    setCats([]);
    setSources([]);
    setSevs([]);
    setNameQ("");
  };

  // Beta-toggle href flips ?beta=1 on/off and preserves the current scope.
  const betaHref = (() => {
    const sp = new URLSearchParams();
    sp.set("role", scope.role);
    sp.set("tenant", scope.tenant);
    sp.set("win", win);
    if (!beta) sp.set("beta", "1");
    return `/signals?${sp.toString()}`;
  })();

  return (
    <div className="page page-wide fade-in" style={{ maxWidth: 1500 }}>
      <div className="row between" style={{ alignItems: "flex-end", marginBottom: 16 }}>
        <div>
          <div className="eyebrow">Explore · {redacted ? "redacted view" : "full envelopes"}</div>
          <h1 className="page-h1">Signals Explorer</h1><p className="muted">Filter counts reflect this sample of {rows.length} records (up to 500).</p>
          {correlation?.traceId || correlation?.distinctId ? (
            <p className="page-lede muted" style={{ marginTop: 6 }}>
              Server-filtered by{" "}
              {correlation.traceId ? (
                <span className="mono">trace={correlation.traceId.slice(0, 12)}…</span>
              ) : null}
              {correlation.traceId && correlation.distinctId ? " · " : null}
              {correlation.distinctId ? (
                <span className="mono">did={correlation.distinctId.slice(0, 12)}…</span>
              ) : null}
            </p>
          ) : null}
        </div>
        <div className="row" style={{ gap: 8 }}>
          <Link
            href={betaHref}
            className={"chip sm " + (beta ? "" : "ghost")}
            style={{
              ["--chip-c" as string]: beta ? "var(--c-mustard)" : "var(--line)",
              textDecoration: "none",
            }}
            title={beta ? "Disable semiotic beta visualizations" : "Enable semiotic beta visualizations"}
          >
            <span className="chip-dot" />
            beta · semiotic {beta ? "on" : "off"}
          </Link>
          {activeFilters > 0 ? (
            <button className="ctl" onClick={clear}>
              <Icon name="close" size={13} /> Clear {activeFilters}
            </button>
          ) : null}
          <div className="seg">
            <button className={sortNew ? "on" : ""} onClick={() => setSortNew(true)}>
              Newest
            </button>
            <button className={!sortNew ? "on" : ""} onClick={() => setSortNew(false)}>
              Oldest
            </button>
          </div>
        </div>
      </div>

      {/* Ask panel — Sonnet-driven natural-language query over the data */}
      <div className="panel" style={{ marginBottom: 14 }}>
        <div className="panel-head">
          <span className="panel-title">
            <Icon name="ask" size={13} style={{ verticalAlign: "-2px", marginRight: 4 }} />
            Ask
          </span>
          <span className="chip sm" style={{ ["--chip-c" as string]: "var(--c-iris)", marginLeft: 4 }}>
            <span className="chip-dot" />
            sonnet
          </span>
          <div className="spacer" />
          <Link href="/ask" className="muted" style={{ fontSize: 11, textDecoration: "none" }}>
            template-only Ask →
          </Link>
          <span className="muted" style={{ fontSize: 11, marginLeft: 8 }}>
            NL here · tool-gated · 5-round cap
          </span>
        </div>
        <div className="panel-pad" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              const text = askText.trim();
              if (text) submitAsk(text);
            }}
            style={{ display: "flex", gap: 8, alignItems: "flex-start" }}
          >
            <textarea
              data-testid="ask-input"
              value={askText}
              onChange={(e) => setAskText(e.target.value)}
              placeholder='e.g. "bug rate over the last 24 hours" or "which kind dominates?"'
              rows={2}
              maxLength={4000}
              style={{
                flex: 1,
                padding: 8,
                fontFamily: "var(--font-mono)",
                fontSize: 12.5,
                lineHeight: 1.45,
                border: "1px solid var(--line)",
                borderRadius: 6,
                background: "var(--paper)",
                color: "var(--ink)",
                resize: "vertical",
              }}
            />
            <button
              type="submit"
              className="ctl"
              disabled={askPending || askText.trim().length === 0}
              data-testid="ask-submit"
              style={{ alignSelf: "stretch" }}
            >
              <Icon name="arrow-right" size={13} /> {askPending ? "asking…" : "ask"}
            </button>
          </form>
          {askError ? (
            <div className="lockline" style={{ color: "var(--danger)" }}>
              <Icon name="alert" size={12} /> {askError}
            </div>
          ) : null}
          {askReport ? (
            <AskReport
              report={askReport}
              beta={beta}
              onRetry={() => submitAsk(askText.trim() || "summarize the current window")}
            />
          ) : null}
        </div>
      </div>

      <div className="grid" style={{ gridTemplateColumns: "236px 1fr", gap: 14, alignItems: "start" }}>
        <div className="panel panel-pad fbar" style={{ position: "sticky", top: 0 }}>
          <div>
            <div className="fgroup-label">
              <Icon name="search" size={12} /> name contains
            </div>
            <input
              className="finput mono"
              placeholder="checkout_…"
              value={nameQ}
              onChange={(e) => setNameQ(e.target.value)}
            />
          </div>
          <FacetGroup
            label="kind"
            icon="signals"
            type="kind"
            options={Object.keys(KIND)}
            selected={kinds}
            counts={counts.kind}
            onToggle={toggle(setKinds)}
          />
          <FacetGroup
            label="category"
            icon="layers"
            type="category"
            options={Object.keys(CATEGORY)}
            selected={cats}
            counts={counts.category}
            onToggle={toggle(setCats)}
          />
          <FacetGroup
            label="source"
            icon="globe"
            type="source"
            options={Object.keys(SOURCE)}
            selected={sources}
            counts={counts.source}
            onToggle={toggle(setSources)}
          />
          <FacetGroup
            label="severity"
            icon="alert"
            type="severity"
            options={Object.keys(SEVERITY)}
            selected={sevs}
            onToggle={toggle(setSevs)}
          />

          <div className={redacted ? "fdisabled" : ""}>
            <div className="fgroup-label">
              <Icon name="filter" size={12} /> identity &amp; attributes
            </div>
            <div style={{ display: "flex", flexDirection: "column", gap: 7 }}>
              <input className="finput mono" placeholder="distinct_id" disabled={redacted} />
              <input className="finput mono" placeholder="session_id" disabled={redacted} />
              <input className="finput mono" placeholder="trace_id" disabled={redacted} />
              <input className="finput mono" placeholder="attr.key = value" disabled={redacted} />
            </div>
          </div>
          {redacted ? (
            <div className="tip-host" style={{ display: "block" }}>
              <div className="lockline">
                <Icon name="lock" size={12} /> Attribute &amp; identity filters need Operator or
                Tenant Admin.
              </div>
            </div>
          ) : null}
        </div>

        <div className="panel" style={{ overflow: "hidden" }}>
          <div className="panel-head">
            <span className="panel-title">Signals</span>
            <span className="muted" style={{ fontSize: 11, fontFamily: "var(--font-mono)" }}>
              {rows.length} rows · window {winLabel}
            </span>
            <div className="spacer" />
            {redacted ? (
              <span className="pii-chip">
                <Icon name="lock" size={11} /> IDs fuzzed
              </span>
            ) : null}
          </div>
          {rows.length === 0 ? (
            <EmptyState
              title="No signals match these filters"
              hint="Loosen a filter or widen the time window."
              glyph="search"
              action={
                activeFilters > 0 ? (
                  <button className="ctl" style={{ marginTop: 6 }} onClick={clear}>
                    Clear filters
                  </button>
                ) : undefined
              }
            />
          ) : (
            <div style={{ maxHeight: "calc(100vh - 220px)", overflowY: "auto" }}>
              <table className="tbl">
                <thead>
                  <tr>
                    <th style={{ width: 230 }}>signal_id</th>
                    <th
                      className="sortable nowrap"
                      onClick={() => setSortNew((s) => !s)}
                      style={{ width: 92 }}
                    >
                      time {sortNew ? "↓" : "↑"}
                    </th>
                    <th style={{ width: 104 }}>kind</th>
                    <th style={{ width: 116 }}>category</th>
                    <th style={{ width: 104 }}>source</th>
                    <th>name</th>
                    <th>summary</th>
                  </tr>
                </thead>
                <tbody>
                  {rows.map((r, i) => (
                    <tr
                      key={r.signalId ?? `${r.time}-${i}`}
                      className={sel && sel.signalId === r.signalId ? "sel" : ""}
                      onClick={() => setSel(r)}
                    >
                      <td>
                        {r.signalId ? (
                          <IdPill value={r.signalId} redacted={redacted} copyable={!redacted} max={180} />
                        ) : (
                          <span className="muted mono" style={{ fontSize: 11 }}>
                            —
                          </span>
                        )}
                      </td>
                      <td className="nowrap muted mono" suppressHydrationWarning style={{ fontSize: 11 }}>
                        {relTime(r.time)}
                      </td>
                      <td>
                        <Chip type="kind" value={r.kind} size="sm" />
                      </td>
                      <td>{r.category ? <Chip type="category" value={r.category} size="sm" /> : null}</td>
                      <td>
                        {r.source ? <Chip type="source" value={r.source} size="sm" showIcon={false} /> : null}
                      </td>
                      <td className="cell-name mono" style={{ fontSize: 11.5 }}>
                        {r.name ?? ""}
                      </td>
                      <td className="cell-summary">{r.summary ?? ""}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </div>
      </div>

      {sel ? <Drawer row={sel} redacted={redacted} onClose={() => setSel(null)} /> : null}
    </div>
  );
}

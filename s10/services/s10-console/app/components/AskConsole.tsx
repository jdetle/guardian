/* ============================================================================
   s10 Console — Ask (client). A constrained NL-style surface: rather than run
   arbitrary user text against the admin key, the prompt filters a fixed list of
   safe, server-validated query templates. Picking one calls the `runAsk` server
   action; the result shape auto-selects a chart from the fixed vocabulary.
   Pinned tiles are local board state.
   ============================================================================ */
"use client";

import Link from "next/link";
import { useSearchParams } from "next/navigation";
import { useState, useTransition } from "react";

import { AreaChart, BarChart, SkeletonChart, StatBig, EmptyState } from "@/app/components/charts";
import { Chip } from "@/app/components/chips";
import { Icon } from "@/app/components/Icon";
import { runAsk } from "@/app/(console)/ask/actions";
import { ASK_TEMPLATES, type AskResult, type AskTemplateId } from "@/app/(console)/ask/templates";
import { ROLES, fmtDay, fmtHour, tenantName, type RoleKey } from "@/lib/enums";

const CHART_REASON: Record<string, string> = {
  area: "time-bucketed result → area",
  line: "time-bucketed result → line",
  bar: "one categorical dimension → bar",
  stat: "single number → stat tile",
};
const CHART_ICON: Record<string, string> = {
  area: "metric",
  line: "signals",
  bar: "admin",
  stat: "spark",
};

function ResultChart({ result }: { result: AskResult }) {
  if (result.chart === "area" || result.chart === "line") {
    const points = result.points ?? [];
    if (points.length === 0) return <EmptyState title="No data in this window" glyph="empty" />;
    const series = [{ key: "count", label: "count", c: "var(--c-slate)" }];
    const data = points.map((p) => ({ t: p.t, count: p.count }));
    return (
      <AreaChart
        data={data}
        series={series}
        visible={{ count: true }}
        height={240}
        mode={result.chart === "area" ? "area" : "line"}
        xfmt={result.bucket === "day" ? fmtDay : fmtHour}
      />
    );
  }
  if (result.chart === "bar") {
    return (result.bars ?? []).length ? (
      <div style={{ padding: "4px 0" }}>
        <BarChart data={result.bars} />
      </div>
    ) : (
      <EmptyState title="No data in this window" glyph="empty" />
    );
  }
  if (result.chart === "stat") {
    return <StatBig value={result.value ?? 0} unit={result.unit} />;
  }
  return null;
}

type Pin = { id: number; title: string; result: AskResult };

export function AskConsole({
  scope,
  win,
  traceId,
}: {
  scope: { role: RoleKey; tenant: string };
  win: string;
  traceId?: string;
}) {
  const [text, setText] = useState("");
  const [active, setActive] = useState<{ id: AskTemplateId; label: string } | null>(null);
  const [result, setResult] = useState<AskResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [pinned, setPinned] = useState<Pin[]>([]);
  const [pending, start] = useTransition();

  const templates = ASK_TEMPLATES.filter(
    (t) => !("needsTrace" in t && t.needsTrace) || !!traceId,
  );
  const filtered = text.trim()
    ? templates.filter((t) => t.label.toLowerCase().includes(text.toLowerCase().trim()))
    : templates;

  const run = (id: AskTemplateId, label: string) => {
    setActive({ id, label });
    setError(null);
    start(async () => {
      try {
        const r = await runAsk({
          templateId: id,
          win,
          tenant: scope.tenant,
          role: scope.role,
          traceId,
        });
        setResult(r);
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
        setResult(null);
      }
    });
  };

  const pin = () => {
    if (!result || !active) return;
    setPinned((p) => [...p, { id: Date.now(), title: active.label, result }]);
  };

  const chart = result?.chart ?? "bar";
  const sp = useSearchParams();
  const signalsAskHref = (() => {
    const q = new URLSearchParams(sp.toString());
    q.set("role", scope.role);
    q.set("tenant", scope.tenant);
    q.set("win", win);
    return `/signals?${q.toString()}`;
  })();

  return (
    <div className="page fade-in" style={{ maxWidth: 1180 }}>
      <div className="eyebrow">Ask · constrained query → visualization</div>
      <h1 className="page-h1">Ask</h1>
      <nav className="site-nav">{[["Top pages","paths"],["Referring domains","refs"],["Landing pages and goal conversions","landing"]].map(([label,id])=><Link key={id} href={"/analytics?"+new URLSearchParams({...scope,win})+"#"+id}>{label} →</Link>)}</nav>
      <p className="page-lede">
        Pick a query template; s10 runs it within your role scope and auto-selects a chart from a
        fixed vocabulary based on the result shape. Free-form text never runs against the admin key —
        it only filters the safe templates below.
      </p>
      <div className="panel" style={{ marginBottom: 16, padding: "12px 14px" }}>
        <p style={{ margin: 0, fontSize: 13 }}>
          Natural-language analysis (Sonnet, tool-gated) lives on{" "}
          <Link href={signalsAskHref}>Signals Explorer</Link> — operator scope, optional{" "}
          <span className="mono">?beta=1</span>. This page stays template-only for audit-safe demos.
        </p>
      </div>

      <div className="ask-prompt" style={{ margin: "16px 0 10px" }}>
        <Icon name="ask" size={18} style={{ color: "var(--mustard)" }} />
        <input
          placeholder="Filter templates…"
          value={text}
          onChange={(e) => setText(e.target.value)}
        />
        {text ? (
          <span className="x-btn" onClick={() => setText("")}>
            <Icon name="close" size={15} />
          </span>
        ) : null}
      </div>

      <div className="row wrap" style={{ gap: 7, marginBottom: 18 }}>
        <span className="muted" style={{ fontSize: 11, marginRight: 2 }}>
          templates
        </span>
        {filtered.map((t) => (
          <button
            key={t.id}
            className={"example-chip" + (active?.id === t.id ? " on" : "")}
            onClick={() => run(t.id, t.label)}
          >
            {t.label}
          </button>
        ))}
        {filtered.length === 0 ? (
          <span className="muted" style={{ fontSize: 11 }}>
            no matching template
          </span>
        ) : null}
      </div>

      {!active ? (
        <div className="panel">
          <EmptyState
            glyph="ask"
            title="Pick a template to begin"
            hint="Results render as an area chart, a bar chart, or a stat tile — whichever fits the answer shape."
          />
        </div>
      ) : (
        <div className="panel" style={{ overflow: "hidden" }}>
          <div className="panel-head">
            <span className="panel-title">{pending ? "Running…" : "Result"}</span>
            {!pending && result ? (
              <span
                className="chip sm"
                style={{ ["--chip-c" as string]: "var(--c-teal)", marginLeft: 4 }}
              >
                <Icon name={CHART_ICON[chart]} size={11} />
                auto-selected · {CHART_REASON[chart]}
              </span>
            ) : null}
            <div className="spacer" />
            {!pending && result ? (
              <button className="ctl" onClick={pin}>
                <Icon name="pin" size={13} /> Pin to board
              </button>
            ) : null}
          </div>

          <div className="panel-pad" style={{ paddingTop: 8 }}>
            {pending ? (
              <SkeletonChart height={240} />
            ) : error ? (
              <div className="lockline">
                <Icon name="alert" size={12} /> {error}
              </div>
            ) : result ? (
              <ResultChart result={result} />
            ) : null}
          </div>

          {!pending && result ? (
            <div className="panel-foot" style={{ borderTop: "1px solid var(--line)" }}>
              <div className="scope-foot">
                <span className="chip sm" style={{ ["--chip-c" as string]: "var(--c-terracotta)" }}>
                  <Icon name="admin" size={10} />
                  {scope.role === "operator" ? "all tenants" : tenantName(scope.tenant)}
                </span>
                <span className="sf-sep">·</span>
                <span>
                  role <b style={{ color: "var(--ink)" }}>{ROLES[scope.role].label}</b>
                </span>
              </div>
            </div>
          ) : null}
        </div>
      )}

      <div className="row between" style={{ alignItems: "flex-end", margin: "26px 0 10px" }}>
        <div>
          <div className="eyebrow">Personal dashboard</div>
          <div style={{ fontFamily: "var(--font-display)", fontWeight: 650, fontSize: 16 }}>
            Pinned board
          </div>
        </div>
        <span className="muted" style={{ fontSize: 11 }}>
          {pinned.length === 0
            ? "pin a result to start"
            : `${pinned.length} tile${pinned.length > 1 ? "s" : ""}`}
        </span>
      </div>
      {pinned.length === 0 ? (
        <div className="panel" style={{ borderStyle: "dashed" }}>
          <EmptyState glyph="pin" title="Your board is empty" hint="Run a template, then Pin to board." />
        </div>
      ) : (
        <div className="board">
          {pinned.map((t) => (
            <div key={t.id} className="board-tile span2">
              <div className="tile-grip">
                <span
                  className="gbtn"
                  onClick={() => setPinned((p) => p.filter((x) => x.id !== t.id))}
                  title="Remove"
                >
                  <Icon name="close" size={12} />
                </span>
              </div>
              <div className="tile-h">
                <Icon name={CHART_ICON[t.result.chart]} size={12} /> {t.title}
              </div>
              <ResultChart result={t.result} />
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

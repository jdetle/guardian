import { ReusePreview } from "@/app/components/ReusePreview";
import { StartFeed } from "@/app/components/Guide";
import { Investigation } from "@/app/components/Investigation";
import { BarChart, DataTable, EmptyState, ErrorState, type BarDatum } from "@/app/components/charts";
import { AiOperationPanel } from "@/app/components/AiOperationPanel";
import { LlmOperationsPanel } from "@/app/components/LlmOperationsPanel";
import { GenerationsPanel } from "@/app/components/GenerationsPanel";
import { LlmGroupToggle } from "@/app/components/LlmGroupToggle";
import {goalFor} from "@/lib/siteGoals";
import { LlmSpendChart } from "@/app/components/LlmSpendChart";
import { StatTile } from "@/app/components/screen-bits";
import { nf, nfShort, resolveScope, tenantName, windowLabel } from "@/lib/enums";
import {
  fetchGenerationDetail,
  fetchGenerations,
  lookupProviderRequest,
  fetchLlmCost,
  evalTile,
  fetchLlmOperations,
  LLM_OPERATION_DIMS,
  queryEnvelopes,
  aggregateEnvelopes,
  type EnvelopeRow,
  type LlmCostDim,
  type Scope,
} from "@/lib/s10";

export const dynamic = "force-dynamic";

type SearchParams = Promise<Record<string, string | string[] | undefined>>;

// Small typed projectors. We NEVER spread envelope.attributes — only an explicit
// allowlist of fields reaches the page, so prompt/completion text (if a future
// producer ever emitted it) cannot surface here.
function obj(v: unknown): Record<string, unknown> {
  return v && typeof v === "object" ? (v as Record<string, unknown>) : {};
}
function str(v: unknown): string {
  return typeof v === "string" ? v : "";
}
function num(v: unknown): number {
  return typeof v === "number" && Number.isFinite(v) ? v : 0;
}
function usd(n: number): string {
  return `$${n.toFixed(n < 1 ? 4 : 2)}`;
}

const MODEL_COLORS = ["var(--c-olive)", "var(--c-slate)", "var(--c-iris)", "var(--c-mustard)", "var(--c-clay)"];

const GROUP_DIMS = ["model", "provider", "model_provider", "operation"] as const;
const GROUP_LABEL: Record<string, string> = {
  model: "model",
  provider: "provider",
  model_provider: "provider · model",
  operation: "operation",
};

export default async function LlmCostPage({ searchParams }: { searchParams: SearchParams }) {
  const raw = await searchParams;
  const sp = resolveScope(raw);
  const scope: Scope = { role: sp.role, tenant: sp.tenant };
  const crossTenant = sp.tenant==="all";
  const winLabel = windowLabel(sp.win);
  const range = { fromMs: sp.fromMs, toMs: sp.toMs };
  // Group-by lives in the URL (`lg`) — validated against the fixed dim set so
  // only enum values reach the backend.
  const lg: LlmCostDim = GROUP_DIMS.find((d) => d === raw.lg) ?? "model";
  const operationGroup = LLM_OPERATION_DIMS.find((dim) => dim === raw.og) ?? "service";
  const tab = raw.tab === "generations" ? "generations" : "overview";

  // Preserve scope/window params on tab links; drop the tab key itself.
  const baseParams = new URLSearchParams();
  for (const [k, val] of Object.entries(raw)) {
    if (["tab", "generation", "provider_request_id"].includes(k) || val == null) continue;
    baseParams.set(k, Array.isArray(val) ? (val[0] ?? "") : val);
  }
  const baseQs = baseParams.toString();
  const tabHref = (t: string) =>
    t === "overview"
      ? `/llm${baseQs ? `?${baseQs}` : ""}`
      : `/llm?${baseQs ? `${baseQs}&` : ""}tab=${t}`;

  const service = str(raw.service);
  const release = str(raw.release);
  const operation = str(raw.operation);
  const issue = str(raw.issue);
  const from = Number(raw.from);
  const to = Number(raw.to);
  const cohortRange =
    Number.isSafeInteger(from) && Number.isSafeInteger(to) && from > 0 && to > from &&
    to - from <= 30 * 86_400_000
      ? { fromMs: from, toMs: to }
      : range;

  const cohort = [service, operation, release].filter(Boolean).join(" / ");
  const requestedOffset = Number(raw.offset);
  const offset = Number.isSafeInteger(requestedOffset) ? Math.max(0, requestedOffset) : 0;
  const pageSize = 100;
  const generationId = tab === "generations" && typeof raw.generation === "string" ? raw.generation : undefined;
  const requestId = tab === "generations" && typeof raw.provider_request_id === "string" ? raw.provider_request_id : undefined;
  const [generations, detail, match] = await Promise.all([
    tab === "generations"
      ? fetchGenerations({
          ...cohortRange, service, release, operation, issue, limit: pageSize + 1, offset,
        }, scope).catch((error: unknown) => ({
          error: error instanceof Error ? error.message : String(error),
        }))
      : [],
    generationId ? fetchGenerationDetail(generationId, scope).catch(() => null) : null,
    requestId && sp.tenant !== "all" ? lookupProviderRequest(requestId, scope).catch(() => "unavailable" as const) : null,
  ]);
  const page = Array.isArray(generations) ? generations.slice(0, pageSize) : [];
  const selectedRows = detail
    ? [detail.generation, ...page.filter((g) => g.signal_id !== detail.generation.signal_id)]
    : page;
  const matchHref = match && typeof match === "object"
    ? `/llm?${new URLSearchParams({ ...Object.fromEntries(baseParams), tab, generation: match.matched_signal_id })}`
    : undefined;
  const lookupMessage = match === "not_found" ? "No matching attempt in this tenant."
    : match === "ambiguous" ? "Multiple attempts in this tenant have that request ID."
    : match === "unavailable" ? "Provider request lookup is unavailable." : null;
  const pageHref = (nextOffset: number) => {
    const params = new URLSearchParams(baseQs);
    params.set("offset", String(nextOffset));
    return `/llm?${params.toString()}&tab=generations`;
  };

  const overview = tab === "overview";
  const showSummary = overview || !(cohort || issue);
  const [rollup, daily, recent, evals, evalByName, operations] = await Promise.all([
    showSummary ? fetchLlmCost({ ...range, groupBy: lg, limit: 50 }, scope).catch(() => null) : null,
    overview ? fetchLlmCost({ ...range, groupBy: "day", limit: 366 }, scope).catch(() => null) : null,
    overview ? queryEnvelopes({ ...range, kind: "event", name: "ai.usage", limit: 50, order: "newest" }, scope).catch(
      () => [] as EnvelopeRow[],
    ) : [],
    showSummary ? evalTile(range, scope) : null,
    overview ? aggregateEnvelopes({ ...range, kind: "eval", limit: 50 }, "name", scope).catch(() => []) : [],
    !showSummary ? null : fetchLlmOperations({ ...range, groupBy: operationGroup }, scope).catch(() => null),
  ]);

  const goal=overview&&sp.tenant!=="all"?await goalFor(sp.tenant):"";
  const completions=goal?await aggregateEnvelopes({...range,kind:"event",name:goal},"kind",scope).then(rows=>rows[0]?.count).catch(()=>undefined):undefined;
  const totals = rollup?.totals ?? { calls: 0, total_tokens: 0, cost_usd: 0 };
  const modelBars: BarDatum[] = (rollup?.rows ?? []).map((r, i) => ({
    key: r.key || "(unknown)",
    count: r.cost_usd,
    c: MODEL_COLORS[i % MODEL_COLORS.length],
  }));
  const spendPoints = (daily?.rows ?? []).map((r) => ({ day: r.key, cost: r.cost_usd }));

  // Recent ai.usage rows — allowlisted projection only. Each field falls back
  // to `body` because early emitters (rust-blog) shipped tokens/ai.* keys
  // there; never spread attributes or body wholesale.
  const usageRows: (string | number)[][] = recent.map((row) => {
    const env = obj(row.envelope);
    const attrs = obj(env.attributes);
    const meas = obj(env.measurements);
    const body = obj(env.body);
    return [
      str(env.occurred_at) || new Date(row.ingested_at_ms).toISOString(),
      str(attrs["ai.model"]) || str(body["ai.model"]) || "—",
      str(attrs["ai.provider"]) || str(body["ai.provider"]) || "—",
      nf(num(meas.total_tokens) || num(body.total_tokens)),
      usd(num(meas.cost_usd) || num(body.cost_usd)),
    ];
  });

  const evalBars: BarDatum[] = (evalByName ?? []).map((g, i) => ({
    key: g.key || "(unnamed)",
    count: g.count,
    c: MODEL_COLORS[i % MODEL_COLORS.length],
  }));

  return (
    <div className="page fade-in">
      <div className="row between" style={{ alignItems: "flex-end", marginBottom: 16 }}>
        <div>
          <div className="eyebrow">LLM · {crossTenant ? "all tenants" : tenantName(sp.tenant)}</div>
          <h1 className="page-h1">LLM cost</h1>
          <p className="page-lede">
            Spend, tokens, and eval outcomes from <code>ai.usage</code> events and{" "}
            <code>ai.generation</code> spans across {winLabel}. Costs without a recorded{" "}
            <code>cost_usd</code> are estimated from <code>pricing.yaml</code>. The overview is
            aggregates-only; the generations tab carries scrubbed prompt/completion text,
            role-gated server-side.
          </p>
        </div>
        <span className="chip" style={{ ["--chip-c" as string]: "var(--ok)" }}>
          <span className="chip-dot" />
          live · {winLabel}
        </span>
      </div>

      <div className="row" style={{ gap: 6, marginBottom: 14 }}>
        <a className={`ctl${tab === "overview" ? " primary" : ""}`} href={tabHref("overview")}>
          overview
        </a>
        <a
          className={`ctl${tab === "generations" ? " primary" : ""}`}
          href={tabHref("generations")}
        >
          generations
        </a>
      </div>

      {showSummary ? (
      <div className="grid" style={{ gridTemplateColumns: "repeat(4, 1fr)", marginBottom: 14 }}>
        <StatTile label="Total spend" icon="ask" value={usd(totals.cost_usd)} accent="var(--c-olive)" sub={<span className="muted">{goal&&completions&&rollup?usd(totals.cost_usd/completions)+" per "+goal:winLabel+" window"}</span>} />
        <StatTile label="Total tokens" icon="signals" value={nfShort(totals.total_tokens)} sub={<span className="muted">input + output</span>} />
        <StatTile label="LLM calls" icon="database" value={nf(totals.calls)} sub={<span className="muted">ai.usage events</span>} />
        <StatTile label="Eval pass rate" icon="bug" value={evals?.value ?? "—"} sub={<span className="muted">{evals?.detail}</span>} />
      </div>
      ) : null}

      {overview && <ReusePreview />}
      {!showSummary ? null : <LlmOperationsPanel report={operations} groupBy={operationGroup} baseQs={baseQs} tab={tab} />}

      {tab === "generations" ? (
        <>
          <form action="/llm" method="get" className="row" style={{ gap: 8, flexWrap: "wrap", marginBottom: 14 }}>
            <input type="hidden" name="tab" value="generations" />
            {[...baseParams].map(([key, value]) => <input key={key} type="hidden" name={key} value={value} />)}
            <label htmlFor="provider-request-id">Provider request ID</label>
            <input id="provider-request-id" className="ctl" name="provider_request_id" defaultValue={requestId} required />
            <button type="submit" className="ctl" disabled={sp.tenant === "all"}>Find attempt</button>
            {sp.tenant === "all" && <span className="muted">Select a tenant to search.</span>}
          </form>
          {lookupMessage && <p role="status">{lookupMessage}</p>}
          {match && typeof match === "object" && (
            <>
              <AiOperationPanel operation={match.operation_trace} selectedId={match.matched_signal_id} selectedHref={matchHref} />
              <Investigation step={match.operation_trace?.steps.find(s => s.signal_id === match.matched_signal_id)}
                scope={scope} range={cohortRange} requestId={requestId} />
            </>
          )}
          {generationId && (detail
            ? <AiOperationPanel operation={detail.operation_trace ?? null} selectedId={generationId} />
            : <p role="status">Could not load this generation.</p>)}
          {cohort || issue ? <p className="page-lede">{cohort || `Issue ${issue}`}</p> : null}
          {Array.isArray(generations) ? (
            <>
              <GenerationsPanel rows={selectedRows} baseQs={baseQs} selected={detail?.generation.signal_id} />
              <div className="row" style={{ gap: 6, marginTop: 14 }}>
                {offset > 0 ? <a className="ctl" href={pageHref(Math.max(0, offset - pageSize))}>Previous</a> : null}
                {generations.length > pageSize ? <a className="ctl" href={pageHref(offset + pageSize)}>More attempts</a> : null}
              </div>
            </>
          ) : <ErrorState message={generations.error} />}
        </>
      ) : (
        <>
      {!spendPoints.length && !modelBars.length && !evalBars.length && !usageRows.length ? (
        <div className="panel panel-pad">
          <EmptyState
            glyph="empty"
            title="No AI usage in this window"
            hint="Try a longer window in the top bar."
            action={<StartFeed id="ai" />}
          />
        </div>
      ) : (
        <>
      <div className="panel" style={{ marginBottom: 14 }}>
        <div className="panel-head">
          <span className="panel-title">Daily spend</span>
          <div className="spacer" />
          <span className="muted" style={{ fontSize: 11 }}>{spendPoints.length} days · USD</span>
        </div>
        <div className="panel-pad">
          {spendPoints.length ? (
            <LlmSpendChart points={spendPoints} />
          ) : (
            <EmptyState title="No LLM spend in this window" glyph="empty" />
          )}
        </div>
      </div>

      <div className="grid" style={{ gridTemplateColumns: "1fr 1fr", marginBottom: 14 }}>
        <div className="panel">
          <div className="panel-head">
            <span className="panel-title">Cost by {GROUP_LABEL[lg]}</span>
            <div className="spacer" />
            <LlmGroupToggle active={lg} />
          </div>
          <div className="panel-pad">
            {modelBars.length ? <BarChart data={modelBars} fmt="usd" /> : <EmptyState title="No LLM signals yet" glyph="empty" />}
          </div>
        </div>
        <div className="panel">
          <div className="panel-head">
            <span className="panel-title">Evals by name</span>
            <div className="spacer" />
            <span className="muted" style={{ fontSize: 11 }}>{evalBars.length} suites</span>
          </div>
          <div className="panel-pad">
            {evalBars.length ? <BarChart data={evalBars} /> : <EmptyState title="No eval signals yet" glyph="empty" />}
          </div>
        </div>
      </div>

      <div className="panel">
        <div className="panel-head">
          <span className="panel-title">Recent LLM calls</span>
          <div className="spacer" />
          <span className="muted" style={{ fontSize: 11 }}>{usageRows.length} rows · model / provider / tokens / cost only</span>
        </div>
        <div className="panel-pad">
          {usageRows.length ? (
            <DataTable data={{ cols: ["time", "model", "provider", "tokens", "cost"], rows: usageRows }} />
          ) : (
            <EmptyState title="No ai.usage signals in this window" glyph="empty" />
          )}
        </div>
      </div>
        </>
      )}
        </>
      )}
    </div>
  );
}

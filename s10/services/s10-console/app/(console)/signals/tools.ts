/* ============================================================================
   Anthropic tool schemas + handlers for the Signals Ask surface.

   The four data tools wrap lib/s10 helpers — Sonnet can read aggregate
   statistics, fetch timeseries, sample a small set of envelopes (post-scrub,
   IDs stripped) and list tenants. There is no `query_envelopes` tool that
   returns full rows by design — see the design discussion attached to the
   stack. To deliver the result Sonnet MUST call `produce_report`; that's
   how the server forces structured output without freeform code execution.

   Tools live in a separate file from actions.ts so the test suite can import
   the schema list without dragging in the "use server" boundary.
   ============================================================================ */

import type { Anthropic } from "@anthropic-ai/sdk";

import {
  aggregateEnvelopes,
  fetchCorrelation,
  fetchTimeseries,
  listTenants,
  queryEnvelopes,
  type EnvelopeRow,
  type Scope,
} from "@/lib/s10";

// ── chart spec contract ─────────────────────────────────────────────────────
// "Sonnet decides which chart kind to return without freeform code execution"
// = enforce the discriminated-union via the produce_report tool's input_schema.
// Beta mode adds the semiotic_* kinds (D4).

export const ALWAYS_CHART_KINDS = ["area", "line", "bar", "stat", "table"] as const;
export const BETA_CHART_KINDS = [
  "semiotic_xy",
  "semiotic_ordinal",
  "semiotic_network",
  "semiotic_sankey",
  "semiotic_heatmap",
  "semiotic_scatter",
  "semiotic_violin",
  "semiotic_treemap",
] as const;

export type AlwaysChartKind = (typeof ALWAYS_CHART_KINDS)[number];
export type BetaChartKind = (typeof BETA_CHART_KINDS)[number];

export type AreaChartSpec = {
  kind: "area" | "line";
  series: { key: string; label: string; color?: string }[];
  points: { t: number; [k: string]: number }[];
  bucket?: "hour" | "day";
};
export type BarChartSpec = {
  kind: "bar";
  bars: { key: string; count: number; color?: string }[];
};
export type StatChartSpec = { kind: "stat"; value: number; unit?: string; label?: string };
export type TableChartSpec = {
  kind: "table";
  columns: string[];
  rows: (string | number | null)[][];
};
export type SemioticChartSpec = {
  kind: BetaChartKind;
  /** Free-form semiotic props — rendered only when beta=true. */
  props: Record<string, unknown>;
};

export type ChartSpec =
  | AreaChartSpec
  | BarChartSpec
  | StatChartSpec
  | TableChartSpec
  | SemioticChartSpec;

// ── tool catalog ────────────────────────────────────────────────────────────

export function buildToolCatalog(beta: boolean): Anthropic.Tool[] {
  const allowedChartKinds = beta
    ? [...ALWAYS_CHART_KINDS, ...BETA_CHART_KINDS]
    : [...ALWAYS_CHART_KINDS];

  return [
    {
      name: "aggregate",
      description:
        "Group envelopes by a single field and return counts. Use this for breakdowns by kind/category/source/tenant or for hour/day buckets to compute volume. Returns up to `limit` groups, sorted descending by count.",
      input_schema: {
        type: "object" as const,
        properties: {
          group_by: {
            type: "string",
            enum: ["tenant", "kind", "name", "hour", "day", "category"],
            description: "Field to group on. `hour` and `day` produce timeseries buckets.",
          },
          from_ms: { type: "number", description: "Window lower bound, epoch ms." },
          to_ms: { type: "number", description: "Window upper bound, epoch ms." },
          kind: {
            type: "string",
            description:
              "Optional kind filter (e.g. 'bug', 'event'). Use when the question is scoped to one signal kind.",
          },
          limit: { type: "number", description: "Group count cap. Default 50, max 200." },
        },
        required: ["group_by", "from_ms", "to_ms"],
      },
    },
    {
      name: "query_timeseries",
      description:
        "Continuous time-bucketed signal counts. Convenience wrapper around `aggregate` with group_by=hour|day that fills gaps with zeros so charts render cleanly across the whole window.",
      input_schema: {
        type: "object" as const,
        properties: {
          from_ms: { type: "number" },
          to_ms: { type: "number" },
          bucket: { type: "string", enum: ["hour", "day"] },
          kind: { type: "string", description: "Optional kind filter." },
        },
        required: ["from_ms", "to_ms", "bucket"],
      },
    },
    {
      name: "sample_envelopes",
      description:
        "Return up to 10 example envelope rows so you can see the shape of the data. PII is already scrubbed by the s10 backend; this tool additionally drops `signal_id` and any *_id field before returning. Use sparingly — for breakdowns, prefer `aggregate`.",
      input_schema: {
        type: "object" as const,
        properties: {
          from_ms: { type: "number" },
          to_ms: { type: "number" },
          kind: { type: "string", description: "Optional kind filter." },
          limit: { type: "number", description: "Row cap, max 10." },
        },
        required: ["from_ms", "to_ms"],
      },
    },
    {
      name: "list_tenants",
      description:
        "Return the set of tenants the current principal can see with their signal counts. Operator role sees all tenants; non-operator roles see only their own.",
      input_schema: {
        type: "object" as const,
        properties: {},
      },
    },
    {
      name: "correlate",
      description:
        "Pivot every signal sharing one trace_id or one distinct_id and return per-kind counts plus samples. Use for cohort questions that join LLM spend (ai.usage events), errors (bugs), and conversions for a single trace or user. distinct_id pivots are unavailable to viewer/query_key roles and will return an error you should relay plainly.",
      input_schema: {
        type: "object" as const,
        properties: {
          pivot: {
            type: "string",
            enum: ["trace_id", "distinct_id"],
            description: "Which identifier to correlate on.",
          },
          id: { type: "string", description: "The trace_id or distinct_id value." },
        },
        required: ["pivot", "id"],
      },
    },
    {
      name: "produce_report",
      description:
        "Deliver the final result to the user. You MUST call this exactly once when you have enough data to answer. Do not respond with free text — call this tool with a summary (1–3 short paragraphs) and an optional chart_spec the UI will render.",
      input_schema: {
        type: "object" as const,
        properties: {
          summary: {
            type: "string",
            description:
              "Natural-language report. 1–3 short paragraphs. Cite numbers from the tool results.",
          },
          chart_spec: {
            description:
              "Optional structured chart. Omit if a chart would not aid comprehension. The `kind` discriminator selects the shape; all other fields are interpreted by that shape.",
            type: ["object", "null"],
            properties: {
              kind: { type: "string", enum: allowedChartKinds },
            },
            required: ["kind"],
            additionalProperties: true,
          },
        },
        required: ["summary"],
      },
    },
  ];
}

// ── server-side handlers ────────────────────────────────────────────────────

const MAX_AGGREGATE_LIMIT = 200;
const MAX_SAMPLE_LIMIT = 10;

function clampMs(v: unknown, fallback: number): number {
  return typeof v === "number" && Number.isFinite(v) && v > 0 ? Math.floor(v) : fallback;
}

function stripEnvelopeIds(row: EnvelopeRow): Record<string, unknown> {
  const cleaned: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(row)) {
    if (k === "signal_id" || /_id$/i.test(k)) continue;
    cleaned[k] = v;
  }
  // Drop envelope.identity wholesale — even hashed distinct_ids leave a trail.
  if (cleaned.envelope && typeof cleaned.envelope === "object") {
    const env = { ...(cleaned.envelope as Record<string, unknown>) };
    delete env.identity;
    cleaned.envelope = env;
  }
  return cleaned;
}

export type ToolHandlerCtx = { scope: Scope; nowMs: number };

export type ToolCall = {
  name: string;
  input: Record<string, unknown>;
  /** Up to ~200 chars of the JSON result — kept lean so traces don't bloat the response. */
  result_preview: string;
  ms: number;
};

export type RunToolResult = { content: string; trace: ToolCall };

export async function runDataTool(
  name: string,
  rawInput: Record<string, unknown>,
  ctx: ToolHandlerCtx,
): Promise<RunToolResult> {
  const t0 = Date.now();
  let content: unknown;
  try {
    switch (name) {
      case "aggregate": {
        const fromMs = clampMs(rawInput.from_ms, ctx.nowMs - 24 * 3_600_000);
        const toMs = clampMs(rawInput.to_ms, ctx.nowMs);
        const limit = Math.min(
          MAX_AGGREGATE_LIMIT,
          typeof rawInput.limit === "number" ? rawInput.limit : 50,
        );
        const groupBy = String(rawInput.group_by ?? "kind") as
          | "tenant"
          | "kind"
          | "name"
          | "hour"
          | "day"
          | "category";
        const kind = typeof rawInput.kind === "string" ? rawInput.kind : undefined;
        const groups = await aggregateEnvelopes(
          { fromMs, toMs, limit, kind },
          groupBy,
          ctx.scope,
        );
        content = { group_by: groupBy, groups };
        break;
      }
      case "query_timeseries": {
        const fromMs = clampMs(rawInput.from_ms, ctx.nowMs - 24 * 3_600_000);
        const toMs = clampMs(rawInput.to_ms, ctx.nowMs);
        const bucket = (rawInput.bucket === "day" ? "day" : "hour") as "day" | "hour";
        const kind = typeof rawInput.kind === "string" ? rawInput.kind : undefined;
        const points = await fetchTimeseries({ fromMs, toMs, bucket, kind }, ctx.scope);
        content = { bucket, points };
        break;
      }
      case "sample_envelopes": {
        const fromMs = clampMs(rawInput.from_ms, ctx.nowMs - 24 * 3_600_000);
        const toMs = clampMs(rawInput.to_ms, ctx.nowMs);
        const kind = typeof rawInput.kind === "string" ? rawInput.kind : undefined;
        const limit = Math.min(
          MAX_SAMPLE_LIMIT,
          typeof rawInput.limit === "number" ? rawInput.limit : 5,
        );
        const rows = await queryEnvelopes({ fromMs, toMs, kind, limit }, ctx.scope);
        content = { rows: rows.map(stripEnvelopeIds) };
        break;
      }
      case "list_tenants": {
        const tenants = await listTenants(ctx.scope);
        content = { tenants };
        break;
      }
      case "correlate": {
        const pivot = rawInput.pivot === "distinct_id" ? "distinct_id" : "trace_id";
        const id = typeof rawInput.id === "string" ? rawInput.id.slice(0, 200) : "";
        if (!id) {
          content = { error: "missing_id" };
          break;
        }
        // RBAC degradation: identity pivots are operator/tenant_admin only.
        // Block before any fetch so a viewer can't probe identities. trace_id is
        // allowed for all roles — the backend still scopes it to the tenant.
        const canPivotIdentity = ctx.scope.role === "operator" || ctx.scope.role === "tenant_admin";
        if (pivot === "distinct_id" && !canPivotIdentity) {
          content = {
            error:
              "distinct_id correlation requires operator or tenant_admin; viewers cannot pivot on identity",
          };
          break;
        }
        const fromMs = clampMs(rawInput.from_ms, ctx.nowMs - 24 * 3_600_000);
        const toMs = clampMs(rawInput.to_ms, ctx.nowMs);
        const result = await fetchCorrelation({ pivot, id, fromMs, toMs }, ctx.scope);
        // Strip identifiers from every sampled row before the model sees them.
        const by_kind: Record<string, unknown[]> = {};
        for (const [kind, rows] of Object.entries(result.by_kind)) {
          by_kind[kind] = rows.map(stripEnvelopeIds);
        }
        content = { anchor: result.anchor, by_kind, summary: result.summary };
        break;
      }
      default:
        throw new Error(`unknown_data_tool:${name}`);
    }
  } catch (e) {
    content = { error: e instanceof Error ? e.message : String(e) };
  }
  const stringified = JSON.stringify(content);
  const trace: ToolCall = {
    name,
    input: rawInput,
    result_preview: stringified.slice(0, 200),
    ms: Date.now() - t0,
  };
  return { content: stringified, trace };
}

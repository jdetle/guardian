"use server";

/* ============================================================================
   askSonnet — server action that drives a tool-using Sonnet loop over s10
   data. User-facing entry point for the Signals Ask surface.

   SECURITY:
   - The Anthropic API key never reaches the client. It is read here from env
     and used only to construct the SDK call.
   - Sonnet has no `query_envelopes` tool by default — only aggregates, time
     series, a 10-row scrubbed sample, and tenant listing. There is no path
     for arbitrary admin queries through this surface.
   - `produce_report` is the only way the loop terminates with output. Free
     text from Sonnet that does NOT call produce_report is rejected as an
     error — the model cannot exfiltrate via "just respond with…".
   - Per-request budget: input prompt ≤ 4000 chars, ≤ 5 tool rounds, ≤ 2000
     output tokens. Exceeding any of these returns a structured error.
   ============================================================================ */

import type { Anthropic } from "@anthropic-ai/sdk";

import {
  cachedSystem,
  getAnthropicClient,
  MAX_OUTPUT_TOKENS,
  MAX_PROMPT_CHARS,
  MAX_TOOL_ROUNDS,
  SONNET_MODEL,
} from "@/lib/sonnet";
import { randomUUID } from "node:crypto";

import { s10AnthropicKey, s10SonnetMock } from "@/lib/env";
import { ROLES, windowRange, type RoleKey } from "@/lib/enums";
import { aiGeneration } from "@/lib/ingest";
import { estimateCostUsd } from "@/lib/llm-cost";
import type { Scope } from "@/lib/s10";

import {
  buildToolCatalog,
  runDataTool,
  type ChartSpec,
  type ToolCall,
} from "./tools";

export type AskReport = {
  summary: string;
  chart_spec: ChartSpec | null;
  trace: ToolCall[];
};

export type AskInput = {
  prompt: string;
  role: RoleKey;
  tenant: string;
  win: string;
  beta?: boolean;
};

const SYSTEM_PROMPT = `You are the Ask surface of the s10 Signals Explorer console.

You answer the user's natural-language question about telemetry by calling
exactly the tools listed below. You may not respond with free text — to
deliver an answer you must call \`produce_report\` exactly once.

Rules:
- Use \`aggregate\` for breakdowns by kind / category / source / tenant /
  name, and for hour/day volume bucketing.
- Use \`query_timeseries\` when the question is "over time" — it returns a
  zero-filled hourly or daily series the UI can chart cleanly.
- Use \`sample_envelopes\` sparingly — only when seeing actual row shape
  helps you answer (e.g. "what are the errors?"). It is capped at 10 rows
  and has all identifiers stripped.
- Use \`list_tenants\` only if the question is about which tenants exist or
  their relative volume.
- Use \`correlate\` to pivot every signal sharing one trace_id or distinct_id
  (cohort questions joining LLM spend, errors, and conversions). distinct_id
  pivots are unavailable to viewer/query_key roles and return an error you
  should relay plainly.
- Then call \`produce_report\` with a short summary (1–3 paragraphs, cite
  numbers from the tool results) and a chart_spec when a chart genuinely aids
  comprehension. Omit chart_spec if a table or stat would be redundant given
  the prose.

Chart kinds available in this request: see the produce_report schema. If the
schema lists semiotic_* kinds, you may pick those for richer visualizations;
if not, restrict yourself to area/line/bar/stat/table.

When emitting a chart_spec, follow these shapes per kind:
- area / line:    { kind, series: [{key, label, color?}], points: [{t, <key>: number}], bucket? }
- bar:            { kind: "bar", bars: [{key, count, color?}] }
- stat:           { kind: "stat", value: number, unit?, label? }
- table:          { kind: "table", columns: ["c1","c2"], rows: [[v,v], [v,v]] }
- semiotic_xy:    { kind, props: { data: [{x, y, series?}], xLabel?, yLabel? } }
- semiotic_ordinal: { kind, props: { data: [{category, value, color?}] } }
- semiotic_network: { kind, props: { nodes: [{id, label?}], edges: [{source, target}] } }
- semiotic_sankey:  { kind, props: { nodes: [{id, label?}], edges: [{source, target, value}] } }  — ordered/acyclic flows (funnels, page paths)
- semiotic_heatmap: { kind, props: { data: [{x, y, value}], colorScheme? } }  — 2-D density; x and y are category labels (e.g. weekday × hour)
- semiotic_scatter: { kind, props: { data: [{x, y, size?, group?}], xLabel?, yLabel? } }  — two measures (e.g. issue count vs affected users)
- semiotic_violin:  { kind, props: { data: [{category, value}] } }  — distribution per category; one row per observation
- semiotic_treemap: { kind, props: { data: { name, value?, children: [{name, value}] } } }  — hierarchical breakdown; a single root object, not an array

Be terse. The user reads this on a dashboard, not a blog.`;

function mockReport(input: AskInput): AskReport {
  // Deterministic canned response for the Playwright harness + dev runs without
  // an API key. Keeps the UX path exercised end-to-end without burning credits.
  const { fromMs, toMs } = windowRange(input.win);
  const span = Math.max(1, Math.round((toMs - fromMs) / 3_600_000));
  return {
    summary: `(mock) You asked: "${input.prompt}". In the last ~${span}h on tenant ${input.tenant} (role ${input.role}), the most active signal kind was \`event\`. This is a deterministic mock — set ANTHROPIC_API_KEY to enable the real Sonnet path.`,
    chart_spec: {
      kind: "bar",
      bars: [
        { key: "event", count: 42, color: "var(--c-olive)" },
        { key: "page", count: 28, color: "var(--c-slate)" },
        { key: "bug", count: 4, color: "var(--c-clay)" },
      ],
    },
    trace: [{ name: "(mock)", input: {}, result_preview: "deterministic mock", ms: 0 }],
  };
}

function reject(reason: string, trace: ToolCall[] = []): AskReport {
  return { summary: `Ask was rejected: ${reason}.`, chart_spec: null, trace };
}

export async function askSonnet(input: AskInput): Promise<AskReport> {
  // ── 1. Input validation ────────────────────────────────────────────────
  const promptText = (input.prompt ?? "").trim();
  if (promptText.length === 0) return reject("empty prompt");
  if (promptText.length > MAX_PROMPT_CHARS) {
    return reject(`prompt over ${MAX_PROMPT_CHARS} chars`);
  }
  const role: RoleKey = ROLES[input.role] ? input.role : "operator";
  const beta = input.beta === true;
  const scope: Scope = { role, tenant: input.tenant || "all" };

  // ── 2. Mock / not-configured short-circuits ────────────────────────────
  if (s10SonnetMock()) return mockReport(input);
  if (!s10AnthropicKey()) return reject("Sonnet is not configured (ANTHROPIC_API_KEY unset)");

  // ── 3. Conversation init ───────────────────────────────────────────────
  const client = getAnthropicClient();
  const tools = buildToolCatalog(beta);
  const nowMs = Date.now();
  const { fromMs, toMs } = windowRange(input.win, nowMs);

  const userContext = `Current request:
- role: ${role} (${ROLES[role].cap})
- tenant filter: ${scope.tenant}
- window: ${input.win}  (from_ms=${fromMs}, to_ms=${toMs})
- now_ms: ${nowMs}
- beta visualizations: ${beta ? "ENABLED — semiotic_* chart kinds available" : "disabled"}

User question:
${promptText}`;

  const messages: Anthropic.MessageParam[] = [{ role: "user", content: userContext }];
  const trace: ToolCall[] = [];
  // One trace per Ask invocation; each LLM round-trip is a generation span
  // under it (32-hex trace id / 16-hex span ids, W3C-shaped).
  const askTraceId = randomUUID().replace(/-/g, "");

  // ── 4. Tool loop ───────────────────────────────────────────────────────
  for (let round = 0; round < MAX_TOOL_ROUNDS; round += 1) {
    let response: Anthropic.Message;
    const roundStartedAt = Date.now();
    try {
      response = await client.messages.create({
        model: SONNET_MODEL,
        max_tokens: MAX_OUTPUT_TOKENS,
        system: cachedSystem(SYSTEM_PROMPT),
        tools,
        messages,
        thinking: { type: "adaptive" },
      });
    } catch (e) {
      // Surface a clean error to the UI without leaking the raw upstream.
      const msg = e instanceof Error ? e.message : String(e);
      void aiGeneration({
        provider: "anthropic",
        model: SONNET_MODEL,
        operation: "ask.sonnet",
        inputTokens: 0,
        outputTokens: 0,
        startedAtMs: roundStartedAt,
        endedAtMs: Date.now(),
        status: "error",
        traceId: askTraceId,
        spanId: randomUUID().replace(/-/g, "").slice(0, 16),
      });
      return reject(`Anthropic API error — ${msg.slice(0, 200)}`, trace);
    }

    // Dogfood: emit one ai.generation span per LLM round-trip (fire-and-
    // forget). Prompt/completion text rides along — ingest scrubs it and the
    // generations endpoint role-gates it (see aiGeneration in lib/ingest.ts).
    const inTok = response.usage?.input_tokens ?? 0;
    const outTok = response.usage?.output_tokens ?? 0;
    const completionText = response.content
      .filter((b): b is Anthropic.TextBlock => b.type === "text")
      .map((b) => b.text)
      .join("\n");
    void aiGeneration({
      provider: "anthropic",
      model: SONNET_MODEL,
      operation: "ask.sonnet",
      inputTokens: inTok,
      outputTokens: outTok,
      costUsd: estimateCostUsd(SONNET_MODEL, inTok, outTok),
      startedAtMs: roundStartedAt,
      endedAtMs: Date.now(),
      traceId: askTraceId,
      spanId: randomUUID().replace(/-/g, "").slice(0, 16),
      prompt: round === 0 ? promptText : undefined,
      completion: completionText || undefined,
    });

    const toolUses = response.content.filter(
      (b): b is Anthropic.ToolUseBlock => b.type === "tool_use",
    );

    // 4a. Did Sonnet call produce_report? That's the terminal state.
    const report = toolUses.find((t) => t.name === "produce_report");
    if (report) {
      const reportInput = report.input as Record<string, unknown>;
      const summary =
        typeof reportInput.summary === "string" && reportInput.summary.trim().length > 0
          ? reportInput.summary
          : "(Sonnet returned an empty summary.)";
      const chart_spec = (reportInput.chart_spec ?? null) as ChartSpec | null;
      trace.push({
        name: "produce_report",
        input: reportInput,
        result_preview: summary.slice(0, 200),
        ms: 0,
      });
      return { summary, chart_spec, trace };
    }

    // 4b. No tool calls at all? Sonnet broke the contract — reject.
    if (toolUses.length === 0) {
      return reject(
        "Sonnet returned free text instead of calling produce_report. This usually means the question is out of scope for the available tools.",
        trace,
      );
    }

    // 4c. Run every data-tool call this round, then push the results.
    messages.push({ role: "assistant", content: response.content });
    const toolResults: Anthropic.ToolResultBlockParam[] = [];
    for (const call of toolUses) {
      const { content, trace: callTrace } = await runDataTool(
        call.name,
        call.input as Record<string, unknown>,
        { scope, nowMs },
      );
      trace.push(callTrace);
      toolResults.push({
        type: "tool_result",
        tool_use_id: call.id,
        content,
      });
    }
    messages.push({ role: "user", content: toolResults });
  }

  return reject(`hit the ${MAX_TOOL_ROUNDS}-round tool ceiling without producing a report`, trace);
}

// Per-model USD rate table for estimating LLM spend from token counts.
//
// Rates are USD per 1M tokens (input / output), current Anthropic public
// pricing. Used only to attach a `cost_usd` measurement to the `ai.usage`
// signals the console dogfoods — an estimate, not billing truth.

type Rate = { inputPerM: number; outputPerM: number };

// Keyed by a prefix of the model id so minor version suffixes still match.
const RATES: Array<{ prefix: string; rate: Rate }> = [
  { prefix: "claude-opus-4", rate: { inputPerM: 15, outputPerM: 75 } },
  { prefix: "claude-sonnet-4", rate: { inputPerM: 3, outputPerM: 15 } },
  { prefix: "claude-haiku-4", rate: { inputPerM: 1, outputPerM: 5 } },
  { prefix: "claude-3-5-haiku", rate: { inputPerM: 0.8, outputPerM: 4 } },
];

const FALLBACK: Rate = { inputPerM: 3, outputPerM: 15 };

function rateFor(model: string): Rate {
  const hit = RATES.find((r) => model.startsWith(r.prefix));
  return hit ? hit.rate : FALLBACK;
}

/** Estimate the USD cost of a single LLM call from its token counts. */
export function estimateCostUsd(model: string, inputTokens: number, outputTokens: number): number {
  const r = rateFor(model);
  const cost = (inputTokens / 1_000_000) * r.inputPerM + (outputTokens / 1_000_000) * r.outputPerM;
  // Round to 6 dp — sub-cent precision without float noise.
  return Math.round(cost * 1_000_000) / 1_000_000;
}

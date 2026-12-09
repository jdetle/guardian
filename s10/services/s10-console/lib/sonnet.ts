/* ============================================================================
   Thin Anthropic SDK wrapper for the Signals Ask surface.

   Defaults: Claude Sonnet 4.6 + adaptive thinking + effort=medium. Prompt
   caching is applied to the last system block via cache_control so tools +
   system are cached together (tools render before system; a breakpoint on
   the last system block caches both — see anthropics/claude-api skill,
   shared/prompt-caching.md).

   Hard caps enforced here so a runaway tool loop cannot burn unbounded
   credits: 5 tool rounds, 2000 output tokens, 4000 char user input.
   ============================================================================ */

import Anthropic from "@anthropic-ai/sdk";

export const SONNET_MODEL = "claude-sonnet-4-6";
export const MAX_TOOL_ROUNDS = 5;
export const MAX_OUTPUT_TOKENS = 2000;
export const MAX_PROMPT_CHARS = 4000;

let cachedClient: Anthropic | null = null;

/**
 * Lazy-construct the Anthropic client so a missing ANTHROPIC_API_KEY only
 * fails the requests that need it, not the rest of the console.
 */
export function getAnthropicClient(): Anthropic {
  if (cachedClient) return cachedClient;
  const apiKey = process.env.ANTHROPIC_API_KEY;
  if (!apiKey) {
    throw new Error("ANTHROPIC_API_KEY is not configured");
  }
  cachedClient = new Anthropic({ apiKey });
  return cachedClient;
}

/** Wrap a system prompt string in a single block with a 5-min cache_control breakpoint. */
export function cachedSystem(text: string): Anthropic.TextBlockParam[] {
  return [
    {
      type: "text",
      text,
      cache_control: { type: "ephemeral" },
    },
  ];
}

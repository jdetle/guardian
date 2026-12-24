import { journey } from "./journeys";
import type { FunnelResult } from "./s10";

// Keep the existing tenant so earlier visits still belong to the same site.
export const jacquardSites = ["lovelace", "jacquard"];
export const reviewSteps = ["review_guide_opened", "review_evidence_opened", "review_note_copied"];
export const reviewLabels = ["Opened a guide", "Followed evidence", "Copied a draft"];

export function reviewAdvice(result: FunnelResult | null) {
  if (
    !result ||
    result.steps.length !== reviewSteps.length ||
    result.steps.some((step, i) => step.name !== reviewSteps[i])
  )
    return "The review funnel is unavailable. Check signal delivery before interpreting the counts.";
  const { entered, loss } = journey(result);
  if (!entered)
    return "No linked guide visits in this window. Check visit coverage before drawing conclusions.";
  if (!loss)
    return "Every linked entrant reached the copy action. Read a sample review to assess its quality.";
  return loss.to === reviewSteps[1]
    ? "The largest drop comes before opening evidence. Check whether the first file explains the change."
    : "The largest drop comes after opening evidence. Readers may finish on GitHub. Check whether the prompt helps them explain a trade-off.";
}

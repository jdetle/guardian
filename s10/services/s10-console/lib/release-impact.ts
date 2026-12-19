import type { LlmOperationMetrics } from "./s10";

type ImpactMetrics = Pick<LlmOperationMetrics,
  "operations" | "completed" | "failed" | "attempts" | "measured_attempts" |
  "estimated_attempts" | "measured_cost_usd" | "estimated_cost_usd" | "known_cost_per_completed_usd"
>;

function usd(amount: number | null) {
  if (amount == null || !Number.isFinite(amount)) return "—";
  if (amount > 0 && amount < 0.000001) return "<$0.000001";
  return "$" + amount.toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 6 });
}

export function releaseImpact(m: ImpactMetrics) {
  // The API counts successes in completed. An unfinished retry contributes
  // spend, but it has no terminal outcome to include in the failure rate.
  const terminal = m.completed + m.failed;
  const priced = m.measured_attempts + m.estimated_attempts;
  const partial = priced < m.attempts;
  return {
    failure: terminal ? `${(100 * m.failed / terminal).toFixed(1)}% (${m.failed}/${terminal})` : "—",
    unresolved: m.operations - terminal,
    coverage: m.attempts ? `${priced}/${m.attempts} priced` : "No attempts",
    measured: m.measured_attempts ? usd(m.measured_cost_usd) : "—",
    estimated: m.estimated_attempts ? usd(m.estimated_cost_usd) : "—",
    perSuccess: m.completed && priced && m.known_cost_per_completed_usd != null
      ? usd(m.known_cost_per_completed_usd) + (partial ? " (partial)" : "") : "—",
  };
}

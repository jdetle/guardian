/* The button that asks for a cheaper cloud, and the checked answer. */
"use client";

import { useActionState } from "react";

import { money } from "@/lib/cloud-money";
import type { Priced } from "@/lib/cloud-plan";
import { planCheaper, type PlanState } from "./actions";

const START: PlanState = { plan: null, error: null, at: null };

function what(c: Priced): string {
  if (c.action === "delete") return `Delete ${c.resource}`;
  if (c.action === "merge_into") return `Move ${c.resource} into ${c.into}`;
  if (c.action === "scale_to_zero") return `Let ${c.resource} scale to zero`;
  return `Shrink ${c.resource} to ${c.cpu} CPU and ${c.gib} GiB`;
}

export function CheaperPlan({ currency, budget }: { currency: string; budget: number | null }) {
  const [state, ask, asking] = useActionState<PlanState>(planCheaper, START);
  const { plan, error } = state;
  return (
    <section className="panel" aria-labelledby="plan-title" style={{ marginBottom: 14 }}>
      <div className="panel-head">
        <h2 className="panel-title" id="plan-title">A cheaper design</h2>
        <div className="spacer" />
        <form action={ask}>
          <button type="submit" className="ctl" disabled={asking}>{asking ? "Working it out…" : plan ? "Ask again" : "Ask Claude"}</button>
        </form>
      </div>
      <div className="panel-pad" aria-live="polite">
        {error ? <p role="alert">{error}</p> : null}
        {!plan && !error ? <p className="muted">Claude reads the bill and proposes changes. The console prices each one and drops any that cannot work. Nothing changes until a person does it.</p> : null}
        {plan ? (
          <>
            <p>
              From <b>{money(plan.now, currency)}</b> to about <b>{money(plan.after, currency)}</b> a month if every change saves its full amount.
              {budget !== null && plan.after !== null ? (plan.after <= budget ? " That is under the ceiling." : ` That is still ${money(plan.after - budget, currency)} over the ceiling.`) : ""}
            </p>
            <ol className="cost-plan">
              {plan.changes.map((c) => (
                <li key={c.resource}>
                  <b>{what(c)}</b> <span className="mono">{c.upTo ? "saves up to" : "saves"} {money(c.saves, currency)}</span>
                  <p>{c.why}</p>
                  <p className="muted">Check first: {c.risk}</p>
                </li>
              ))}
            </ol>
            {plan.refused.length ? <p className="muted">Dropped by the checks: {plan.refused.join("; ")}.</p> : null}
          </>
        ) : null}
      </div>
    </section>
  );
}

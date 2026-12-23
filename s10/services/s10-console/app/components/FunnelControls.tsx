"use client";

// Step editor for the funnel screen. Ordered event names + a conversion window
// live in the URL (`fsteps`, `fwin`) so the funnel is shareable and survives a
// refresh — same convention as the topbar's role/tenant/window selectors. All
// other params (role, tenant, win, self) are preserved on every change.

import { usePathname, useRouter, useSearchParams } from "next/navigation";
import { useState } from "react";

import { Icon } from "@/app/components/Icon";

const MIN_STEPS = 2;
const MAX_STEPS = 8;

export function FunnelControls({
  steps,
  windowHours,
  suggestions,
}: {
  steps: string[];
  windowHours: number;
  /** Distinct event names seen for the tenant, for the step datalist. */
  suggestions: string[];
}) {
  const pathname = usePathname();
  const router = useRouter();
  const sp = useSearchParams();

  // Local draft so typing doesn't navigate on every keystroke; applied on submit.
  const [draft, setDraft] = useState<string[]>(steps.length ? steps : ["", ""]);
  const [win, setWin] = useState<number>(windowHours);

  const commit = (nextSteps: string[], nextWin: number) => {
    const clean = nextSteps.map((s) => s.trim()).filter(Boolean);
    const next = new URLSearchParams(sp.toString());
    if (clean.length >= MIN_STEPS) next.set("fsteps", clean.join(","));
    else next.delete("fsteps");
    next.set("fwin", String(nextWin));
    router.push(`${pathname}?${next.toString()}`);
  };

  const setStep = (i: number, v: string) => setDraft((d) => d.map((s, j) => (j === i ? v : s)));
  const addStep = () => setDraft((d) => (d.length < MAX_STEPS ? [...d, ""] : d));
  const removeStep = (i: number) =>
    setDraft((d) => (d.length > MIN_STEPS ? d.filter((_, j) => j !== i) : d));

  const cleanCount = draft.map((s) => s.trim()).filter(Boolean).length;

  return (
    <form
      className="panel panel-pad"
      style={{ marginBottom: 14 }}
      onSubmit={(e) => {
        e.preventDefault();
        commit(draft, win);
      }}
    >
      <datalist id="funnel-event-names">
        {suggestions.map((s) => (
          <option key={s} value={s} />
        ))}
      </datalist>

      <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
        {draft.map((step, i) => (
          <div key={i} style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <span className="muted mono" style={{ width: 22, textAlign: "right", fontSize: 12 }}>
              {i + 1}
            </span>
            <input
              className="funnel-input"
              list="funnel-event-names"
              aria-label={`Step ${i + 1}`}
              pattern="[^,]+"
              title="Use one page or event per step"
              placeholder={i === 0 ? "page:/pricing or event" : "next page or event"}
              value={step}
              onChange={(e) => setStep(i, e.target.value)}
              style={{ flex: 1 }}
            />
            <button
              type="button"
              className="ctl"
              onClick={() => removeStep(i)}
              disabled={draft.length <= MIN_STEPS}
              title={draft.length <= MIN_STEPS ? "A funnel needs at least 2 steps" : "Remove step"}
            >
              <Icon name="close" size={13} />
            </button>
          </div>
        ))}
      </div>

      <div className="row" style={{ gap: 10, marginTop: 12, alignItems: "center", flexWrap: "wrap" }}>
        <button
          type="button"
          className="ctl"
          onClick={addStep}
          disabled={draft.length >= MAX_STEPS}
          title={draft.length >= MAX_STEPS ? "Up to 8 steps" : "Add a step"}
        >
          <Icon name="plus" size={13} /> add step
        </button>

        <div style={{ flex: 1 }} />

        <label className="muted" style={{ fontSize: 12 }}>
          convert within
        </label>
        <select
          className="funnel-input"
          aria-label="Conversion window"
          value={win}
          onChange={(e) => setWin(Number(e.target.value))}
          style={{ width: 120 }}
        >
          <option value={1}>1 hour</option>
          <option value={24}>1 day</option>
          <option value={168}>7 days</option>
          <option value={720}>30 days</option>
        </select>

        <button type="submit" className="ctl primary" disabled={cleanCount < MIN_STEPS}>
          <Icon name="funnel" size={13} /> run funnel
        </button>
      </div>
    </form>
  );
}

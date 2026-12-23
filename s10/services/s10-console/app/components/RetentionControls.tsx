"use client";

// Cohort controls for the retention screen. Cohort/return events, granularity
// and period count live in the URL (`rcohort`, `rreturn`, `rgran`, `rperiods`)
// so the matrix is shareable and survives a refresh — same convention as the
// funnel's `fsteps`/`fwin`. All other params are preserved on every change.

import { usePathname, useRouter, useSearchParams } from "next/navigation";
import { useState } from "react";

import { Icon } from "@/app/components/Icon";

export function RetentionControls({
  cohortEvent,
  returnEvent,
  granularity,
  periods,
  suggestions,
}: {
  cohortEvent: string;
  returnEvent: string;
  granularity: "day" | "week";
  periods: number;
  /** Distinct event names seen for the tenant, for the datalists. */
  suggestions: string[];
}) {
  const pathname = usePathname();
  const router = useRouter();
  const sp = useSearchParams();

  const [cohort, setCohort] = useState(cohortEvent);
  const [ret, setRet] = useState(returnEvent);
  const [gran, setGran] = useState<"day" | "week">(granularity);
  const [n, setN] = useState(periods);

  const commit = () => {
    const next = new URLSearchParams(sp.toString());
    if (cohort.trim()) next.set("rcohort", cohort.trim());
    else next.delete("rcohort");
    if (ret.trim() && ret.trim() !== "any") next.set("rreturn", ret.trim());
    else next.set("rreturn","any");
    next.set("rgran", gran);
    next.set("rperiods", String(n));
    router.push(`${pathname}?${next.toString()}`);
  };

  return (
    <form
      className="panel panel-pad"
      style={{ marginBottom: 14 }}
      onSubmit={(e) => {
        e.preventDefault();
        commit();
      }}
    >
      <datalist id="retention-event-names">
        {suggestions.map((s) => (
          <option key={s} value={s} />
        ))}
      </datalist>

      <div className="row" style={{ gap: 10, alignItems: "center", flexWrap: "wrap" }}>
        <label className="muted" style={{ fontSize: 12 }}>
          cohort event
        </label>
        <input
          className="funnel-input"
          list="retention-event-names"
          placeholder="e.g. page_view"
          value={cohort}
          onChange={(e) => setCohort(e.target.value)}
          style={{ width: 200 }}
        />

        <label className="muted" style={{ fontSize: 12 }}>
          return event
        </label>
        <input
          className="funnel-input"
          list="retention-event-names"
          placeholder="any"
          value={ret}
          onChange={(e) => setRet(e.target.value)}
          style={{ width: 200 }}
        />

        <select
          className="funnel-input"
          value={gran}
          onChange={(e) => setGran(e.target.value === "day" ? "day" : "week")}
          style={{ width: 110 }}
        >
          <option value="week">weekly</option>
          <option value="day">daily</option>
        </select>

        <select
          className="funnel-input"
          value={n}
          onChange={(e) => setN(Number(e.target.value))}
          style={{ width: 110 }}
        >
          <option value={4}>4 periods</option>
          <option value={8}>8 periods</option>
          <option value={12}>12 periods</option>
          <option value={26}>26 periods</option>
        </select>

        <div style={{ flex: 1 }} />

        <button type="submit" className="ctl primary" disabled={!cohort.trim()}>
          <Icon name="retention" size={13} /> run retention
        </button>
      </div>
    </form>
  );
}

"use client";

// Controls for the breakdown explorer on /analytics. Kind, dimension, and
// measure live in the URL (`bkind`, `bdim`, `bmeasure`) so the view is
// shareable — same convention as funnel/retention controls. All other params
// are preserved on every change.

import { usePathname, useRouter, useSearchParams } from "next/navigation";
import { useState } from "react";

import { Icon } from "@/app/components/Icon";

const KIND_CHOICES = ["event", "page", "span", "log", "bug", "metric", "identify"];
const DIM_CHOICES = [
  "name",
  "category",
  "source",
  "received_via",
  "context.pathname",
  "context.referrer",
];

export function BreakdownControls({
  kind,
  dim,
  measure,
}: {
  kind: string;
  dim: string;
  measure: "events" | "uniques";
}) {
  const pathname = usePathname();
  const router = useRouter();
  const sp = useSearchParams();

  const presetDim = DIM_CHOICES.includes(dim) ? dim : "custom";
  const [k, setK] = useState(kind);
  const [d, setD] = useState(presetDim);
  const [custom, setCustom] = useState(presetDim === "custom" ? dim : "");
  const [m, setM] = useState<"events" | "uniques">(measure);

  const effectiveDim = d === "custom" ? custom.trim() : d;

  const commit = () => {
    const next = new URLSearchParams(sp.toString());
    next.set("bkind", k);
    if (effectiveDim) next.set("bdim", effectiveDim);
    else next.delete("bdim");
    next.set("bmeasure", m);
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
      <div className="row" style={{ gap: 10, alignItems: "center", flexWrap: "wrap" }}>
        <label className="muted" style={{ fontSize: 12 }}>
          kind
        </label>
        <select className="funnel-input" value={k} onChange={(e) => setK(e.target.value)} style={{ width: 110 }}>
          {KIND_CHOICES.map((c) => (
            <option key={c} value={c}>
              {c}
            </option>
          ))}
        </select>

        <label className="muted" style={{ fontSize: 12 }}>
          by
        </label>
        <select className="funnel-input" value={d} onChange={(e) => setD(e.target.value)} style={{ width: 170 }}>
          {DIM_CHOICES.map((c) => (
            <option key={c} value={c}>
              {c}
            </option>
          ))}
          <option value="custom">custom key…</option>
        </select>
        {d === "custom" ? (
          <input
            className="funnel-input"
            placeholder="attributes.browser or context.pathname"
            value={custom}
            onChange={(e) => setCustom(e.target.value)}
            style={{ width: 240 }}
          />
        ) : null}

        <select
          className="funnel-input"
          value={m}
          onChange={(e) => setM(e.target.value === "uniques" ? "uniques" : "events")}
          style={{ width: 130 }}
        >
          <option value="events">events</option>
          <option value="uniques">uniques</option>
        </select>

        <div style={{ flex: 1 }} />

        <button type="submit" className="ctl primary" disabled={!effectiveDim}>
          <Icon name="layers" size={13} /> run breakdown
        </button>
      </div>
    </form>
  );
}

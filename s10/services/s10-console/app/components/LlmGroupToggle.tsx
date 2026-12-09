"use client";

// Group-by selector for the LLM cost rollup. The choice lives in the URL
// (`lg`) so the view is shareable and survives refresh — same convention as
// the funnel's `fsteps`/`fwin`. All other params are preserved on change.

import { usePathname, useRouter, useSearchParams } from "next/navigation";

const OPTIONS: { key: string; label: string }[] = [
  { key: "model", label: "model" },
  { key: "provider", label: "provider" },
  { key: "model_provider", label: "provider · model" },
  { key: "operation", label: "operation" },
];

export function LlmGroupToggle({ active }: { active: string }) {
  const pathname = usePathname();
  const router = useRouter();
  const sp = useSearchParams();

  const set = (k: string) => {
    const next = new URLSearchParams(sp.toString());
    if (k === "model") next.delete("lg");
    else next.set("lg", k);
    router.push(`${pathname}?${next.toString()}`);
  };

  return (
    <div className="row" style={{ gap: 4 }}>
      {OPTIONS.map((o) => (
        <button
          key={o.key}
          type="button"
          className={`ctl${active === o.key ? " primary" : ""}`}
          style={{ fontSize: 11 }}
          onClick={() => set(o.key)}
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}

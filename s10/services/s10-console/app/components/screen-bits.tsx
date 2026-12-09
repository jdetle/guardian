/* Pure presentational bits shared across screens (no hooks → usable from both
   server and client components). */
import type { CSSProperties, ReactNode } from "react";

import { Icon } from "@/app/components/Icon";

export function StatTile({
  label,
  icon,
  value,
  unit,
  sub,
  accent,
}: {
  label: ReactNode;
  icon?: string;
  value: ReactNode;
  unit?: string;
  sub?: ReactNode;
  accent?: string;
}) {
  return (
    <div className="panel stat">
      <div className="stat-label">
        {icon ? <Icon name={icon} size={13} /> : null}
        {label}
      </div>
      <div className="stat-value" style={accent ? { color: accent } : undefined}>
        {value}
        {unit ? <span className="unit">{unit}</span> : null}
      </div>
      <div className="stat-sub">{sub}</div>
    </div>
  );
}

export function IngestHealthDot({ status }: { status: string }) {
  const c =
    status === "ok" ? "var(--ok)" : status === "degraded" ? "var(--warn)" : "var(--bad)";
  return (
    <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
      <span
        style={
          {
            width: 8,
            height: 8,
            borderRadius: 999,
            background: c,
            boxShadow: `0 0 0 3px color-mix(in oklch, ${c} 22%, transparent)`,
          } as CSSProperties
        }
      />
    </span>
  );
}

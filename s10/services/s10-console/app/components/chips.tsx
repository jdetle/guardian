/* ============================================================================
   s10 Console — enum chip system (kind / category / source / severity) plus
   mono ID pills (copy + redaction) and the style key.
   Ported from the design bundle's chips.jsx.
   ============================================================================ */
"use client";

import { useCallback, useState, type CSSProperties } from "react";

import { CATEGORY, KIND, SEVERITY, SOURCE, type EnumMeta } from "@/lib/enums";
import { Icon } from "@/app/components/Icon";

export function useCopy() {
  const [copied, setCopied] = useState(false);
  const copy = useCallback((text: string) => {
    try {
      navigator.clipboard?.writeText(text);
    } catch {
      /* ignore in sandbox */
    }
    setCopied(true);
    setTimeout(() => setCopied(false), 1100);
  }, []);
  return { copied, copy };
}

const MAPS: Record<string, Record<string, EnumMeta>> = {
  kind: KIND,
  category: CATEGORY,
  source: SOURCE,
  severity: SEVERITY,
};

export type ChipType = "kind" | "category" | "source" | "severity";

export function Chip({
  type,
  value,
  count,
  showIcon = true,
  size,
  solid,
}: {
  type: ChipType;
  value: string;
  count?: number | string | null;
  showIcon?: boolean;
  size?: "sm";
  solid?: boolean;
}) {
  const map = MAPS[type];
  const meta: EnumMeta = (map && map[value]) || {
    label: value,
    c: "var(--muted-ink)",
    icon: "dot",
  };
  const cls = ["chip", size === "sm" ? "sm" : "", solid ? "solid" : "", count != null ? "count" : ""]
    .filter(Boolean)
    .join(" ");
  return (
    <span className={cls} style={{ ["--chip-c" as string]: meta.c } as CSSProperties}>
      {showIcon && meta.icon ? (
        <Icon name={meta.icon} size={size === "sm" ? 11 : 12} sw={2} />
      ) : (
        <span className="chip-dot" />
      )}
      {meta.label}
      {count != null ? <b>{typeof count === "number" ? count.toLocaleString() : count}</b> : null}
    </span>
  );
}

export function IdPill({
  value,
  redacted,
  label,
  copyable = true,
  max,
}: {
  value: string;
  redacted?: boolean;
  label?: string;
  copyable?: boolean;
  max?: number;
}) {
  const { copied, copy } = useCopy();
  let shown = value;
  if (redacted && value) {
    const v = String(value);
    shown = v.length > 8 ? v.slice(0, 4) + "·····" + v.slice(-2) : "·····";
  }
  return (
    <span
      className={"idpill" + (redacted ? " redacted" : "")}
      title={redacted ? "Redacted — Viewer role" : value}
    >
      {label ? (
        <span
          className="dim"
          style={{
            fontFamily: "var(--font-ui)",
            fontSize: 10,
            letterSpacing: "0.08em",
            textTransform: "uppercase",
          }}
        >
          {label}
        </span>
      ) : null}
      <span
        style={
          max
            ? { maxWidth: max, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }
            : undefined
        }
      >
        {shown}
      </span>
      {copyable && !redacted ? (
        <span
          className="copy"
          onClick={(e) => {
            e.stopPropagation();
            copy(value);
          }}
          title="Copy"
        >
          <Icon name={copied ? "check" : "copy"} size={12} />
        </span>
      ) : null}
    </span>
  );
}

export function StyleKey() {
  const groups: { title: string; type: ChipType; keys: string[] }[] = [
    { title: "kind", type: "kind", keys: Object.keys(KIND) },
    { title: "category", type: "category", keys: Object.keys(CATEGORY) },
    { title: "source", type: "source", keys: Object.keys(SOURCE) },
    { title: "severity", type: "severity", keys: Object.keys(SEVERITY) },
  ];
  return (
    <div
      className="grid"
      style={{ gridTemplateColumns: "repeat(auto-fit, minmax(220px, 1fr))", gap: 16 }}
    >
      {groups.map((g) => (
        <div key={g.title}>
          <div className="fgroup-label" style={{ marginBottom: 9 }}>
            <Icon name="layers" size={12} /> {g.title}
            <span style={{ marginLeft: "auto", fontFamily: "var(--font-mono)", opacity: 0.6 }}>
              {g.keys.length}
            </span>
          </div>
          <div className="chiprow">
            {g.keys.map((k) => (
              <Chip key={k} type={g.type} value={k} size="sm" />
            ))}
          </div>
        </div>
      ))}
    </div>
  );
}

/* ============================================================================
   s10 Console — pretty-printed, syntax-highlighted JSON with collapsible
   top-level sections. Ported from the design bundle's json.jsx.
   ============================================================================ */
"use client";

import { useState, type ReactNode } from "react";

import { Icon } from "@/app/components/Icon";

function esc(s: unknown): string {
  return String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

export function jsonHTML(value: unknown, indent = 0): string {
  const pad = "  ".repeat(indent);
  const padIn = "  ".repeat(indent + 1);
  if (value === null) return '<span class="j-null">null</span>';
  if (typeof value === "number") return `<span class="j-num">${value}</span>`;
  if (typeof value === "boolean") return `<span class="j-bool">${value}</span>`;
  if (typeof value === "string") return `<span class="j-str">"${esc(value)}"</span>`;
  if (Array.isArray(value)) {
    if (value.length === 0) return '<span class="j-punc">[]</span>';
    const items = value
      .map((v) => padIn + jsonHTML(v, indent + 1))
      .join('<span class="j-punc">,</span>\n');
    return `<span class="j-punc">[</span>\n${items}\n${pad}<span class="j-punc">]</span>`;
  }
  if (typeof value === "object") {
    const obj = value as Record<string, unknown>;
    const keys = Object.keys(obj).filter((k) => obj[k] !== undefined);
    if (keys.length === 0) return '<span class="j-punc">{}</span>';
    const items = keys
      .map(
        (k) =>
          `${padIn}<span class="j-key">"${esc(k)}"</span><span class="j-punc">: </span>${jsonHTML(obj[k], indent + 1)}`,
      )
      .join('<span class="j-punc">,</span>\n');
    return `<span class="j-punc">{</span>\n${items}\n${pad}<span class="j-punc">}</span>`;
  }
  return esc(String(value));
}

export function JsonBlock({ value }: { value: unknown }) {
  return <pre className="json" dangerouslySetInnerHTML={{ __html: jsonHTML(value, 0) }} />;
}

export function Collapsible({
  title,
  meta,
  defaultOpen = true,
  children,
  right,
}: {
  title: ReactNode;
  meta?: ReactNode;
  defaultOpen?: boolean;
  children: ReactNode;
  right?: ReactNode;
}) {
  const [open, setOpen] = useState(defaultOpen);
  return (
    <div>
      <div className="coll-head" onClick={() => setOpen((o) => !o)}>
        <span className={"coll-tw" + (open ? " open" : "")}>
          <Icon name="chevron" size={13} />
        </span>
        <span className="coll-title">{title}</span>
        {meta != null ? <span className="coll-meta">{meta}</span> : null}
        <div style={{ flex: 1 }} />
        {right}
      </div>
      {open ? <div style={{ paddingBottom: 8 }}>{children}</div> : null}
    </div>
  );
}

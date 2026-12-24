/* Hand an error issue to a coding agent: one button copies the brief, and the
   same text sits in a preview so it can be read (or selected) without pasting.
   The brief is a prop built from what the bug page already renders. The
   clipboard is touched only in the click handler; the status line and the
   preview stay mounted, so the server and first client render match. */
"use client";

import { useRef, useState } from "react";

import { Icon } from "@/app/components/Icon";

type Copy = "idle" | "copied" | "failed";
const STATUS: Record<Copy, string> = {
  idle: "",
  copied: "Copied. Paste it into your agent.",
  failed: "Could not reach the clipboard. Select the text below and copy it.",
};

export function AgentHandoff({ brief }: { brief: string }) {
  const [state, setState] = useState<Copy>("idle");
  const [open, setOpen] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);

  const hand = async () => {
    setOpen(true);
    let next: Copy = "copied";
    try {
      await navigator.clipboard.writeText(brief);
    } catch {
      next = "failed";
    }
    setState(next);
    if (timer.current) clearTimeout(timer.current);
    timer.current = setTimeout(() => setState("idle"), 4000);
  };

  return (
    <section className="panel" aria-label="Hand to your agent" style={{ marginBottom: 14, overflow: "hidden" }}>
      <div className="panel-head">
        <h2 className="panel-title">Hand to your agent</h2>
        <span className="muted" style={{ fontSize: 12 }}>
          A brief for Claude Code, Codex or Cursor, built from this page
        </span>
        <div className="spacer" />
        <span role="status" aria-live="polite" className="muted" style={{ fontSize: 12 }}>
          {STATUS[state]}
        </span>
        <button type="button" className="ctl primary" style={{ fontSize: 12 }} onClick={hand}>
          <Icon name={state === "copied" ? "check" : "copy"} size={11} />
          Copy brief for your agent
        </button>
      </div>
      <details open={open} onToggle={(e) => setOpen(e.currentTarget.open)}>
        <summary className="muted" style={{ cursor: "pointer", fontSize: 12, padding: "9px 16px" }}>
          Preview the brief
        </summary>
        <div style={{ padding: "0 16px 14px" }}>
          <pre className="json" data-testid="agent-brief" tabIndex={0} aria-label="Agent brief"
            style={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere", maxHeight: 420, overflowY: "auto" }}>
            {brief}
          </pre>
        </div>
      </details>
    </section>
  );
}

"use client";

import { useState } from "react";

/** A shell command with a copy button. */
export function CopyCommand({ command, label = "Copy command" }: { command: string; label?: string }) {
  const [state, setState] = useState<"idle" | "copied" | "failed">("idle");
  return (
    <div className="copy-cmd">
      <pre tabIndex={0}>{command}</pre>
      <button
        type="button"
        className="ctl"
        onClick={() =>
          navigator.clipboard.writeText(command).then(
            () => setState("copied"),
            () => setState("failed"),
          )
        }
      >
        <span aria-live="polite">
          {state === "copied" ? "Copied" : state === "failed" ? "Select the text to copy it" : label}
        </span>
      </button>
    </div>
  );
}

/* The finder and the key list. `/` or Command-K opens the finder from any
   screen: it goes to a screen, a site, a time range, or a pasted id. */
"use client";

import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { Icon } from "@/app/components/Icon";
import type { RoleKey } from "@/lib/enums";
import { find, type Found } from "@/lib/finder";
import { SCREENS } from "@/lib/nav";

/** The browser's own dialog: it holds the focus and closes on Escape. */
function Sheet({ label, onClose, children }: { label: string; onClose: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const dialog = ref.current;
    if (dialog && !dialog.open) dialog.showModal();
    return () => dialog?.close();
  }, []);
  return (
    <dialog
      ref={ref}
      className="finder"
      aria-label={label}
      onCancel={(e) => { e.preventDefault(); onClose(); }}
      onClick={(e) => { if (e.target === ref.current) onClose(); }}
    >
      {children}
    </dialog>
  );
}

export function Finder({
  tenants,
  role,
  onPick,
  onClose,
}: {
  tenants: { id: string; name: string }[];
  role: RoleKey;
  onPick: (found: Found) => void;
  onClose: () => void;
}) {
  const [text, setText] = useState("");
  const [at, setAt] = useState(0);
  const list = useRef<HTMLDivElement>(null);
  const rows = useMemo(() => find(text, tenants, role), [text, tenants, role]);

  useEffect(() => {
    list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }, [at, rows]);

  const move = (by: number) => rows.length && setAt((at + by + rows.length) % rows.length);
  return (
    <Sheet label="Find" onClose={onClose}>
      <div className="finder-in">
        <Icon name="search" size={17} />
        <input
          autoFocus
          role="combobox"
          aria-expanded="true"
          aria-controls="finder-list"
          aria-activedescendant={rows[at] ? `found-${at}` : undefined}
          aria-label="Find a screen, a site, a time range or an id"
          placeholder="Screen, site, time range, or paste an id"
          autoComplete="off"
          spellCheck={false}
          value={text}
          onChange={(e) => { setText(e.target.value); setAt(0); }}
          onKeyDown={(e) => {
            if (e.key === "ArrowDown") { e.preventDefault(); move(1); }
            else if (e.key === "ArrowUp") { e.preventDefault(); move(-1); }
            else if (e.key === "Enter" && !e.nativeEvent.isComposing && rows[at]) { e.preventDefault(); onPick(rows[at]); }
          }}
        />
      </div>
      <div className="finder-list" id="finder-list" role="listbox" aria-label="Results" ref={list}>
        {rows.length ? rows.map((row, i) => (
          <div key={row.id} role="presentation">
            {row.group !== rows[i - 1]?.group ? <div className="finder-group" role="presentation">{row.group}</div> : null}
            <div
              id={`found-${i}`}
              className="finder-item"
              role="option"
              aria-selected={i === at}
              onMouseMove={() => { if (i !== at) setAt(i); }}
              onClick={() => onPick(row)}
            >
              <Icon name={row.icon} size={16} />
              <b>{row.label}</b>
              <span>{row.note}</span>
            </div>
          </div>
        )) : <div className="finder-none">Nothing matches. Try a screen, a site name or an id.</div>}
      </div>
      <div className="finder-foot"><span>↑ ↓ to move</span><span>Enter to open</span><span>Esc to close</span></div>
    </Sheet>
  );
}

const KEYS: [string[], string][] = [
  [["/"], "Find a screen, a site, a time range or an id"],
  [["["], "Shorter time range"],
  [["]"], "Longer time range"],
  [["?"], "Show these keys"],
];

export function KeySheet({ onClose }: { onClose: () => void }) {
  return (
    <Sheet label="Keys" onClose={onClose}>
      <h2>Keys</h2>
      <dl className="keys">
        {[...KEYS, ...SCREENS.filter((s) => s.key).map((s): [string[], string] => [["g", s.key!], s.label])].map(([keys, what]) => (
          <div key={what} style={{ display: "contents" }}>
            <dt>{keys.map((k) => <kbd key={k} className="kbd">{k}</kbd>)}</dt>
            <dd>{what}</dd>
          </div>
        ))}
      </dl>
    </Sheet>
  );
}

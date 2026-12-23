"use client";

import { usePathname, useRouter, useSearchParams } from "next/navigation";
import { useCallback, useState } from "react";

import { Icon } from "@/app/components/Icon";
import { addSavedView, loadSavedViews, removeSavedView, type SavedView } from "@/lib/savedViews";

export function SavedViewsMenu() {
  const pathname = usePathname();
  const router = useRouter();
  const sp = useSearchParams();
  const [views, setViews] = useState<SavedView[]>(() => loadSavedViews());
  const [open, setOpen] = useState(false);
  const [label, setLabel] = useState("");

  const refresh = useCallback(() => setViews(loadSavedViews()), []);

  const save = () => {
    try {
      addSavedView(label, new URLSearchParams(sp.toString()),pathname);
      setLabel("");
      refresh();
    } catch {
      /* empty label */
    }
  };

  const apply = ({qs,path}:SavedView) => {
    const dest=path&&/^\/[a-z-]*$/.test(path)?path:pathname;
    router.push(qs ? `${dest}?${qs}` : dest);
    setOpen(false);
  };

  return (
    <div className="saved-views">
      <button type="button" className="ctl" onClick={() => setOpen((o) => !o)} title="Saved views">
        <Icon name="pin" size={14} />
        <span>views</span>
      </button>
      {open ? (
        <div className="saved-views-pop">
          <div className="saved-views-save row" style={{ gap: 6 }}>
            <input
              type="text"
              placeholder="Name this scope…"
              value={label}
              onChange={(e) => setLabel(e.target.value)}
              maxLength={64}
            />
            <button type="button" className="ctl on" onClick={save}>
              Save
            </button>
          </div>
          {views.length === 0 ? (
            <p className="muted" style={{ fontSize: 11, margin: "8px 0 0" }}>
              Stores role, tenant, window, trace, and filters for this route.
            </p>
          ) : (
            <ul className="saved-views-list">
              {views.map((v) => (
                <li key={v.id} className="saved-views-item">
                  <button type="button" className="saved-views-apply" onClick={() => apply(v)}>
                    {v.label}
                  </button>
                  <button
                    type="button"
                    className="saved-views-rm"
                    onClick={() => {
                      removeSavedView(v.id);
                      refresh();
                    }}
                    title="Remove"
                  >
                    <Icon name="close" size={11} />
                  </button>
                </li>
              ))}
            </ul>
          )}
        </div>
      ) : null}
    </div>
  );
}

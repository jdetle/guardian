/** Named bookmarks for console URL scope (role, tenant, window, correlation). */

export type SavedView = {
  id: string;
  label: string;
  path?: string;
  /** Serialized query string without leading `?`. */
  qs: string;
  createdAt: number;
};

const STORAGE_KEY = "s10-console-saved-views";
const MAX_VIEWS = 24;

export function parseViewParams(qs: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [k, v] of new URLSearchParams(qs)) out[k] = v;
  return out;
}

export function loadSavedViews(): SavedView[] {
  if (typeof window === "undefined") return [];
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as SavedView[];
    return Array.isArray(parsed) ? parsed.slice(0, MAX_VIEWS) : [];
  } catch {
    return [];
  }
}

export function persistSavedViews(views: SavedView[]): void {
  if (typeof window === "undefined") return;
  window.localStorage.setItem(STORAGE_KEY, JSON.stringify(views.slice(0, MAX_VIEWS)));
}

export function addSavedView(label: string, searchParams: URLSearchParams,path?:string): SavedView {
  const trimmed = label.trim().slice(0, 64);
  if (!trimmed) throw new Error("label_required");
  const qs = searchParams.toString();
  const view: SavedView = {
    id: `sv_${Date.now().toString(36)}`,
    label: trimmed,path,
    qs,
    createdAt: Date.now(),
  };
  const next = [view, ...loadSavedViews().filter((v) => v.qs !== qs || v.path!==path)];
  persistSavedViews(next);
  return view;
}

export function removeSavedView(id: string): void {
  persistSavedViews(loadSavedViews().filter((v) => v.id !== id));
}

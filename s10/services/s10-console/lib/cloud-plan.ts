/* Prices a plan for a cheaper cloud. A model writes the plan; this file does the
   arithmetic and refuses what does not add up, so no saving comes from a model. */
import type { Cloud, Resource } from "./cloud";

export const ACTIONS = ["delete", "scale_to_zero", "resize", "merge_into"] as const;
export type Change = {
  resource: string;
  action: (typeof ACTIONS)[number];
  /** For `resize`: the new size of one copy. */
  cpu?: number | null;
  gib?: number | null;
  /** For `merge_into`: the resource of the same kind that takes over the work. */
  into?: string | null;
  why: string;
  risk: string;
};
export type Priced = Change & { now: number; saves: number | null; upTo: boolean };
export type Checked = { changes: Priced[]; refused: string[]; now: number | null; after: number | null };

/** Container Apps bill CPU while busy at eight times the memory rate for one GiB. */
const weight = (cpu: number, gib: number) => cpu * 8 + gib;
const short = (v: unknown, n: number) => (typeof v === "string" ? v.trim().slice(0, n) : "");

function price(c: Change, r: Resource, all: Map<string, Resource>): { saves: number | null; upTo: boolean } | string {
  if (c.action === "delete") return { saves: r.monthly, upTo: false };
  if (c.action === "merge_into") {
    const target = c.into ? all.get(c.into) : undefined;
    if (!target || target.name === r.name) return `${r.name}: name another listed resource to merge into`;
    if (target.kind !== r.kind) return `${r.name}: ${target.name} is a different kind of resource`;
    return { saves: r.monthly, upTo: true };
  }
  if (!r.size) return `${r.name}: only a container app can be resized or scaled to zero`;
  if (c.action === "scale_to_zero") return r.size.min === 0 ? `${r.name}: already scales to zero` : { saves: r.monthly, upTo: true };
  const cpu = c.cpu ?? 0, gib = c.gib ?? 0;
  if (cpu < 0.25 || gib < 0.5 || Math.abs(gib - cpu * 2) > 0.001) return `${r.name}: a size needs at least 0.25 CPU, and 2 GiB for each CPU`;
  if (weight(cpu, gib) >= weight(r.size.cpu, r.size.gib)) return `${r.name}: ${cpu} CPU is not smaller than ${r.size.cpu}`;
  return { saves: r.monthly * (1 - weight(cpu, gib) / weight(r.size.cpu, r.size.gib)), upTo: true };
}

export function checkPlan(cloud: Cloud, changes: unknown): Checked {
  const all = new Map(cloud.resources.map((r) => [r.name, r]));
  const out: Checked = { changes: [], refused: [], now: cloud.runRate, after: null };
  const gone = new Set((Array.isArray(changes) ? changes : []).filter((c) => c?.action === "delete" || c?.action === "merge_into").map((c) => c.resource));
  const seen = new Set<string>();
  for (const raw of Array.isArray(changes) ? changes.slice(0, 20) : []) {
    const c = raw as Change;
    const r = all.get(c?.resource);
    if (!r) { out.refused.push(`${short(c?.resource, 80) || "(no name)"}: not in the bill`); continue; }
    if (!ACTIONS.includes(c.action)) { out.refused.push(`${r.name}: unknown action`); continue; }
    if (seen.has(r.name)) { out.refused.push(`${r.name}: changed twice`); continue; }
    if (c.action === "merge_into" && c.into && gone.has(c.into)) { out.refused.push(`${r.name}: ${c.into} goes away in the same plan`); continue; }
    const why = short(c.why, 300), risk = short(c.risk, 300);
    if (!why || !risk) { out.refused.push(`${r.name}: say why, and what could break`); continue; }
    const got = price(c, r, all);
    if (typeof got === "string") { out.refused.push(got); continue; }
    seen.add(r.name);
    out.changes.push({ resource: r.name, action: c.action, cpu: c.cpu ?? null, gib: c.gib ?? null, into: c.into ?? null, why, risk, now: r.monthly, ...got });
  }
  out.changes.sort((a, b) => (b.saves ?? 0) - (a.saves ?? 0));
  if (cloud.runRate !== null) out.after = Math.max(0, cloud.runRate - out.changes.reduce((n, c) => n + (c.saves ?? 0), 0));
  return out;
}

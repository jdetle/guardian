"use server";

/* ============================================================================
   Bug issues — server action. SECURITY: same posture as ask/actions.ts — the
   console holds a single Operator admin key, and the caller-supplied
   role/tenant can only *downgrade* privilege via act-as headers. Status is
   validated against the closed verdict set here AND by the backend; viewers
   are rejected server-side (403).
   ============================================================================ */

import { ROLES, type RoleKey } from "@/lib/enums";
import { setIssueState, type Scope } from "@/lib/s10";

const STATUSES = ["open", "resolved", "ignored"] as const;
type IssueStatus = (typeof STATUSES)[number];

export async function setIssueStateAction(input: {
  fingerprint: string;
  status: string;
  tenant: string;
  role: RoleKey;
}): Promise<{ ok: boolean; error?: string }> {
  const status = STATUSES.find((s) => s === input.status);
  if (!status) return { ok: false, error: "invalid status" };
  if (!input.fingerprint.trim()) return { ok: false, error: "missing fingerprint" };

  const role: RoleKey = ROLES[input.role as RoleKey] ? input.role : "operator";
  const scope: Scope = { role, tenant: input.tenant || "all" };
  try {
    await setIssueState({ fingerprint: input.fingerprint.trim(), status: status as IssueStatus }, scope);
    return { ok: true };
  } catch (e) {
    return { ok: false, error: e instanceof Error ? e.message : String(e) };
  }
}

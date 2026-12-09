"use server";

import { cookies } from "next/headers";
import { redirect } from "next/navigation";

import { pollDeviceCode, startDeviceCode } from "@/lib/auth";
import { SESSION_COOKIE, createSession } from "@/lib/session";

export type StartResult =
  | { ok: true; flowId: string; userCode: string; verificationUri: string }
  | { ok: false; detail: string };

export async function startSignIn(): Promise<StartResult> {
  try {
    const flow = await startDeviceCode();
    return {
      ok: true,
      flowId: flow.flowId,
      userCode: flow.userCode,
      verificationUri: flow.verificationUri,
    };
  } catch (err) {
    return { ok: false, detail: err instanceof Error ? err.message : String(err) };
  }
}

export type PollResult =
  | { status: "pending" }
  | { status: "ok"; name: string }
  | { status: "error"; error: string };

export async function pollSignIn(flowId: string): Promise<PollResult> {
  if (!flowId) return { status: "error", error: "missing_flow_id" };

  const result = pollDeviceCode(flowId);

  if (result.status === "ok") {
    const token = await createSession(result.claims);
    (await cookies()).set(SESSION_COOKIE, token, {
      httpOnly: true,
      secure: true,
      sameSite: "lax",
      path: "/",
      maxAge: 8 * 60 * 60,
    });
    return { status: "ok", name: result.claims.name };
  }

  return result;
}

export async function signOut(): Promise<void> {
  (await cookies()).delete(SESSION_COOKIE);
  redirect("/login");
}

"use server";

import { localLoginAllowed } from "@/lib/local-auth";
import { cookies, headers } from "next/headers";
import { redirect } from "next/navigation";

import { pollDeviceCode, startDeviceCode } from "@/lib/auth";
import { SESSION_COOKIE, createSession } from "@/lib/session";

export type StartResult =
  | { ok: true; flowId: string; userCode: string; verificationUri: string }
  | { ok: false; detail: string };

export async function startSignIn(): Promise<StartResult> {
  try {
    if (process.env.S10_AUTH_MODE === "local") return {ok:false, detail:"Device sign-in disabled"};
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
  if (process.env.S10_AUTH_MODE === "local" || !flowId) return { status: "error", error: "missing_flow_id" };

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

export async function localSignIn(data: FormData): Promise<void> {
  const origin = (await headers()).get("origin");
  if (!origin || origin !== process.env.S10_LOCAL_ORIGIN ||
      !localLoginAllowed(data.get("token"), process.env.S10_LOCAL_TOKEN, process.env.S10_AUTH_MODE)) {
    redirect("/login?denied=1");
  }
  const token = await createSession({sub:"local-operator", name:"Local operator"});
  (await cookies()).set(SESSION_COOKIE, token, {
    httpOnly:true, secure:origin.startsWith("https://"), sameSite:"strict", path:"/", maxAge:28800,
  });
  const next=String(data.get("next")||"/");
  redirect(/^\/(?![\/\\])/.test(next)&&!/[\u0000-\u001f]/.test(next)?next:"/");
}

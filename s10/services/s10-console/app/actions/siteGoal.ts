"use server";
import { cookies } from "next/headers";
import { refresh } from "next/cache";
import { goalKey } from "@/lib/siteGoals";
import { isAction } from "@/lib/sites";
import { SESSION_COOKIE, verifySession } from "@/lib/session";

export async function saveGoal(site: string, data: FormData) {
  const jar = await cookies();
  if (!(await verifySession(jar.get(SESSION_COOKIE)?.value))) throw Error("Sign in required");
  const goal = String(data.get("goal") ?? "").trim();
  if (!site || site === "all" || site.length > 256 || goal.length > 256 || (goal && !isAction(goal))) return;
  if (goal) jar.set(goalKey(site), goal, { path: "/", httpOnly: true, sameSite: "strict", maxAge: 31536000 });
  else jar.delete(goalKey(site));
  refresh();
}

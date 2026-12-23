import { cookies } from "next/headers";
import { defaults, isAction } from "./sites";

export const goalKey = (site: string) => "s10_goal_" + encodeURIComponent(site);
export async function goalFor(site: string) {
  const chosen = (await cookies()).get(goalKey(site))?.value;
  return chosen && isAction(chosen) ? chosen : (defaults.get(site) ?? "");
}

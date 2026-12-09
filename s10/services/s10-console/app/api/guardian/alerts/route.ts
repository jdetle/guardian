import { verifyGuardianSession } from "@/lib/guardian-session";
import { fetchAlerts } from "@/lib/s10";

export const dynamic = "force-dynamic";

const headers = { "Cache-Control": "no-store" };

export async function GET(request: Request) {
  const token = request.headers.get("authorization")?.match(/^Bearer (\S+)$/i)?.[1];
  const session = await verifyGuardianSession(token);
  if (!session) return Response.json({ error: "sign_in_required" }, { status: 401, headers });

  try {
    const alerts = await fetchAlerts();
    return Response.json({ name: session.name, alerts }, { headers });
  } catch {
    return Response.json({ error: "alerts_unavailable" }, { status: 502, headers });
  }
}

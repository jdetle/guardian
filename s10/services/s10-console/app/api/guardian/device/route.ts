import { pollDeviceCode, startDeviceCode } from "@/lib/auth";
import { createGuardianSession } from "@/lib/guardian-session";

export const runtime = "nodejs";

function reply(body: object, status = 200) {
  return Response.json(body, { status, headers: { "Cache-Control": "no-store" } });
}

export async function POST(request: Request) {
  if (request.headers.get("content-type")?.split(";")[0].trim() !== "application/json") {
    return reply({ error: "json_required" }, 415);
  }
  const body: unknown = await request.json().catch(() => null);
  if (!body || typeof body !== "object" || !("action" in body)) {
    return reply({ error: "invalid_request" }, 400);
  }
  if (body.action === "start") {
    try {
      const { flowId, userCode, verificationUri } = await startDeviceCode("guardian");
      return reply({ flowId, userCode, verificationUri });
    } catch {
      return reply({ error: "sign_in_unavailable" }, 503);
    }
  }
  if (body.action !== "poll" || !("flowId" in body) || typeof body.flowId !== "string") {
    return reply({ error: "invalid_request" }, 400);
  }

  const result = pollDeviceCode(body.flowId, "guardian");
  if (result.status === "pending") return reply({ status: "pending" });
  if (result.status === "error") return reply({ status: "error" });
  return reply({
    status: "ok",
    token: await createGuardianSession(result.claims),
    name: result.claims.name,
  });
}

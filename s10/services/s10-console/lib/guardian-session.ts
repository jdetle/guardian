import { SignJWT, jwtVerify } from "jose";

import { sessionSecret } from "@/lib/env";
import type { SessionClaims } from "@/lib/session";

const audience = "guardian-alerts";

function key() {
  return new TextEncoder().encode(sessionSecret());
}

export function createGuardianSession(claims: SessionClaims): Promise<string> {
  return new SignJWT({ name: claims.name })
    .setProtectedHeader({ alg: "HS256" })
    .setAudience(audience)
    .setSubject(claims.sub)
    .setIssuedAt()
    .setExpirationTime("8h")
    .sign(key());
}

export async function verifyGuardianSession(token: string | undefined): Promise<SessionClaims | null> {
  if (!token) return null;
  try {
    const { payload } = await jwtVerify(token, key(), { audience, algorithms: ["HS256"] });
    if (!payload.sub) return null;
    return { sub: payload.sub, name: String(payload.name ?? payload.sub) };
  } catch {
    return null;
  }
}

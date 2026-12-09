// Signed session cookie. Edge-safe (used by middleware) — depends only on jose.

import { SignJWT, jwtVerify } from "jose";

import { sessionSecret } from "@/lib/env";

export const SESSION_COOKIE = "s10c_session";
const SESSION_TTL = "8h";

export type SessionClaims = {
  /** Entra object id of the signed-in user. */
  sub: string;
  /** Display name / UPN. */
  name: string;
};

function key(): Uint8Array {
  return new TextEncoder().encode(sessionSecret());
}

export async function createSession(claims: SessionClaims): Promise<string> {
  return new SignJWT({ name: claims.name })
    .setProtectedHeader({ alg: "HS256" })
    .setSubject(claims.sub)
    .setIssuedAt()
    .setExpirationTime(SESSION_TTL)
    .sign(key());
}

export async function verifySession(token: string | undefined): Promise<SessionClaims | null> {
  if (!token) return null;
  try {
    const { payload } = await jwtVerify(token, key());
    if (!payload.sub || payload.aud !== undefined) return null;
    return { sub: payload.sub, name: String(payload.name ?? payload.sub) };
  } catch {
    return null;
  }
}

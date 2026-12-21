import { timingSafeEqual } from "node:crypto";

// Single-operator installation. Never fall through to a default credential.
export function localLoginAllowed(input: unknown, expected: string | undefined, mode: string | undefined) {
  if (mode !== "local" || !expected || !/^[0-9a-f]{64}$/.test(expected)) return false;
  return typeof input === "string" && /^[0-9a-f]{64}$/.test(input)
    && timingSafeEqual(Buffer.from(input), Buffer.from(expected));
}

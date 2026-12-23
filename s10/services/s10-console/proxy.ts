import { NextResponse, type NextRequest } from "next/server";

import { SESSION_COOKIE, verifySession } from "@/lib/session";

// Everything is gated behind a session except the login page and the Guardian
// feed. The sign-in server actions post to /login itself. /api/guardian/ routes
// check their own bearer token (S10_CONSOLE_GUARDIAN_TOKEN) instead of a cookie.
const PUBLIC_PATHS = ["/login", "/api/guardian"];

// ── ULID helper (Web Crypto — works in any Next.js runtime) ──────────────────

function newSignalId(): string {
  // UUID → 32 uppercase hex → take first 26 chars.
  // All hex chars (0-9, A-F) are valid Crockford base32 characters, so this
  // is a well-formed ULID that passes the s10 schema validator.
  return crypto.randomUUID().replace(/-/g, "").toUpperCase().slice(0, 26);
}

// ── Proxy ─────────────────────────────────────────────────────────────────────

export async function proxy(req: NextRequest) {
  const { pathname } = req.nextUrl;
  // These native endpoints handle their own authentication and are polled by Guardian.
  if (pathname === "/api/guardian/device" || pathname === "/api/guardian/alerts") {
    return NextResponse.next();
  }
  const start = Date.now();

  // ── Auth guard ───────────────────────────────────────────────────────────
  const isPublic = PUBLIC_PATHS.some(
    (p) => pathname === p || pathname.startsWith(`${p}/`),
  );

  const session = await verifySession(req.cookies.get(SESSION_COOKIE)?.value);

  if (!isPublic && !session) {
    const loginUrl = new URL("/login", req.url);
    if(pathname!=="/"||req.nextUrl.search) loginUrl.searchParams.set("next",pathname+req.nextUrl.search);
    return NextResponse.redirect(loginUrl);
  }

  // Guardian polls its feed every minute; that is machine traffic, not a page view.
  if (pathname.startsWith("/api/guardian/")) return NextResponse.next();

  // ── Page view telemetry (fire-and-forget) ────────────────────────────────
  const ingestUrl = process.env.S10_INGEST_URL?.replace(/\/$/, "");
  const ingestKey = process.env.S10_INGEST_KEY;

  if (ingestUrl && ingestKey) {
    const envelope = {
      schema: "s10/2",
      kind: "page",
      signal_id: newSignalId(),
      occurred_at: new Date().toISOString(),
      source: "own",
      name: "page_view",
      resource: {
        service_name: "s10-console",
        environment: process.env.NODE_ENV === "production" ? "prod" : "dev",
      },
      context: {
        pathname,
        route: pathname,
        user_agent: req.headers.get("user-agent") ?? undefined,
        ip:
          req.headers.get("x-forwarded-for")?.split(",")[0]?.trim() ??
          undefined,
      },
      identity: session ? { distinct_id: session.sub } : undefined,
      measurements: { duration_ms: Date.now() - start },
    };

    void fetch(`${ingestUrl}/v2/envelopes`, {
      method: "POST",
      headers: {
        "content-type": "application/x-ndjson",
        authorization: `Bearer ${ingestKey}`,
      },
      body: JSON.stringify(envelope),
      signal: AbortSignal.timeout(3000),
    }).catch(() => {});
  }

  return NextResponse.next();
}

export const config = {
  // Run on every route except Next internals and static assets.
  matcher: ["/((?!_next/static|_next/image|favicon.ico).*)"],
};

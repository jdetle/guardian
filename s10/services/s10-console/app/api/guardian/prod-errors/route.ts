// GET /api/guardian/prod-errors?window_min=60
//
// Read-only feed for the Guardian dashboard. Authenticated with
// `Authorization: Bearer $S10_CONSOLE_GUARDIAN_TOKEN` instead of the console
// session cookie (proxy.ts exempts /api/guardian/). Returns 404 when the token
// is not configured, so the route does not exist unless someone turns it on.

import { NextResponse, type NextRequest } from "next/server";

import { fetchProductionIssues, listTenants, type ProductionIssue } from "@/lib/s10";
import {
  bearerMatches,
  buildFeed,
  parseWindowMin,
  tenantsToCheck,
} from "@/lib/prod-errors";

export const dynamic = "force-dynamic";

export async function GET(req: NextRequest) {
  const expected = process.env.S10_CONSOLE_GUARDIAN_TOKEN;
  if (!expected) return NextResponse.json({ error: "not_found" }, { status: 404 });
  if (!bearerMatches(req.headers.get("authorization"), expected)) {
    return NextResponse.json({ error: "unauthorized" }, { status: 401 });
  }

  const windowMs = parseWindowMin(req.nextUrl.searchParams.get("window_min")) * 60_000;
  const now = Date.now();
  const consoleUrl = process.env.S10_CONSOLE_PUBLIC_URL || req.nextUrl.origin;

  const deadline = Date.now() + 20_000;
  let tenants: string[];
  try {
    tenants = tenantsToCheck(await listTenants({ role: "operator", tenant: "all" }, { timeoutMs: 10_000, signal: req.signal }));
  } catch (e) {
    return NextResponse.json(
      { error: "upstream", detail: e instanceof Error ? e.message : String(e) },
      { status: 502 },
    );
  }

  const issuesByTenant = new Map(tenants.map((tenant) => [tenant, [] as ProductionIssue[]]));
  let hasMore = false;
  if (tenants.length > 0) {
    try {
      const result = await fetchProductionIssues(tenants, now - windowMs, now, {
        timeoutMs: Math.max(1, deadline - Date.now()), signal: req.signal,
      });
      for (const issue of result.issues) issuesByTenant.get(issue.tenant)?.push(issue);
      hasMore = result.has_more;
    } catch {
      return NextResponse.json({ error: "production_issues_unavailable" }, {
        status: 502, headers: { "cache-control": "no-store" },
      });
    }
  }
  return NextResponse.json(buildFeed({ now, windowMs, consoleUrl, issuesByTenant, failures: [], hasMore }), {
    headers: { "cache-control": "no-store" },
  });
}

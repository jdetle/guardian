// Next.js server instrumentation — runs once when the Node.js runtime boots.
//
// Exports:
//   register        — runs at startup; installs a console.error/warn shim
//                     that forwards to s10.
//   onRequestError  — called by Next.js for every unhandled server error;
//                     forwarded to s10 as a `bug` envelope.
//
// https://nextjs.org/docs/app/building-your-application/optimizing/instrumentation

import type { Instrumentation } from "next";

export async function register() {
  if (process.env.NEXT_RUNTIME !== "nodejs") return;

  const { log, logError } = await import("@/lib/ingest");

  // ── Console shim (warn + error only to avoid noise) ───────────────────────
  const originalWarn = console.warn.bind(console);
  const originalError = console.error.bind(console);

  console.warn = (...args: unknown[]) => {
    originalWarn(...args);
    const msg = args.map(String).join(" ");
    log("warn", "console.warn", msg).catch(() => {});
  };

  console.error = (...args: unknown[]) => {
    originalError(...args);
    const msg = args.map(String).join(" ");
    const first = args[0];
    if (first instanceof Error) {
      logError("console.error", first).catch(() => {});
    } else {
      log("error", "console.error", msg).catch(() => {});
    }
  };
}

export const onRequestError: Instrumentation.onRequestError = async (err, request, context) => {
  if (process.env.NEXT_RUNTIME !== "nodejs") return;
  // Dynamic import so the module is only resolved on the Node runtime.
  const { logError } = await import("@/lib/ingest");
  await logError("request_error", err, {
    "http.method": request.method,
    "http.path": request.path,
    "nextjs.router_kind": context.routerKind,
    "nextjs.route_type": context.routeType,
    "nextjs.route_path": context.routePath ?? "",
  });
};

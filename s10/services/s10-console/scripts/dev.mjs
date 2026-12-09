#!/usr/bin/env node
/**
 * Local dev: Next on :3000.
 *
 * Real config in `.env.local` (live S10_QUERY_URL, real Entra IDs, admin key)
 * is authoritative — it is loaded here so it wins, since process.env always
 * takes precedence over Next's own `.env.local` loading. The mock-friendly
 * values below are fallbacks ONLY: they apply when neither the environment nor
 * `.env.local` defines the key (e.g. a fresh checkout with no `.env.local`),
 * which points the UI at `bun e2e/mock/server.ts` on port 4555 for offline use.
 *
 * Also maps ANT_API_KEY (root .env) -> ANTHROPIC_API_KEY for the Ask panel.
 */
import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
const repoRoot = path.join(root, "..", "..");

/** Parse a dotenv file into a plain object; returns {} if absent. */
function parseEnvFile(file) {
  try {
    const out = {};
    for (const line of readFileSync(file, "utf8").split("\n")) {
      const trimmed = line.trim();
      if (!trimmed || trimmed.startsWith("#")) continue;
      const eq = trimmed.indexOf("=");
      if (eq === -1) continue;
      out[trimmed.slice(0, eq)] = trimmed.slice(eq + 1);
    }
    return out;
  } catch {
    return {};
  }
}

const localEnv = parseEnvFile(path.join(root, ".env.local"));
const rootEnv = parseEnvFile(path.join(repoRoot, ".env"));

// A key resolves to "real" if the environment or .env.local already supplies it.
const has = (k) => process.env[k] != null || localEnv[k] != null;
const fallback = (k, v) => (has(k) ? undefined : v);

const env = {
  ...process.env,
  // Ask panel: root .env exposes ANT_API_KEY; the SDK wants ANTHROPIC_API_KEY.
  ANTHROPIC_API_KEY: process.env.ANTHROPIC_API_KEY || rootEnv.ANT_API_KEY || undefined,
  // Mock fallbacks — only used when .env.local doesn't define the key.
  S10_QUERY_URL: fallback("S10_QUERY_URL", "http://127.0.0.1:4555"),
  S10_ADMIN_KEY: fallback("S10_ADMIN_KEY", "dev-admin-key"),
  S10_CONSOLE_TENANT: fallback("S10_CONSOLE_TENANT", "s10-console"),
  S10_CONSOLE_SESSION_SECRET: fallback("S10_CONSOLE_SESSION_SECRET", "dev-session-secret-min-32-chars-long"),
  S10_CONSOLE_ENTRA_TENANT_ID: fallback("S10_CONSOLE_ENTRA_TENANT_ID", "00000000-0000-0000-0000-000000000000"),
  S10_CONSOLE_ENTRA_CLIENT_ID: fallback("S10_CONSOLE_ENTRA_CLIENT_ID", "00000000-0000-0000-0000-000000000000"),
};

// Drop keys we resolved to `undefined` so Next loads them from .env.local.
for (const k of Object.keys(env)) {
  if (env[k] === undefined) delete env[k];
}

const usingMock = !has("S10_QUERY_URL");
const queryUrl = process.env.S10_QUERY_URL ?? localEnv.S10_QUERY_URL;
const tenant = process.env.S10_CONSOLE_TENANT ?? localEnv.S10_CONSOLE_TENANT;
console.log(
  usingMock
    ? "==> dev: no .env.local S10_QUERY_URL — using MOCK backend on :4555"
    : `==> dev: using REAL backend ${queryUrl} (tenant ${tenant})`,
);

const child = spawn("bun", ["run", "dev"], { cwd: root, env, stdio: "inherit" });
child.on("exit", (code) => process.exit(code ?? 0));

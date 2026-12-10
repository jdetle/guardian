/* Shared constants for the e2e harness — imported by both playwright.config.ts
   (to inject env into the Next webServer) and auth.setup.ts (to mint a session
   cookie signed with the SAME secret the server verifies against). */

export const NEXT_PORT = 3100;
export const MOCK_PORT = 4555;
export const BASE_URL = `http://localhost:${NEXT_PORT}`;
export const MOCK_URL = `http://localhost:${MOCK_PORT}`;

/** HMAC secret for the s10c_session JWT — test-only, never a real secret. */
export const SESSION_SECRET = "playwright-e2e-session-secret-not-a-real-secret";
export const SESSION_COOKIE = "s10c_session";

export const STORAGE_STATE = "e2e/.auth/operator.json";

/** Bearer for the Guardian feed (/api/guardian/prod-errors) — test-only. */
export const GUARDIAN_TOKEN = "playwright-guardian-token-not-a-real-secret";

/** Env handed to the Next dev server so it talks to the mock backend only. */
export const NEXT_ENV: Record<string, string> = {
  S10_QUERY_URL: MOCK_URL,
  S10_ADMIN_KEY: "mock-admin-key-aaa,mock-admin-key-bbb",
  S10_CONSOLE_SESSION_SECRET: SESSION_SECRET,
  S10_CONSOLE_ENTRA_TENANT_ID: "mock-entra-tenant",
  S10_CONSOLE_ENTRA_CLIENT_ID: "mock-entra-client",
  S10_CONSOLE_TENANT: "rust-blog",
  // S10_INGEST_URL / S10_INGEST_KEY intentionally unset → telemetry is skipped.
  // Force the Ask server action into mock mode so the e2e demo doesn't need a
  // real ANTHROPIC_API_KEY and never burns credits in CI.
  S10_CONSOLE_SONNET_MOCK: "1",
  S10_CONSOLE_GUARDIAN_TOKEN: GUARDIAN_TOKEN,
};

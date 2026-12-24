// Centralised environment access. Values are read lazily so a missing var only
// fails the request that needs it, not the whole process at boot.

function required(name: string): string {
  const v = process.env[name];
  if (!v) throw new Error(`missing required env var: ${name}`);
  return v;
}

/** Entra tenant the device-code app registration lives in. */
export const entraTenantId = () => required("S10_CONSOLE_ENTRA_TENANT_ID");

/** Public-client (device-code) app registration client id. */
export const entraClientId = () => required("S10_CONSOLE_ENTRA_CLIENT_ID");

/**
 * Allowed signer — matched against the account's object id OR username.
 * When unset, any account from the tenant is allowed (the app registration is
 * single-tenant, so that is already a meaningful restriction).
 */
export const allowedSigner = () => process.env.S10_CONSOLE_ALLOWED_OID ?? "";

/** HMAC secret for the signed session cookie. */
export const sessionSecret = () => required("S10_CONSOLE_SESSION_SECRET");

/** Base URL of the s10-query service (internal CAE URL in production). */
export const s10QueryUrl = () => required("S10_QUERY_URL").replace(/\/$/, "");

/**
 * Admin bearer key for s10-query /v1/admin/* endpoints. S10_ADMIN_KEY is the
 * raw SINGULARITY_ADMIN_KEYS value (a comma-separated set); the console uses
 * the first token.
 */
export const s10AdminKey = () => required("S10_ADMIN_KEY").split(",")[0].trim();

/** The s10 tenant whose signals the User view shows. */
export const s10ConsoleTenant = () => required("S10_CONSOLE_TENANT");

/** Base URL of the s10-ingest service — used by server-side telemetry. */
export const s10IngestUrl = () => process.env.S10_INGEST_URL?.replace(/\/$/, "") ?? null;

/**
 * The ingest address people can reach, shown in the guide's example commands.
 * S10_INGEST_URL may be an internal address, so it is never shown.
 */
export const s10PublicIngestUrl = () => process.env.S10_PUBLIC_INGEST_URL?.replace(/\/$/, "") || null;

/**
 * Bearer key for s10-ingest. Format: `tenant:key` (the console sends as the
 * `s10-console` tenant). When unset, telemetry forwarding is silently skipped.
 */
export const s10IngestKey = () => process.env.S10_INGEST_KEY ?? null;

/**
 * Anthropic API key for the Sonnet-driven Ask surface on Signals Explorer.
 * Optional — the askSonnet server action checks and returns a "not configured"
 * error if unset (so the rest of the console keeps working).
 */
export const s10AnthropicKey = () => process.env.ANTHROPIC_API_KEY ?? null;

/**
 * If set to "1", askSonnet returns a deterministic canned report instead of
 * calling the Anthropic API. Used by the Playwright e2e harness so the demo
 * does not require a real API key — and so test runs never burn credits.
 */
export const s10SonnetMock = () => process.env.S10_CONSOLE_SONNET_MOCK === "1";
